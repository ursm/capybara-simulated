# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require 'json'
require 'socket'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'

# What a service worker's Handle Fetch comes to: `event.handled`'s rejection (Create Fetch Event and Dispatch: a
# "NetworkError" DOMException — Chrome and Firefox, measured), `event.clientId` of a navigation — the document that began
# it, HTML's source snapshot params' fetch client (w3c/ServiceWorker#1832, merged 2026-07: "clientId reflects the
# initiating client whenever one exists") — and a raced route, which is a GET's alone.
RSpec.describe 'Handle Fetch outcomes', :app_answers_every_host do
  let(:worker) {
    <<~JS
      self.addEventListener('install', e => {
        e.addRoutes({condition: {urlPattern: new URLPattern({pathname: '/raced*'})}, source: 'race-network-and-fetch-handler'});
        self.skipWaiting();
      });
      self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
      const handled = {}, ids = {};
      const note = (e, name) => e.handled.then(() => { handled[name] = 'resolved'; }, x => { handled[name] = [x.constructor.name, x.name]; });
      self.addEventListener('fetch', e => {
        const path = new URL(e.request.url).pathname;
        if (e.request.mode === 'navigate') ids[path] = [e.clientId, e.resultingClientId];
        if (path === '/cancel') { e.preventDefault(); note(e, 'cancel'); }
        if (path === '/reject') { e.respondWith(Promise.reject(new Error('no'))); note(e, 'reject'); }
        if (path === '/nothing') { e.respondWith(Promise.resolve(1)); note(e, 'nothing'); }
        if (path === '/error') { e.respondWith(Response.error()); note(e, 'error'); }
        if (path === '/good') { e.respondWith(new Response('good')); note(e, 'good'); }
        if (path === '/fall') note(e, 'fall');
        if (path === '/raced') e.respondWith(new Response('handler'));
      });
      self.addEventListener('message', e => e.ports[0].postMessage({me: e.source.id, handled, ids}));
    JS
  }
  let(:requests) { [] }
  let(:legs) { [] }
  let(:app) {
    sw    = worker
    log   = requests
    raced = legs
    Rack::Builder.new {
      run lambda {|env|
        req = Rack::Request.new(env)
        log << "#{req.request_method} #{req.path_info}"
        raced << env.values_at('HTTP_X_RACE', 'HTTP_COOKIE', 'HTTP_REFERER') if req.path_info == '/raced'
        case req.path_info
        when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [sw]]
        when '/raced-missing' then [404, {'content-type' => 'text/html'}, ['<!doctype html><body>missing']]
        when '/raced-away' then [302, {'location' => '/arrived'}, []]
        else [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>page']]
        end
      }
    }.to_app
  }

  def controlled_session
    session = simulated_session(app)
    session.visit '/'
    session.execute_script("navigator.serviceWorker.addEventListener('controllerchange', () => { globalThis.__controlled = true; }); navigator.serviceWorker.register('/sw.js');")
    expect(poll_until { session.evaluate_script('globalThis.__controlled === true') }).to be(true)
    session
  end

  # The worker's report, asked by the page.
  def ask(session)
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const channel = new MessageChannel();
      channel.port1.onmessage = e => done(e.data);
      navigator.serviceWorker.controller.postMessage(null, [channel.port2]);
    JS
  end

  it 'rejects `handled` with a NetworkError DOMException for a network error, and resolves it otherwise' do
    session = controlled_session
    outcome = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      Promise.all(['/cancel', '/reject', '/nothing', '/error', '/good', '/fall'].map(p => fetch(p).then(r => r.status, x => x.name))).then(done);
    JS
    expect(outcome).to eq(%w[TypeError TypeError TypeError TypeError].push(200, 200))
    handled = poll_until { (h = ask(session)['handled']).size == 6 && h }
    network_error = %w[DOMException NetworkError]
    expect(handled).to eq(
      'cancel'  => network_error,
      'reject'  => network_error,
      'nothing' => network_error,
      'error'   => network_error,
      'good'    => 'resolved',
      'fall'    => 'resolved'
    )
  end

  # (…a Location's navigation the incumbent's: the frame's own script's, the frame's document; the parent's script
  # writing the frame's `location`, the parent's — HTML "Location-object navigate", WPT context-for-location-href)
  it "gives a navigation the document that began it as its client: a frame's own, its parent's, none of an address bar's" do
    session = controlled_session
    frame = lambda {|code|
      session.evaluate_async_script(<<~JS)
        const done = arguments[0];
        const f = document.querySelector('iframe') || document.body.appendChild(document.createElement('iframe'));
        f.addEventListener('load', () => done(true), {once: true});
        #{code}
      JS
    }
    frame.call("f.src = '/framed';")
    frame.call("f.contentWindow.eval(\"location.href = '/itself'\");")
    frame.call("f.contentWindow.location.href = '/written';")
    frame.call("f.src = '/parent';")
    report = ask(session)
    me = report['me']
    expect(report['ids'].fetch('/framed')[0]).to eq(me)
    expect(report['ids'].fetch('/parent')[0]).to eq(me)
    expect(report['ids'].fetch('/parent')[1]).not_to eq(me)
    itself = report['ids'].fetch('/itself')
    expect(itself[0]).to eq(report['ids'].fetch('/framed')[1])
    expect(itself[1]).not_to eq(itself[0])
    written = report['ids'].fetch('/written')
    expect(written[0]).to eq(me)
    expect(written[1]).not_to eq(itself[1])

    session.visit '/typed'
    expect(ask(session)['ids'].fetch('/typed')[0]).to eq('')
  end

  it 'gives a page-begun top-level navigation that page as its client' do
    session = controlled_session
    me = ask(session)['me']
    session.execute_script("location.href = '/next';")
    expect(poll_until { session.evaluate_script('location.pathname') == '/next' }).to be(true)
    report = ask(session)
    expect(report['ids'].fetch('/next')).to eq([me, report['me']])
  end

  it 'races a GET alone: a HEAD goes to the fetch event, no network leg sent for it' do
    session = controlled_session
    requests.clear
    answered = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      fetch('/raced', {method: 'HEAD'}).then(r => done(r.status));
    JS
    expect(answered).to eq(200)
    expect(requests).not_to include('HEAD /raced')
    session.evaluate_async_script("const done = arguments[0]; fetch('/raced').then(r => done(r.status));")
    expect(requests).to include('GET /raced')
  end

  # …whose network leg is the response there is where the handler answers nothing, whatever its status: asked for once.
  it 'takes a raced 404 or redirect whose handler answers nothing, with no second request' do
    session = controlled_session
    requests.clear
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      Promise.all(['/raced-missing', '/raced-away'].map((url) => fetch(url).then((r) => [r.status, r.redirected]))).then(done);
    JS
    expect(got).to eq([[404, false], [200, true]])
    expect(requests).to contain_exactly('GET /raced-missing', 'GET /raced-away', 'GET /arrived')
    requests.clear
    session.visit '/raced-missing'
    expect(session).to have_text('missing')
    session.visit '/raced-away'
    expect(session).to have_current_path('/arrived')
    expect(requests).to eq(['GET /raced-missing', 'GET /raced-away', 'GET /arrived'])
  end

  # Handle Fetch's network leg is "fetch given request" — the request itself, not a bare GET of its URL: its author's
  # headers, its credentials mode (`omit`: no cookie), its referrer under its policy.
  it 'sends the raced request itself as its network leg' do
    session = controlled_session
    session.execute_script("document.cookie = 'c=1; path=/';")
    legs.clear
    status = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      fetch('/raced', {headers: {'X-Race': 'yes'}, credentials: 'omit', referrerPolicy: 'origin'}).then(r => done(r.status));
    JS
    expect(status).to eq(200)
    expect(legs).to eq([['yes', nil, "#{session.evaluate_script('location.origin')}/"]])
  end

  context 'with a navigation its worker answers late, or never' do
    let(:worker) {
      <<~JS
        self.addEventListener('install', () => self.skipWaiting());
        self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
        self.addEventListener('fetch', e => {
          const path = new URL(e.request.url).pathname;
          if (path === '/late') e.respondWith(new Promise(r => setTimeout(() => r(new Response('<!doctype html><body>late answer', {headers: {'content-type': 'text/html'}})), 5000)));
          if (path === '/never') e.respondWith(new Promise(() => {}));
          if (path === '/polled') { setInterval(() => {}, 100); }
          if (path === '/own') {
            e.respondWith(self.clients.get(e.resultingClientId).then(c => new Response(`<!doctype html><body>own ${c && c.url}`, {headers: {'content-type': 'text/html'}})));
          }
        });
      JS
    }

    it 'waits for the answer, its timer run on the time the visit waits' do
      session = controlled_session
      began = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      session.visit '/late'
      expect(session.text).to eq('late answer')
      expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - began).to be < 4
      expect(requests).not_to include('GET /late')
    end

    # (…SW waits as long as that takes; Chrome after 310 s and Firefox after 60 s load the network's page, measured)
    it 'loads from the network where the answer can never come' do
      session = controlled_session
      session.visit '/never'
      expect(session.status_code).to eq(200)
      expect(session.text).to eq('page')
      expect(requests).to include('GET /never')
    end

    it "answers a handler's wait on its own reserved client past an interval another event left running" do
      session = controlled_session
      session.visit '/polled'
      session.visit '/own'
      expect(session.text).to eq('own about:blank')
    end
  end

  context "with a handler waiting on its worker's own job" do
    let(:worker) {
      <<~JS
        self.addEventListener('install', () => self.skipWaiting());
        self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
        const html = (text) => new Response(`<!doctype html><body>${text}`, {headers: {'content-type': 'text/html'}});
        self.addEventListener('fetch', e => {
          const path = new URL(e.request.url).pathname;
          if (path === '/updated') e.respondWith(self.registration.update().then(() => html('after update')));
          if (path === '/unregistered') e.respondWith(self.registration.unregister().then(ok => html(`after unregister ${ok}`)));
        });
      JS
    }

    it "answers a visit, the job run as the window waits" do
      session = controlled_session
      session.visit '/updated'
      expect(session.text).to eq('after update')
      expect(requests).not_to include('GET /updated')
      session.visit '/unregistered'
      expect(session.text).to eq('after unregister true')
    end

    it 'answers a frame and a synchronous request, no task of the window run inside its script' do
      session = controlled_session
      answered = session.evaluate_async_script(<<~JS)
        const done = arguments[0];
        const x = new XMLHttpRequest();
        let during = false;
        navigator.serviceWorker.ready.then(r => r.addEventListener('updatefound', () => { during = true; }));
        x.open('GET', '/updated', false);
        x.send();
        const sync = [x.responseText.includes('after update'), during];
        const f = document.createElement('iframe');
        f.src = '/updated';
        f.onload = () => done([...sync, f.contentDocument.body.textContent]);
        document.body.append(f);
      JS
      expect(answered).to eq([true, false, 'after update'])
    end
  end

  context 'with a handler that never returns' do
    let(:worker) {
      <<~JS
        self.addEventListener('install', () => self.skipWaiting());
        self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
        self.addEventListener('fetch', e => { if (new URL(e.request.url).pathname === '/spin') { for (;;) {} } });
      JS
    }

    # (…the guard Chrome's 62 s and Firefox's 60 s, measured, stand for, a fraction of it here)
    before { stub_const('Capybara::Simulated::Browser::WORKER_ANSWER_GUARD', 0.3) }

    it "ends the worker at the guard, so no later request waits it out: the network's, each" do
      session = controlled_session
      session.visit '/spin'
      expect(session.text).to eq('page')
      # (…a guard of 30 s from here, so waiting one out again is told from none on a machine of any speed)
      stub_const('Capybara::Simulated::Browser::WORKER_ANSWER_GUARD', 30.0)
      began = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      session.visit '/other'
      session.visit '/spin'
      expect(session.text).to eq('page')
      expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - began).to be < 15
    end

    it "doesn't take a worker waiting on the network for one" do
      slow = false
      session = simulated_session(lambda {|env|
        sleep 0.6 if slow && env['PATH_INFO'] == '/slow'
        next [200, {'content-type' => 'text/javascript'}, [<<~JS]] if env['PATH_INFO'] == '/sw.js'
          self.addEventListener('install', () => self.skipWaiting());
          self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
          self.addEventListener('fetch', e => {
            if (new URL(e.request.url).pathname === '/through') {
              e.respondWith(fetch('/slow').then(r => r.text()).then(t => new Response(`<!doctype html><body>through ${t}`, {headers: {'content-type': 'text/html'}})));
            }
          });
        JS

        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>page']]
      })
      session.visit '/'
      session.execute_script("navigator.serviceWorker.addEventListener('controllerchange', () => { globalThis.__controlled = true; }); navigator.serviceWorker.register('/sw.js');")
      expect(poll_until { session.evaluate_script('globalThis.__controlled === true') }).to be(true)
      slow = true
      session.visit '/through'
      expect(session.text).to start_with('through ')
    end
  end

  it 'gives a subresource its client as its `clientId`, none its `resultingClientId`' do
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [<<~JS]] if env['PATH_INFO'] == '/sw.js'
        self.addEventListener('install', () => self.skipWaiting());
        self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
        self.addEventListener('fetch', e => {
          if (new URL(e.request.url).pathname === '/ids') e.respondWith(self.clients.get(e.clientId).then(c => new Response(JSON.stringify([c && c.url, e.resultingClientId]))));
        });
      JS

      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>page']]
    })
    session.visit '/'
    session.execute_script("navigator.serviceWorker.addEventListener('controllerchange', () => { globalThis.__controlled = true; }); navigator.serviceWorker.register('/sw.js');")
    expect(poll_until { session.evaluate_script('globalThis.__controlled === true') }).to be(true)
    ids = session.evaluate_async_script("const done = arguments[0]; fetch('/ids').then(r => r.json()).then(done);")
    expect(ids).to eq([session.current_url, ''])
  end

  it "gives a navigation the document it replaces, a script-made response \"basic\" as its type, and `handled` a stream's head" do
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [<<~JS]] if env['PATH_INFO'] == '/sw.js'
        self.addEventListener('install', () => self.skipWaiting());
        self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
        const seen = {};
        self.addEventListener('fetch', e => {
          const path = new URL(e.request.url).pathname;
          if (e.request.mode === 'navigate') seen[path] = [e.clientId, e.replacesClientId];
          if (path === '/made') e.respondWith(new Response('x'));
          if (path === '/broken') {
            e.respondWith(new Response(new ReadableStream({start(c) { c.error(new Error('x')); }}), {headers: {'content-type': 'text/html'}}));
            e.handled.then(() => { seen.handled = 'resolved'; }, x => { seen.handled = x.name; });
          }
        });
        self.addEventListener('message', e => e.ports[0].postMessage({me: e.source.id, seen}));
      JS

      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>page']]
    })
    session.visit '/'
    session.execute_script("navigator.serviceWorker.addEventListener('controllerchange', () => { globalThis.__controlled = true; }); navigator.serviceWorker.register('/sw.js');")
    expect(poll_until { session.evaluate_script('globalThis.__controlled === true') }).to be(true)
    type = session.evaluate_async_script("const done = arguments[0]; fetch('/made').then(r => done(r.type));")
    expect(type).to eq('basic')
    me = ask(session)['me']
    session.execute_script("location.href = '/next';")
    expect(poll_until { session.evaluate_script('location.pathname') == '/next' }).to be(true)
    expect(ask(session)['seen'].fetch('/next')).to eq([me, me])
    session.visit '/broken'
    session.visit '/'
    expect(poll_until { ask(session)['seen']['handled'] }).to eq('resolved')
  end

  # An idle worker is no hang, whatever a job behind its Install or a slow host makes of a wait: only a thread in its script ends.
  context 'with a guard a request runs out of' do
    let(:scripts) { {} }
    let(:session) {
      served = scripts
      simulated_session(lambda {|env|
        script = served[env['PATH_INFO']]
        next [200, {'content-type' => 'text/javascript'}, [script.call]] if script
        next (sleep 0.6; [200, {'content-type' => 'text/plain'}, ['slow']]) if env['PATH_INFO'] == '/slow'

        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>page']]
      })
    }

    before { stub_const('Capybara::Simulated::Browser::WORKER_ANSWER_GUARD', 0.3) }

    def control
      session.visit '/'
      session.execute_script("navigator.serviceWorker.addEventListener('controllerchange', () => { globalThis.__controlled = true; }); navigator.serviceWorker.register('/sw.js');")
      expect(poll_until { session.evaluate_script('globalThis.__controlled === true') }).to be(true)
    end

    let(:head) {
      <<~JS
        self.addEventListener('install', e => { self.skipWaiting(); });
        self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
        const html = (text) => new Response(`<!doctype html><body>${text}`, {headers: {'content-type': 'text/html'}});
      JS
    }

    # (…the guard 30 s here, so "at once" is told from waiting it out on a machine of any speed: it took 0.1 s)
    it 'gives up on a stalled handler at once while a job waits behind an Install no step takes, and keeps the worker' do
      stub_const('Capybara::Simulated::Browser::WORKER_ANSWER_GUARD', 30.0)
      version = 0
      scripts['/sw.js'] = lambda {
        version += 1
        <<~JS
          #{head}
          self.addEventListener('fetch', e => {
            const path = new URL(e.request.url).pathname;
            if (path === '/update') e.respondWith(self.registration.update().then(() => html('updated')));
            if (path === '/never') { self.registration.update(); e.respondWith(new Promise(() => {})); }
            if (path === '/plain') e.respondWith(html('plain ' + #{version}));
          });
        JS
      }
      control
      session.visit '/update'
      expect(session.text).to eq('updated')
      began = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      session.visit '/never'
      expect(session.text).to eq('page')
      expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - began).to be < 15
      session.visit '/plain'
      expect(session.text).to start_with('plain ')
    end

    it "doesn't end a worker for a job whose script takes the app past the guard" do
      slow = false
      scripts['/sw.js'] = lambda {
        sleep 0.6 if slow
        <<~JS
          #{head}
          self.addEventListener('fetch', e => {
            const path = new URL(e.request.url).pathname;
            if (path === '/update') e.respondWith(self.registration.update().then(() => html('updated')));
          });
        JS
      }
      control
      slow = true
      session.visit '/update'
      expect(session.text).to eq('updated')
    end

    it "doesn't end a worker waiting on another host past the guard", :external_network do
      server = TCPServer.new('127.0.0.1', 0)
      port = server.addr[1]
      thread = Thread.new {
        client = server.accept
        client.readpartial(4096)
        sleep 0.6
        client.write("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 3\r\nConnection: close\r\n\r\next")
        client.close
      }
      scripts['/sw.js'] = lambda {
        <<~JS
          #{head}
          self.addEventListener('fetch', e => {
            if (new URL(e.request.url).pathname === '/out') e.respondWith(fetch('http://127.0.0.1:#{port}/x').then(r => r.text()).then(html, x => html(x.name)));
          });
        JS
      }
      control
      session.visit '/out'
      expect(session.text).to eq('ext')
    ensure
      thread&.kill
      server&.close
    end
  end

  # A `new Response()` is a page's to read whatever its request (Chrome, Firefox), where Fetch's main fetch filters it by the
  # request's tainting: "cors" or "opaque", another origin's. An image's still taints a canvas and a style sheet's hides its
  # rules, as the text and Firefox have it and Chrome does not.
  context 'with a response a handler makes' do
    let(:worker) {
      <<~JS
        self.addEventListener('install', () => self.skipWaiting());
        self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
        const PNG = Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M/wHwAEBgIApD5fRAAAAABJRU5ErkJggg=='), c => c.charCodeAt(0));
        self.addEventListener('fetch', e => {
          const u = new URL(e.request.url);
          if (u.pathname === '/made.png') e.respondWith(new Response(PNG, {headers: {'content-type': 'image/png'}}));
          if (u.pathname === '/made.css') e.respondWith(new Response('p {}', {headers: {'content-type': 'text/css'}}));
          if (u.pathname === '/made.js') e.respondWith(new Response('throw new Error("made")', {headers: {'content-type': 'text/javascript'}}));
          if (u.pathname === '/made') e.respondWith(new Response('made', {headers: {'x-mine': '1', 'x-shown': '2', 'access-control-expose-headers': 'x-shown', 'content-type': 'text/plain'}}));
        });
      JS
    }

    it 'hands it to a fetch and a script whole, an image and a style sheet of another origin tainted' do
      session = controlled_session
      seen = session.evaluate_async_script(<<~JS)
        const done = arguments[0];
        const other = 'http://other.test/made';
        const look = (r) => r.text().then(t => [r.type, r.status, r.headers.get('x-mine'), r.headers.get('x-shown'), t]);
        const draws = (src) => new Promise(ok => {
          const i = new Image();
          i.onload = () => {
            const c = document.createElement('canvas');
            c.getContext('2d').drawImage(i, 0, 0);
            try { c.toDataURL(); ok('clean'); } catch (x) { ok(x.name); }
          };
          i.onerror = () => ok('error');
          i.src = src;
        });
        const rules = () => new Promise(ok => {
          const l = Object.assign(document.createElement('link'), {rel: 'stylesheet', href: 'http://other.test/made.css'});
          l.onload = () => { try { ok(l.sheet.cssRules.length); } catch (x) { ok(x.name); } };
          document.head.append(l);
        });
        const message = () => new Promise(ok => {
          onerror = (m) => { ok(m.includes('made')); return true; };
          document.head.append(Object.assign(document.createElement('script'), {src: 'http://other.test/made.js'}));
        });
        (async () => done([
          await look(await fetch('/made')),
          await look(await fetch(other)),
          await look(await fetch(other, {mode: 'no-cors'})),
          await draws('/made.png'),
          await draws('http://other.test/made.png'),
          await rules(),
          await message()
        ]))();
      JS
      expect(seen).to eq(
        [
          ['basic', 200, '1', '2', 'made'],
          ['basic', 200, '1', '2', 'made'],
          ['basic', 200, '1', '2', 'made'],
          'clean',
          'SecurityError',
          'SecurityError',
          true
        ]
      )
    end
  end

  # A browser's fetch resolves at the head, what a request's tainting filters as any other; csim's buffered the bytes it keeps
  # for rendering first, so a stream that never closes never resolved it (Chrome and Firefox resolve it, measured 2026-11-07).
  # …an element's the bytes it renders as it is answered (Chrome and Firefox: the image loads).
  it 'loads an image of another origin a worker answers with a stream' do
    png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=='
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [<<~JS]] if env['PATH_INFO'] == '/sw.js'
        self.addEventListener('install', () => self.skipWaiting());
        self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
        const bytes = Uint8Array.from(atob('#{png}'), c => c.charCodeAt(0));
        self.addEventListener('fetch', e => {
          if (new URL(e.request.url).pathname === '/i.png') e.respondWith(new Response(new ReadableStream({start(c) { c.enqueue(bytes); c.close(); }}), {headers: {'content-type': 'image/png'}}));
        });
      JS

      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>page']]
    })
    session.visit '/'
    session.execute_script("navigator.serviceWorker.addEventListener('controllerchange', () => { globalThis.__controlled = true; }); navigator.serviceWorker.register('/sw.js');")
    expect(poll_until { session.evaluate_script('globalThis.__controlled === true') }).to be(true)
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const i = new Image();
      i.onload = () => done(i.naturalWidth);
      i.onerror = () => done('error');
      i.src = 'http://other.test/i.png';
    JS
    expect(got).to eq(1)
  end

  # A navigation waiting for a worker to activate goes on only as its navigable's ongoing one, its entry recorded as it does:
  # `stop()` ends it, a later navigation replaces it, one request sent (Chrome and Firefox, measured 2026-11-07).
  context 'with a frame navigation waiting on an activating worker' do
    let(:waiting) {
      simulated_session(lambda {|env|
        next [200, {'content-type' => 'text/javascript'}, [<<~JS]] if env['PATH_INFO'] == '/sw.js'
          let go, count = 0;
          const gate = new Promise(r => { go = r; });
          self.addEventListener('install', () => self.skipWaiting());
          self.addEventListener('message', e => { if (e.data === 'go') go(); });
          self.addEventListener('activate', e => e.waitUntil(gate));
          self.addEventListener('fetch', e => {
            const u = new URL(e.request.url);
            if (u.pathname.startsWith('/sw/')) e.respondWith(new Response(`<!doctype html><body>n=${++count} ${u.pathname}${u.search}`, {headers: {'content-type': 'text/html'}}));
          });
        JS

        body = env['PATH_INFO'] == '/' ? '<iframe id=f name=n src=/old></iframe><form id=x method=post action="/sw/x?1" target=n></form><form id=y method=post action="/sw/x?2" target=n></form>' : 'old'
        [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
      })
    }

    def run_gated(js)
      waiting.visit 'http://localhost/'
      waiting.evaluate_async_script(<<~JS)
        const done = arguments[0];
        const sleep = (ms) => new Promise(r => setTimeout(r, ms));
        (async () => {
          const r = await navigator.serviceWorker.register('/sw.js', {scope: '/sw/'});
          const w = r.installing;
          await new Promise(res => w.addEventListener('statechange', () => { if (w.state === 'activating') res(); }));
          window.loads = 0;
          f.addEventListener('load', () => loads++);
          #{js}
          await sleep(50);
          w.postMessage('go');
          await sleep(300);
          done(true);
        })();
      JS
      waiting.evaluate_script('[f.contentDocument.body.textContent, loads, history.length]')
    end

    {
      'stop()' => 'x.submit(); await sleep(50); stop();',
      "the frame's stop()" => 'x.submit(); await sleep(50); f.contentWindow.stop();'
    }.each do |name, js|
      it "ends a form's with #{name}" do
        expect(run_gated(js)).to eq(['old', 0, 1])
      end
    end

    it "ends a location's with stop()" do
      expect(run_gated('f.contentWindow.location = "/sw/l"; await sleep(50); stop();')).to eq(['old', 0, 1])
    end

    it 'makes the later of two, one load and one entry' do
      expect(run_gated('x.submit(); await sleep(50); y.submit();')).to eq(['n=1 /sw/x?2', 1, 2])
    end

    it 'records no entry of one a location replaces' do
      got = run_gated('f.contentWindow.location = "/sw/l"; await sleep(50); y.submit();')
      expect(got).to eq(['n=1 /sw/x?2', 1, 2])
    end
  end

  # A stream's failure is only for what reads it: none on a page that does not, and the fetch's abort cancels it in the worker
  # (Chrome and Firefox, measured 2026-11-07).
  context 'with a no-cors fetch of a stream' do
    let(:streaming) {
      simulated_session(lambda {|env|
        next [200, {'content-type' => 'text/javascript'}, [<<~JS]] if env['PATH_INFO'] == '/sw.js'
          self.addEventListener('install', () => self.skipWaiting());
          self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
          const log = [];
          self.addEventListener('message', e => e.source.postMessage(log.join()));
          self.addEventListener('fetch', e => {
            const path = new URL(e.request.url).pathname;
            if (path === '/err') e.respondWith(new Response(new ReadableStream({start(c) { c.enqueue(new Uint8Array([1])); setTimeout(() => c.error(new Error('x')), 10); }})));
            if (path === '/cancel') e.respondWith(new Response(new ReadableStream({start(c) { c.enqueue(new Uint8Array([1])); }, cancel() { log.push('cancelled'); }})));
            if (path === '/never') e.respondWith(new Response(new ReadableStream({start(c) { c.enqueue(new Uint8Array([1])); }})));
          });
        JS

        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>page']]
      })
    }

    before do
      streaming.visit '/'
      streaming.execute_script("navigator.serviceWorker.addEventListener('controllerchange', () => { globalThis.__controlled = true; }); navigator.serviceWorker.register('/sw.js');")
      expect(poll_until { streaming.evaluate_script('globalThis.__controlled === true') }).to be(true)
    end

    it 'raises no unhandledrejection where its stream errors' do
      got = streaming.evaluate_async_script(<<~JS)
        const done = arguments[0];
        const seen = [];
        addEventListener('unhandledrejection', (e) => seen.push(String(e.reason)));
        fetch('http://other.test/err', {mode: 'no-cors'}).then((r) => setTimeout(() => done([r.type, seen]), 100));
      JS
      expect(got).to eq(['basic', []])
    end

    it "cancels the worker's stream as it is aborted" do
      got = streaming.evaluate_async_script(<<~JS)
        const done = arguments[0];
        (async () => {
          const ac = new AbortController();
          await fetch('http://other.test/cancel', {mode: 'no-cors', signal: ac.signal});
          ac.abort();
          await new Promise(r => setTimeout(r, 100));
          navigator.serviceWorker.onmessage = (e) => done(e.data);
          navigator.serviceWorker.controller.postMessage(1);
        })();
      JS
      expect(got).to eq('cancelled')
    end

    # …a prefetch of one waits for its bytes (Chrome and Firefox: no `load` of one that never closes).
    it "fires a prefetch's load at no head" do
      got = streaming.evaluate_async_script(<<~JS)
        const done = arguments[0];
        const l = document.createElement('link');
        l.rel = 'prefetch';
        l.href = 'http://other.test/never';
        l.onload = () => done('load');
        l.onerror = () => done('error');
        document.head.append(l);
        setTimeout(() => done('none'), 300);
      JS
      expect(got).to eq('none')
    end
  end

  it 'resolves a no-cors fetch at the head of a stream that never closes' do
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [<<~JS]] if env['PATH_INFO'] == '/sw.js'
        self.addEventListener('install', () => self.skipWaiting());
        self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
        self.addEventListener('fetch', e => {
          if (new URL(e.request.url).pathname === '/never') e.respondWith(new Response(new ReadableStream({start(c) { c.enqueue(new Uint8Array([1])); }})));
        });
      JS

      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>page']]
    })
    session.visit '/'
    session.execute_script("navigator.serviceWorker.addEventListener('controllerchange', () => { globalThis.__controlled = true; }); navigator.serviceWorker.register('/sw.js');")
    expect(poll_until { session.evaluate_script('globalThis.__controlled === true') }).to be(true)
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      fetch('http://other.test/never', {mode: 'no-cors'}).then(r => done([r.type, r.status, r.body !== null]));
    JS
    expect(got).to eq(['basic', 200, true])
  end

  it "gives a frame's navigation the document it replaces, a cross-origin one's none" do
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/javascript'}, [<<~JS]] if env['PATH_INFO'] == '/sw.js'
        self.addEventListener('install', () => self.skipWaiting());
        self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
        const seen = {};
        self.addEventListener('fetch', e => { seen[new URL(e.request.url).pathname] = [e.replacesClientId, e.resultingClientId]; });
        self.addEventListener('message', e => e.ports[0].postMessage(seen));
      JS

      [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>page']]
    })
    session.visit '/'
    session.execute_script("navigator.serviceWorker.addEventListener('controllerchange', () => { globalThis.__controlled = true; }); navigator.serviceWorker.register('/sw.js');")
    expect(poll_until { session.evaluate_script('globalThis.__controlled === true') }).to be(true)
    frame = lambda {|code|
      session.evaluate_async_script(<<~JS)
        const done = arguments[0];
        const f = document.querySelector('iframe') || document.body.appendChild(document.createElement('iframe'));
        f.addEventListener('load', () => done(true), {once: true});
        #{code}
      JS
    }
    frame.call("f.src = '/first';")
    frame.call("f.src = '/second';")
    # (…a form's into it by the frame's name too, as Chrome gives it: the document it replaces, none made up for it)
    frame.call("frames[0].name = 'n'; const form = document.body.appendChild(document.createElement('form')); form.action = '/third'; form.target = 'n'; form.submit();")
    seen = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const channel = new MessageChannel();
      channel.port1.onmessage = e => done(e.data);
      navigator.serviceWorker.controller.postMessage(null, [channel.port2]);
    JS
    expect(seen.fetch('/first')[0]).not_to be_empty
    expect(seen.fetch('/second')[0]).to eq(seen.fetch('/first')[1])
    expect(seen.fetch('/third')[0]).to eq(seen.fetch('/second')[1])
  end
end
