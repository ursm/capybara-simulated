# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require 'json'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# `clients.matchAll()` enumerates the service worker's CONTROLLED clients — every in-scope
# browsing context, not merely the ones that happened to postMessage the worker — with each
# window client's live focus state. (WPT: service-workers/service-worker/client-id +
# clients-matchall + sandboxed-iframe-fetch-event; this pins the mechanism directly.)
RSpec.describe 'Service Worker client enumeration' do
  let(:worker) {
    <<~JS
      self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
      // Every in-scope page pings on load, tagged with which frame it is. Only a CONTROLLED
      // document's fetch reaches here, so `pinged` is the record of who the SW actually
      // controls — independent of who the client registry happens to list.
      const pinged = [];
      self.addEventListener('fetch', e => {
        const u = new URL(e.request.url);
        if (u.pathname === '/scope/ping') {
          pinged.push(u.searchParams.get('from'));
          e.respondWith(new Response('pong', {headers: {'content-type': 'text/plain'}}));
        }
      });
      const describe = c => ({
        url: c.url, id: c.id, type: c.type, frameType: c.frameType,
        focused: c.focused, visibilityState: c.visibilityState, canFocus: 'focus' in c,
        // ServiceWorkerGlobalScope must EXPOSE these — real worker code brand-checks with them.
        isClient: c instanceof Client, isWindowClient: c instanceof WindowClient
      });
      // WindowClient.navigate(): find the client whose url ends with `on` and send it to `navigate`.
      // Reports what the promise did — the spec resolves with the client (same-origin), with null
      // (cross-origin), or rejects with TypeError.
      self.addEventListener('message', e => {
        const nav = e.data && e.data.navigate;
        if (!nav) return;
        e.waitUntil(self.clients.matchAll({includeUncontrolled: true}).then(async cs => {
          const target = cs.find(c => c.url.endsWith(e.data.on));
          // `found` is reported so a rejection test can't pass vacuously: without it, a target that
          // simply isn't in matchAll() throws its own TypeError off `undefined.navigate` and looks
          // exactly like the rejection under test.
          let report = {found: !!target};
          try {
            const got = await target.navigate(nav);
            Object.assign(report, {resolved: true, isNull: got === null, url: got && got.url,
                                   id: got && got.id, isWindowClient: got instanceof WindowClient});
          } catch (err) {
            Object.assign(report, {resolved: false, name: err && err.constructor && err.constructor.name});
          }
          e.source.postMessage({navigateReport: report});
        }));
      });
      self.onmessage = e => {
        if (e.data && e.data.navigate) return;
        const cmd  = e.data && e.data.focus;
        const to   = e.data && e.data.postTo;
        const opts = (e.data && e.data.options) || undefined;
        e.waitUntil(self.clients.matchAll(opts).then(async cs => {
          let focus = null;
          if (cmd) {
            const t = cs.find(c => c.url.endsWith(cmd));
            if (t) focus = await t.focus().then(() => 'ok', (err) => err.name);
          }
          // Relay to another client — used to prove a `client.postMessage` aimed at a WORKER
          // client reaches that worker's own navigator.serviceWorker.
          if (to) {
            const all = await self.clients.matchAll({type: 'all', includeUncontrolled: true});
            const t   = all.find(c => c.url.endsWith(to));
            if (t) t.postMessage({relayed: to});
          }
          const after = (cmd || to) ? await self.clients.matchAll(opts) : cs;
          e.source.postMessage({clients: after.map(describe), pinged: pinged.slice(), focus,
                                clientsIsClients: self.clients instanceof Clients});
        }));
      };
    JS
  }
  let(:app) {
    sw = worker
    versions = 0
    Rack::Builder.new {
      run lambda {|env|
        req = Rack::Request.new(env)
        case req.path_info
        when '/'
          # Deliberately NO fetch here: the top page must never talk to the worker, so every
          # assertion about it as a client rests on becoming CONTROLLED and nothing else.
          [200, {'content-type' => 'text/html'}, ['<html><body>main<input id="top"></body></html>']]
        when '/sw.js', '/sw2.js' then [200, {'content-type' => 'text/javascript'}, [sw]]
        # A worker whose every fetch is a new version, which takes over at once — an update() activates it.
        when '/sw-versions.js'
          versions += 1
          [200, {'content-type' => 'text/javascript'}, ["self.addEventListener('install', () => self.skipWaiting()); // #{versions}"]]
        # A worker that snapshots what `clients.matchAll()` sees while its script is still
        # EVALUATING — before install, before any inbox drain — and replays it on request.
        when '/sw-early.js'
          [200, {'content-type' => 'text/javascript'}, [<<~JS]]
            self.__early = null;
            self.clients.matchAll({includeUncontrolled: true}).then(cs => {
              self.__early = cs.map(c => ({url: c.url, focused: c.focused}));
            });
            self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
            self.onmessage = e => e.source.postMessage({early: self.__early});
          JS
        when '/scope/ping' then [200, {'content-type' => 'text/plain'}, ['from-network']]
        # A document a sandbox gives an opaque origin, at a URL of the worker's.
        when '/scope/sandboxed.html' then [200, {'content-type' => 'text/html', 'content-security-policy' => 'sandbox allow-scripts'}, ['<html><body>sandboxed</body></html>']]
        # Outside every scope used here — an UNCONTROLLED client.
        when '/outside.html' then [200, {'content-type' => 'text/html'}, ['<html><body>out</body></html>']]
        # A dedicated worker, in scope at /scope/ and out of it at the root. It relays anything
        # its OWN navigator.serviceWorker receives back to the page — a `client.postMessage` aimed
        # at a worker client belongs there, NOT on the worker's creator-facing `self.onmessage`.
        when '/scope/worker.js', '/outside-worker.js'
          body = 'navigator.serviceWorker.addEventListener("message", e => self.postMessage({fromSW: e.data}));' \
                 'self.onmessage = e => self.postMessage({own: e.data});'
          [200, {'content-type' => 'text/javascript'}, [body]]
        # An in-scope page that creates a worker from a BLOB URL — a script URL no registration
        # scope can ever match, so the worker's controller can only be inherited.
        when '/scope/blob-worker-page.html'
          [200, {'content-type' => 'text/html'}, [<<~HTML]]
            <script>
              globalThis.__ready = false;
              const url = URL.createObjectURL(new Blob(['self.onmessage = () => self.postMessage("ready");'],
                                                       {type: 'text/javascript'}));
              globalThis.__w = new Worker(url);
              globalThis.__w.onmessage = () => { globalThis.__ready = true; };
              globalThis.__w.postMessage('ping');
            </script>
          HTML
        when '/scope/page.html'
          # `?sandbox=…` mirrors the WPT handler: the frame is sandboxed by a CSP RESPONSE
          # header rather than by the container's attribute. Every in-scope page fetches a
          # subresource on load — a CONTROLLED document's fetch reaches the service worker,
          # which registers it as a client even when nothing mirrored it.
          headers = {'content-type' => 'text/html'}
          headers['content-security-policy'] = "sandbox #{req.params['sandbox']}" if req.params['sandbox']
          # Also answers a `report` probe with its OWN service-worker state — the only way to
          # observe a cross-origin (sandboxed) frame, whose contentWindow we may not touch. The
          # promise-shaped bits are latched at load so the reply itself stays synchronous; a
          # `ready` that never settles simply leaves its flag false, which is the assertion.
          body = '<html><body>in-scope<script>' \
                 'var __reg = false, __rdy = false;' \
                 'fetch("/scope/ping?from=" + encodeURIComponent(location.hash.slice(1)));' \
                 'try { navigator.serviceWorker.getRegistration().then(r => { __reg = !!r; }); } catch (_) {}' \
                 'try { navigator.serviceWorker.ready.then(() => { __rdy = true; }); } catch (_) {}' \
                 'window.addEventListener("message", e => {' \
                 '  var sw = null, refused = null;' \
                 '  try { sw = navigator.serviceWorker; } catch (err) { refused = err.name; }' \
                 '  e.source.postMessage({origin: self.origin, refused: refused, controller: !!(sw && sw.controller),' \
                 '                        registration: __reg, ready: __rdy}, "*");' \
                 '});' \
                 '</script></body></html>'
          [200, headers, [body]]
        else [404, {'content-type' => 'text/plain'}, ['nope']]
        end
      }
    }.to_app
  }

  # Register the SW at /scope/, wait for activation, then build one frame per entry in
  # `frames` — a Hash of frame id => src. Returns the loaded session.
  def session_with_frames(frames, scope: '/scope/')
    session = simulated_session(app)
    session.visit '/'
    session.execute_script(<<~JS)
      globalThis.__ready = false;
      navigator.serviceWorker.register('/sw.js', {scope: #{JSON.generate(scope)}}).then(async reg => {
        const w = reg.installing || reg.waiting || reg.active;
        await new Promise(res => { if (w.state === 'activated') return res(); w.addEventListener('statechange', () => { if (w.state === 'activated') res(); }); });
        for (const [id, src] of Object.entries(#{JSON.generate(frames)})) {
          await new Promise(res => {
            const f = document.createElement('iframe');
            f.id = id; f.src = src;
            f.addEventListener('load', res, {once: true});
            document.body.appendChild(f);
          });
        }
        globalThis.__ready = true;
      });
    JS
    poll_until { session.evaluate_script('globalThis.__ready === true') }
    session
  end

  # Ask the worker — through a frame it controls — for its client list and its record of who
  # fetched through it. `focus:` names a client URL suffix for the worker to `WindowClient
  # .focus()` before answering.
  def worker_report(session, via:, focus: nil, options: nil, post_to: nil)
    session.execute_script(<<~JS)
      globalThis.__report = null;
      const win = #{via == :top ? 'window' : "document.getElementById(#{via.inspect}).contentWindow"};
      win.navigator.serviceWorker.addEventListener('message', e => { globalThis.__report = e.data; }, {once: true});
      win.navigator.serviceWorker.controller.postMessage(#{JSON.generate({'focus' => focus, 'options' => options, 'postTo' => post_to}.compact)});
    JS
    poll_until { session.evaluate_script('globalThis.__report !== null') }
    session.evaluate_script('globalThis.__report') or raise 'the service worker never answered'
  end

  def match_all(session, via:, focus: nil, options: nil) = worker_report(session, via: via, focus: focus, options: options)['clients']

  it 'enumerates every controlled frame, not only the one that messaged the worker' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})
    urls = match_all(session, via: 'b').map {|c| c['url'] }

    expect(urls.grep(/#a\z/).size).to eq(1)
    expect(urls.grep(/#b\z/).size).to eq(1)
  end

  it 'gives each client a distinct, stable id' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})
    first  = match_all(session, via: 'b').map {|c| c['id'] }
    second = match_all(session, via: 'b').map {|c| c['id'] }

    expect(first.uniq.size).to eq(2)
    expect(second).to eq(first)
  end

  it 'reports each nested frame as a visible window client' do
    session = session_with_frames({'a' => '/scope/page.html#a'})
    client  = match_all(session, via: 'a').first

    expect(client['type']).to eq('window')
    expect(client['frameType']).to eq('nested')
    expect(client['visibilityState']).to eq('visible')
  end

  it 'follows the focus chain into the focused frame, and sorts it first' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})
    session.execute_script("document.getElementById('a').focus();")
    clients = match_all(session, via: 'b')

    expect(clients.map {|c| c['focused'] }).to eq([true, false])
    expect(clients.first['url']).to end_with('#a')
  end

  # Service Workers, matchAll(): those "whose browsing context has been focused are placed first, sorted in the most recently
  # focused order", then the windows never focused and the workers, "in their service worker client’s creation order".
  it 'sorts the frames by when they last had the focus, and the workers last' do
    session = session_with_frames(%w[a b c d].to_h {|id| [id, "/scope/page.html##{id}"] })
    session.execute_script("globalThis.__worker = new Worker('/scope/worker.js');")
    session.execute_script(<<~JS)
      const frame = document.createElement('iframe');
      frame.src = '/scope/page.html#e';
      frame.onload = () => { globalThis.__loaded = true; };
      document.body.append(frame);
      for (const id of ['d', 'a', 'c']) document.getElementById(id).contentWindow.focus();
    JS
    poll_until { session.evaluate_script('globalThis.__loaded === true') }

    clients = match_all(session, via: 'b', options: {'type' => 'all'})
    expect(clients.map {|c| c['url'][/#?\w+(?:\.js)?\z/] }).to eq(%w[#c #a #d #b #e worker.js])
  end

  it 'moves focus with window.focus() on a frame, which focuses its browsing context' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})
    session.execute_script("document.getElementById('a').focus(); document.getElementById('b').contentWindow.focus();")
    focused = match_all(session, via: 'b').select {|c| c['focused'] }.map {|c| c['url'] }

    expect(focused.size).to eq(1)
    expect(focused.first).to end_with('#b')
  end

  # `WindowClient.focused` follows `document.hasFocus()`, which is true for the whole chain up
  # from the focused frame — a page CONTAINING the focused iframe is itself focused. So more
  # than one client reports focused at once, and matchAll puts all of them first.
  it 'reports the focused frame AND its ancestors as focused' do
    session = session_with_frames({'a' => '/scope/page.html#a'}, scope: '/')
    session.execute_script("document.getElementById('a').focus();")
    clients = match_all(session, via: 'a')
    by_url  = clients.to_h {|c| [c['url'], c['focused']] }

    expect(by_url.count {|_u, f| f }).to eq(2)
    expect(by_url.find {|u, _f| u.end_with?('#a') }&.last).to be(true)
    expect(by_url.find {|u, _f| u.end_with?('/') }&.last).to be(true)
  end

  # A context OUT of the worker's scope is still a client of the ORIGIN: matchAll() must hide it
  # by default and `includeUncontrolled: true` must reveal it. So the mirror carries every
  # same-origin context with a per-worker `controlled` flag, not only the controlled ones.
  it 'hides uncontrolled clients by default and reveals them on includeUncontrolled' do
    session    = session_with_frames({'out' => '/outside.html#out', 'a' => '/scope/page.html#a'})
    controlled = match_all(session, via: 'a').map {|c| c['url'] }
    every      = match_all(session, via: 'a', options: {'includeUncontrolled' => true}).map {|c| c['url'] }

    expect(controlled.grep(/#a\z/).size).to eq(1)
    expect(controlled.grep(/#out\z/)).to be_empty
    expect(every.grep(/#a\z/).size).to eq(1)
    expect(every.grep(/#out\z/).size).to eq(1)
  end

  # `ServiceWorkerGlobalScope` exposes the client interfaces, and real worker code brand-checks
  # against them — clients-get-worker.js filters its results with `client instanceof Client`,
  # which throws a bare ReferenceError inside a waitUntil (swallowed, so the test just hangs)
  # when the name is missing.
  it 'exposes Client, WindowClient and Clients on the worker global' do
    session = session_with_frames({'a' => '/scope/page.html#a'})
    report  = worker_report(session, via: 'a')

    expect(report['clientsIsClients']).to be(true)
    expect(report['clients'].map {|c| c['isClient'] }).to all(be(true))
    expect(report['clients'].map {|c| c['isWindowClient'] }).to all(be(true))
  end

  # The point of registering at the moment control is installed: a controlled page is a client
  # straight away, with no traffic of its own. `clients.matchAll()` run from a FRAME must already
  # see the top page — the PWA shape ("raise the existing window") reads matchAll cold.
  it 'lists a controlled top-level page that has never talked to the worker' do
    session = session_with_frames({'a' => '/scope/page.html#a'}, scope: '/')
    top     = match_all(session, via: 'a').find {|c| c['frameType'] == 'top-level' }

    expect(top).not_to be_nil
    expect(top['url']).to end_with('/')
    expect(top['frameType']).to eq('top-level')
  end

  # The TOP-LEVEL context's client id is its document's — the one its navigation reserved — not
  # `client-<realm>`: the main realm is realm 0, reused by each document of the page, and both the
  # JS side (sw-client.js, the FetchEvent client key) and the browser's client-message router read
  # the id the realm adopted. Focus reported for realm 0 has to name the same client or the top
  # page can never be the focused client.
  it 'focuses the top-level window, whose client id is not realm-numbered' do
    session = session_with_frames({'a' => '/scope/page.html#a'}, scope: '/')
    session.execute_script("document.getElementById('top').focus();")
    clients = match_all(session, via: :top)
    top     = clients.find {|c| c['frameType'] == 'top-level' }

    expect(top).not_to be_nil
    expect(top['id']).not_to eq('client-0')
    expect(top['focused']).to be(true)
    expect(clients.first['id']).to eq(top['id'])
  end

  # Blurring an `<iframe>` takes focus out of its nested context, so it falls back to the
  # document that contains the frame — the mirror image of focus() handing it down.
  it 'hands focus back to the container when a frame is blurred' do
    session = session_with_frames({'a' => '/scope/page.html#a'}, scope: '/')
    session.execute_script("document.getElementById('a').focus();")
    expect(match_all(session, via: :top).find {|c| c['url'].end_with?('#a') }['focused']).to be(true)

    session.execute_script("document.getElementById('a').blur();")
    clients = match_all(session, via: :top)

    expect(clients.find {|c| c['url'].end_with?('#a') }['focused']).to be(false)
    expect(clients.find {|c| c['frameType'] == 'top-level' }['focused']).to be(true)
  end

  # `clients.matchAll().then(cs => cs[0].focus())` is how a notificationclick handler raises the existing tab — on a
  # user's activation, which a worker here never has: WindowClient.focus() rejects with an InvalidAccessError (§4.3.4),
  # and the focus stays where the page put it.
  it 'refuses WindowClient.focus() without a user activation' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})
    session.execute_script("document.getElementById('a').focus();")
    report = worker_report(session, via: 'b', focus: '#b')

    expect(report['focus']).to eq('InvalidAccessError')
    expect(report['clients'].map {|c| c['canFocus'] }).to all(be(true))
    expect(report['clients'].find {|c| c['url'].end_with?('#a') }['focused']).to be(true)
    expect(report['clients'].find {|c| c['url'].end_with?('#b') }['focused']).to be(false)
  end

  # Registration now FOLLOWS control, so a client can move between workers at runtime: a
  # longer-scoped registration activating and claim()ing it away from a shorter one. The worker
  # that lost it must be told, or its matchAll() keeps listing a context it no longer controls
  # and `client.postMessage` still routes there.
  it 'drops a client from the worker that loses it to a longer scope' do
    session = simulated_session(app)
    session.visit '/'
    # Register the '/' worker first and let it claim everything, THEN the '/scope/' one, which
    # takes the in-scope frame away from it (longest matching registration wins).
    session.execute_script(<<~JS)
      globalThis.__ready = false;
      const activated = reg => new Promise(res => {
        const w = reg.installing || reg.waiting || reg.active;
        if (w.state === 'activated') return res();
        w.addEventListener('statechange', () => { if (w.state === 'activated') res(); });
      });
      (async () => {
        await activated(await navigator.serviceWorker.register('/sw.js', {scope: '/'}));
        await new Promise(res => {
          const f = document.createElement('iframe');
          f.id = 'a'; f.src = '/scope/page.html#a';
          f.addEventListener('load', res, {once: true});
          document.body.appendChild(f);
        });
        await activated(await navigator.serviceWorker.register('/sw2.js', {scope: '/scope/'}));
        globalThis.__ready = true;
      })();
    JS
    poll_until { session.evaluate_script('globalThis.__ready === true') }

    # The top page is outside '/scope/', so it is still controlled by the FIRST worker — asking
    # through it asks the worker that lost the frame.
    # `claim()` rides the worker outbox, so activation resolving does NOT mean the frame has
    # changed hands yet. Wait for the handover itself — otherwise this asserts on whichever
    # order the drain happened to take.
    poll_until { session.evaluate_script("((document.getElementById('a').contentWindow.navigator.serviceWorker.controller || {}).scriptURL || '').endsWith('/sw2.js')") }
    urls = match_all(session, via: :top).map {|c| c['url'] }

    expect(urls).to include(a_string_ending_with('/'))
    expect(urls.grep(/#a\z/)).to be_empty
  end

  # An opaque-origin document gets no service-worker container at all in a real browser — a
  # sandboxed one's `navigator.serviceWorker` a SecurityError (Chrome, measured) — so neither a
  # registration nor `ready` can reach it from its own script. (That it is no client the registry
  # gives a controller either — `reportAsClient`'s guard — is what the CSP-sandboxed example below
  # holds: its ping never reaches the worker.)
  it 'gives an opaque-origin frame no registration and never resolves its ready' do
    session = session_with_frames({'boxed' => '/scope/page.html?sandbox=allow-scripts#boxed'}, scope: '/')
    # The frame is cross-origin to us, so it has to report on itself.
    session.execute_script(<<~JS)
      globalThis.__boxed = null;
      window.addEventListener('message', e => { globalThis.__boxed = e.data; }, {once: true});
      document.getElementById('boxed').contentWindow.postMessage('report', '*');
    JS
    poll_until { session.evaluate_script('globalThis.__boxed !== null') }
    report = session.evaluate_script('globalThis.__boxed') or raise 'the sandboxed frame never reported'

    expect(report['origin']).to eq('null')
    expect(report['refused']).to eq('SecurityError')
    expect(report['controller']).to be(false)
    expect(report['registration']).to be(false)
    expect(report['ready']).to be(false)
  end

  # A frame sandboxed WITHOUT allow-same-origin has an opaque origin, so it is NOT CONTROLLED
  # — even though the service worker answered its navigation request, which is the only point
  # at which a CSP-header sandbox could have been known. Keeping it merely out of the client
  # registry would not hold: a controlled frame's first subresource fetch re-registers it from
  # the fetch event. So the load-bearing assertion is that its ping never reaches the worker.
  # `boxed` is built FIRST, so by the time `a`'s ping has arrived, a controlled `boxed` would
  # already have pinged — the ordering is what makes the absence meaningful rather than a race.
  it 'does not control an opaque-origin frame sandboxed by a CSP response header' do
    session = session_with_frames({'boxed' => '/scope/page.html?sandbox=allow-scripts#boxed', 'a' => '/scope/page.html#a'})
    report  = worker_report(session, via: 'a')

    expect(report['pinged']).to include('a')
    expect(report['pinged']).not_to include('boxed')
    expect(report['clients'].map {|c| c['url'] }.grep(/sandbox=/)).to be_empty
  end

  # A dedicated worker is a client of its ORIGIN, exactly like a browsing context: in scope it is
  # controlled and shows up by default, out of scope it is hidden until `includeUncontrolled`.
  # Registering only the CONTROLLED ones would leave the uncontrolled worker invisible to the very
  # option the `controlled` flag exists to serve.
  it 'lists a worker client, and hides an out-of-scope one until includeUncontrolled' do
    session = session_with_frames({'a' => '/scope/page.html#a'})
    session.execute_script("globalThis.__w1 = new Worker('/scope/worker.js'); globalThis.__w2 = new Worker('/outside-worker.js');")
    workers = ->(opts) { match_all(session, via: 'a', options: opts).select {|c| c['type'] == 'worker' }.map {|c| c['url'] } }

    expect(workers.call({'type' => 'all'})).to include(a_string_ending_with('/scope/worker.js'))
    expect(workers.call({'type' => 'all'})).not_to include(a_string_ending_with('/outside-worker.js'))
    every = workers.call({'type' => 'all', 'includeUncontrolled' => true})
    expect(every).to include(a_string_ending_with('/scope/worker.js'))
    expect(every).to include(a_string_ending_with('/outside-worker.js'))
  end

  # A blob: worker's script URL is a UUID no registration scope could ever cover, so scope-matching
  # it leaves it uncontrolled forever. Such a worker takes its service worker from the context that
  # CREATED it, exactly as an about:blank frame does. (A worker with a REAL url still scope-matches
  # — clients-matchall-client-types builds one from an uncontrolled page and expects it controlled.)
  #
  # The creator's controller must be read LIVE, when `new Worker(…)` runs. Here the page is claimed
  # at load, so a host-side snapshot taken when the realm was BUILT would still be empty and the
  # worker would come out uncontrolled.
  it 'gives a blob-URL worker the controller of the context that created it' do
    session = session_with_frames({'a' => '/scope/blob-worker-page.html'})
    poll_until { session.evaluate_script("document.getElementById('a').contentWindow.__ready === true") }
    # A barrier, not a nap: the client record is registered synchronously by worker_spawn, so
    # without this both specs below would pass even if the worker never ran at all.
    expect(session.evaluate_script("document.getElementById('a').contentWindow.__ready")).to be(true)
    urls = match_all(session, via: 'a', options: {'type' => 'worker'}).map {|c| c['url'] }

    expect(urls.size).to eq(1)
    expect(urls.first).to start_with('blob:')
  end

  # The registration map is the ORIGIN's: a frame that neither registered nor is controlled sees the registration its
  # parent made, as an object of its own realm.
  it 'shows a frame the registrations of its origin that another realm made' do
    session = session_with_frames({'out' => '/outside.html'})
    session.execute_script(<<~JS)
      const win = document.getElementById('out').contentWindow;
      Promise.all([win.navigator.serviceWorker.getRegistrations(), win.navigator.serviceWorker.getRegistration('/scope/x')])
        .then(([all, one]) => { globalThis.__regs = [all.map(r => new URL(r.scope).pathname), one && one.active && one.active.state, one instanceof win.ServiceWorkerRegistration]; });
    JS
    poll_until { session.evaluate_script('!!globalThis.__regs') }

    expect(session.evaluate_script('globalThis.__regs')).to eq([['/scope/'], 'activated', true])
  end

  # …and as they are: one unregistered from another realm is gone from it too, and one another realm updated has the
  # new active worker.
  it 'drops from a frame the registration another realm unregistered' do
    session = session_with_frames({'out' => '/outside.html'})
    session.execute_script(<<~JS)
      const win = document.getElementById('out').contentWindow;
      win.navigator.serviceWorker.getRegistration('/scope/x').then(async seen => {
        const reg = await navigator.serviceWorker.getRegistration('/scope/x');
        await reg.unregister();
        const after = await win.navigator.serviceWorker.getRegistration('/scope/x');
        globalThis.__regs = [!!seen, after === undefined, (await win.navigator.serviceWorker.getRegistrations()).length];
      });
    JS
    poll_until { session.evaluate_script('!!globalThis.__regs') }

    expect(session.evaluate_script('globalThis.__regs')).to eq([true, true, 0])
  end

  # A worker another realm's update() activated controls the clients its registration controlled: their controller
  # the new worker, a `controllerchange` fired (Service Workers "Activate").
  it 'hands a controlled frame the worker an update from another realm activated' do
    session = session_with_frames({})
    session.execute_script(<<~JS)
      const activated = (w) => new Promise(res => { const step = () => (w.state === 'activated' ? res() : w.addEventListener('statechange', step, {once: true})); step(); });
      navigator.serviceWorker.register('/sw-versions.js', {scope: '/scope/'}).then(async reg => {
        await activated(reg.installing || reg.waiting || reg.active);
        const f = document.createElement('iframe');
        f.src = '/scope/page.html';
        await new Promise(res => f.addEventListener('load', res, {once: true}), document.body.appendChild(f));
        const sw = f.contentWindow.navigator.serviceWorker, before = sw.controller;
        let changed = false;
        sw.addEventListener('controllerchange', () => { changed = true; });
        await reg.update();
        await activated(reg.installing || reg.waiting || reg.active);
        const now = await sw.getRegistration('/scope/');
        globalThis.__report = [!!before, changed, sw.controller !== before, sw.controller === now.active, sw.controller.state];
      });
    JS
    poll_until { session.evaluate_script('!!globalThis.__report') }

    expect(session.evaluate_script('globalThis.__report')).to eq([true, true, true, true, 'activated'])
  end

  # A srcdoc frame has no URL a scope could match: it takes its creator's controller — the one the creator has when the
  # frame is made, which a claim since the creator's load gave it.
  it 'controls a srcdoc frame made after a claim took its creator' do
    session = session_with_frames({}, scope: '/')
    poll_until { session.evaluate_script('!!navigator.serviceWorker.controller') }
    session.execute_script(<<~JS)
      const f = document.createElement('iframe');
      f.srcdoc = 'srcdoc';
      f.addEventListener('load', () => { globalThis.__srcdocLoaded = true; }, {once: true});
      document.body.appendChild(f);
    JS
    poll_until { session.evaluate_script('globalThis.__srcdocLoaded === true') }
    expect(session.evaluate_script('globalThis.__srcdocLoaded')).to be(true)

    expect(match_all(session, via: :top).map {|c| c['url'] }).to include('about:srcdoc')
  end

  # …and its ORIGIN from that context too — the blob URL entry's environment's — which a srcdoc frame inherits from its
  # parent though its location's is opaque: the worker is one of the service worker's clients, and its blob URL names the
  # origin.
  it 'gives a blob-URL worker made in a srcdoc frame its creator’s origin' do
    session = session_with_frames({'a' => '/scope/page.html#a'})
    session.execute_script(<<~JS)
      const doc = document.getElementById('a').contentDocument;
      const f = doc.createElement('iframe');
      f.srcdoc = 'srcdoc';
      f.addEventListener('load', () => {
        const win = f.contentWindow;
        win.__w = new win.Worker(win.URL.createObjectURL(new win.Blob(['self.onmessage = () => self.postMessage(1);'], {type: 'text/javascript'})));
        win.__w.onmessage = () => { globalThis.__srcdocReady = true; };
        win.__w.postMessage('ping');
      }, {once: true});
      doc.body.appendChild(f);
    JS
    poll_until { session.evaluate_script('globalThis.__srcdocReady === true') }
    expect(session.evaluate_script('globalThis.__srcdocReady')).to be(true)
    urls = match_all(session, via: 'a', options: {'type' => 'worker', 'includeUncontrolled' => true}).map {|c| c['url'] }

    expect(urls).to contain_exactly(a_string_starting_with('blob:http://'))
  end

  # `WindowClient.navigate()` — how a service worker sends a client somewhere ("open the article
  # the notification was about"). Unlike focus(), the worker is waiting on the OUTCOME, so this is
  # a real worker→host→worker round trip: the host navigates and reports where the client LANDED.
  # A frame navigation rebuilds its realm, so reading the landing URL from the realm id we started
  # from gives '' — which the same-origin check then reads as cross-origin and resolves null.
  def navigate_report(session, via:, on:, to:)
    session.execute_script(<<~JS)
      globalThis.__nav = null;
      const win = document.getElementById(#{via.inspect}).contentWindow;
      win.navigator.serviceWorker.addEventListener('message', e => {
        if (e.data && e.data.navigateReport) globalThis.__nav = e.data.navigateReport;
      }, {once: true});
      win.navigator.serviceWorker.controller.postMessage(#{JSON.generate({'navigate' => to, 'on' => on})});
    JS
    poll_until { session.evaluate_script('globalThis.__nav !== null') }
    session.evaluate_script('globalThis.__nav') or raise 'the worker never reported'
  end

  it 'navigates a controlled client and resolves with it' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})
    report  = navigate_report(session, via: 'b', on: '#a', to: '/scope/page.html?navigated')

    expect(report['found']).to be(true)
    expect(report['resolved']).to be(true)
    expect(report['isNull']).to be(false)
    expect(report['isWindowClient']).to be(true)
    expect(report['url']).to end_with('/scope/page.html?navigated')
    # The client really moved — not just the record the worker was handed.
    expect(session.evaluate_script("document.getElementById('a').contentWindow.location.search")).to eq('?navigated')
  end

  # …an entry of the session history, as any navigation to another URL makes (Chrome, Firefox).
  it 'makes a history entry of the navigation, but not of one to where the client is' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})
    before  = session.evaluate_script('history.length')
    navigate_report session, via: 'b', on: '#a', to: '/scope/page.html?navigated'
    navigate_report session, via: 'b', on: '?navigated', to: '/scope/page.html?navigated'

    expect(session.evaluate_script('history.length')).to eq(before + 1)
  end

  # The navigation REBUILDS the frame's realm, and client ids are realm-derived — so the client the
  # promise resolves with must be the context as it is NOW. Resolving with the pre-navigation id
  # hands the worker a client whose postMessage goes nowhere and whose focus() would aim the focus
  # chain at a discarded realm.
  it 'resolves with a client the worker can still reach afterwards' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})
    report  = navigate_report(session, via: 'b', on: '#a', to: '/scope/page.html?navigated')
    live    = match_all(session, via: 'b').map {|c| c['id'] }

    expect(report['id']).to be_a(String)
    expect(live).to include(report['id'])
  end

  # Only a client this worker controls is navigated, as it stands when asked: one `matchAll()` answered uncontrolled is
  # refused, and the same object goes once `claim()` took it (Chrome 158, 2026-12-13).
  it 'navigates a client it has come to control since it listed it' do
    script = <<~JS
      self.onmessage = (e) => e.waitUntil((async () => {
        const client = (await clients.matchAll({includeUncontrolled: true})).find((c) => c.url.endsWith('/scope/page.html'));
        const navigate = (url) => client.navigate(url).then((c) => new URL(c.url).search, (err) => err.name);
        const went = [await navigate('/scope/page.html?before')];
        await clients.claim();
        went.push(await navigate('/scope/page.html?after'));
        e.source.postMessage(went);
      })());
    JS
    page = <<~HTML
      <!doctype html><iframe src="/scope/page.html"></iframe><script>
        onload = async () => {
          navigator.serviceWorker.onmessage = (e) => { window.went = e.data; };
          const worker = (await navigator.serviceWorker.register('/sw.js', {scope: '/scope/'})).installing;
          worker.onstatechange = () => { if (worker.state === 'activated') worker.postMessage(null); };
        };
      </script>
    HTML
    session = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [script]]
      when '/'      then [200, {'content-type' => 'text/html'}, [page]]
      else               [200, {'content-type' => 'text/html'}, ['<!doctype html><p>frame']]
      end
    })
    session.visit '/'
    poll_until { session.evaluate_script('!!window.went') }

    expect(session.evaluate_script('went')).to eq(['TypeError', '?after'])
  end

  # A frame goes to a `data:` URL, whose document is no client of the worker's.
  it 'navigates a frame to a data: URL and resolves with null' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})
    report  = navigate_report(session, via: 'b', on: '#a', to: 'data:text/html,<p>elsewhere')

    expect(report).to include('found' => true, 'resolved' => true, 'isNull' => true)
    session.within_frame('a') { expect(session).to have_css('p', text: 'elsewhere') }
  end

  # …but no top-level client does, a page or a window it opened (Chrome 159) — which another URL navigates.
  it 'navigates a page and a window it opened, but to no data: URL' do
    script = <<~JS
      self.onmessage = (e) => e.waitUntil((async () => {
        await clients.claim();
        const went = [];
        for (const on of ['/', '/popup']) {
          const client = (await clients.matchAll()).find((c) => new URL(c.url).pathname === on);
          went.push(await client.navigate('data:text/html,hi').then(() => 'went', (err) => err.name));
          if (on === '/popup') went.push(await client.navigate('/popup?next').then((c) => new URL(c.url).search));
        }
        e.source.postMessage(went);
      })());
    JS
    page = <<~HTML
      <!doctype html><script>
        onload = async () => {
          window.popup = open('/popup');
          await new Promise((resolve) => popup.addEventListener('load', resolve));
          navigator.serviceWorker.onmessage = (e) => { window.went = e.data; };
          await navigator.serviceWorker.register('/sw.js');
          (await navigator.serviceWorker.ready).active.postMessage(null);
        };
      </script>
    HTML
    session = simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [script]]
      when '/'      then [200, {'content-type' => 'text/html'}, [page]]
      else               [200, {'content-type' => 'text/html'}, ['<!doctype html><p>popup']]
      end
    })
    session.visit '/'
    poll_until { session.evaluate_script('!!window.went') }

    expect(session.evaluate_script('went')).to eq(['TypeError', 'TypeError', '?next'])
    expect(session.evaluate_script('popup.location.search')).to eq('?next')
  end

  # …a client whose URL had no origin of its own — a srcdoc frame's — handed back all the same where it landed in the
  # worker's origin: the result is judged by the service worker's origin, not the client's URL before (SW §4.2.10 step
  # 7.7, sw_registry.rs `client_nav_visible`).
  it 'resolves with a srcdoc client it navigated into its own origin' do
    session = session_with_frames({'b' => '/scope/page.html#b'}, scope: '/')
    session.execute_script(<<~JS)
      const f = document.createElement('iframe');
      f.srcdoc = 'srcdoc';
      f.addEventListener('load', () => { globalThis.__srcdocLoaded = true; }, {once: true});
      document.body.appendChild(f);
    JS
    poll_until { session.evaluate_script('globalThis.__srcdocLoaded === true') }
    report = navigate_report(session, via: 'b', on: 'about:srcdoc', to: '/scope/page.html?navigated')

    expect(report['found']).to be(true)
    expect(report['resolved']).to be(true)
    expect(report['isNull']).to be(false)
    expect(report['url']).to end_with('/scope/page.html?navigated')
  end

  # …and judged by the DOCUMENT's origin, not its URL's: one a sandbox makes opaque at a URL of the worker's origin is
  # another origin than the worker's, so navigate() resolves null (SW §4.2.10).
  it 'resolves with null where the client landed in a document a sandbox made opaque' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})
    report  = navigate_report(session, via: 'b', on: '#a', to: '/scope/sandboxed.html')

    expect(report['found']).to be(true)
    expect(report['resolved']).to be(true)
    expect(report['isNull']).to be(true)
  end

  # Only an HTTP(S) target may be navigated to: about:blank (a client may not be sent back to its
  # initial document) and every non-fetchable scheme reject the same way. Without the scheme rule
  # these resolved with `null` — which the spec reserves for a CROSS-ORIGIN result, so a caller
  # can't tell "went somewhere I may not see" from "was refused".
  it 'rejects a navigate to a non-HTTP(S) url with a TypeError' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'b' => '/scope/page.html#b'})

    ['about:blank', 'file:///', 'view-source://example.com'].each do |target|
      report = navigate_report(session, via: 'b', on: '#a', to: target)

      expect(report['found']).to be(true), "no client matched for #{target}"
      expect(report['resolved']).to be(false), "#{target} resolved instead of rejecting"
      expect(report['name']).to eq('TypeError')
    end
  end

  # navigate() is only for clients this worker CONTROLS — an out-of-scope one is a TypeError, even
  # though `includeUncontrolled` let the worker get hold of it.
  it 'rejects a navigate on a client it does not control' do
    session = session_with_frames({'out' => '/outside.html#out', 'b' => '/scope/page.html#b'})
    report  = navigate_report(session, via: 'b', on: '#out', to: '/outside.html?navigated')

    expect(report['found']).to be(true)
    expect(report['resolved']).to be(false)
    expect(report['name']).to eq('TypeError')
  end

  # Discarding a context must REAP its workers, not merely ask them to stop: the reply-pending
  # counters a worker still holds are released there, and the reset that zeroes them fires only
  # once the LAST worker is gone. Skip it and `worker_pending?` stays true for the rest of the
  # session — `polling?` never goes idle again, so every later negative Capybara assertion burns
  # the full wait. That cost is invisible to a pass/fail spec, so assert the predicate directly.
  it 'stops reporting pending work once a discarded frame’s workers are gone' do
    session = session_with_frames({'a' => '/scope/blob-worker-page.html'})
    poll_until { session.evaluate_script("document.getElementById('a').contentWindow.__ready === true") }
    expect(session.evaluate_script("document.getElementById('a').contentWindow.__ready")).to be(true)
    # A LISTEN-ONLY worker: it receives and never posts back, so nothing ever releases the
    # in-flight count this message takes out. That is the shape that pins the counter.
    session.execute_script(<<~JS)
      const win = document.getElementById('a').contentWindow;
      win.__mute = new win.Worker(URL.createObjectURL(new Blob(['self.onmessage = () => {};'], {type: 'text/javascript'})));
      win.__mute.postMessage('never answered');
    JS
    5.times { session.evaluate_script('1') }
    browser = session.driver.browser
    posted      = Capybara::Simulated::Native::WorkerHost::POSTED
    worker_host = browser.instance_variable_get(:@worker_host)
    expect(worker_host.owed(posted)).to be > 0   # the leak is armed

    session.execute_script("document.getElementById('a').remove();")
    # Barrier on the effect itself, not a fixed number of ticks: a reply already on the outbox
    # makes `worker_pending?` legitimately true for a tick or two, and how many ticks that takes
    # is load-dependent (this failed on CI as a flat `5.times` drain). A LEAKED counter never
    # clears, so the loop simply runs out and the assertions below still catch it.
    50.times do
      break unless browser.worker_pending?

      session.evaluate_script('1')
      sleep 0.02
    end

    # Only the service worker may be left — the frame's workers are gone from @workers.
    expect(browser.instance_variable_get(:@workers).keys.map {|h| worker_host.worker_kind(h) }).to all(eq('service'))
    expect(worker_host.owed(posted)).to eq(0)
    expect(browser.worker_pending?).to be(false)
  end

  # A service worker can look for clients while its own script is still EVALUATING. The mirror is
  # seeded at spawn for that, and the FOCUS chain has to ride along: `focused` is browser state the
  # worker isolate cannot ask for, so without it such a worker sees every client unfocused — and
  # `matchAll` hands them back in creation order instead of focus-first.
  it 'lets a worker see clients, and their focus, while its script is still evaluating' do
    session = simulated_session(app)
    session.visit '/'
    session.execute_script("document.getElementById('top').focus();")
    session.execute_script(<<~JS)
      globalThis.__early = null;
      navigator.serviceWorker.register('/sw-early.js', {scope: '/'}).then(async reg => {
        const w = reg.installing || reg.waiting || reg.active;
        await new Promise(res => { if (w.state === 'activated') return res(); w.addEventListener('statechange', () => { if (w.state === 'activated') res(); }); });
        navigator.serviceWorker.addEventListener('message', e => { globalThis.__early = e.data.early; }, {once: true});
        globalThis.__armed = true;
      });
    JS
    # `clients.claim()` rides the worker outbox, so activation resolving does not mean this page has
    # a controller yet — wait for the handover itself before asking.
    poll_until { session.evaluate_script('globalThis.__armed === true && !!navigator.serviceWorker.controller') }
    session.execute_script("navigator.serviceWorker.controller.postMessage('report');")
    poll_until { session.evaluate_script('globalThis.__early !== null') }
    early = session.evaluate_script('globalThis.__early') or raise 'the worker never reported'

    expect(early.map {|c| c['url'] }).to include(a_string_ending_with('/'))
    expect(early.find {|c| c['url'].end_with?('/') }['focused']).to be(true)
  end

  # A dedicated worker is owned by the browsing context that created it: discarding the context
  # terminates the worker. Leaving it running leaks a thread AND leaves a client in matchAll that
  # nothing can ever reach.
  it 'terminates a frame’s workers when the frame is discarded' do
    session = session_with_frames({'a' => '/scope/blob-worker-page.html', 'b' => '/scope/page.html#b'})
    poll_until { session.evaluate_script("document.getElementById('a').contentWindow.__ready === true") }
    # A barrier, not a nap: the client record is registered synchronously by worker_spawn, so
    # without this both specs below would pass even if the worker never ran at all.
    expect(session.evaluate_script("document.getElementById('a').contentWindow.__ready")).to be(true)
    expect(match_all(session, via: 'b', options: {'type' => 'worker'}).size).to eq(1)

    session.execute_script("document.getElementById('a').remove();")

    expect(match_all(session, via: 'b', options: {'type' => 'worker'})).to be_empty
  end

  # `worker.terminate()` destroys the client, and matchAll must stop listing it — the same leak
  # a disposed frame realm is unregistered to avoid.
  it 'drops a worker client when the worker is terminated' do
    session = session_with_frames({'a' => '/scope/page.html#a'})
    session.execute_script("globalThis.__w = new Worker('/scope/worker.js');")
    listed = ->{ match_all(session, via: 'a', options: {'type' => 'all'}).map {|c| c['url'] } }
    expect(listed.call).to include(a_string_ending_with('/scope/worker.js'))

    session.execute_script('globalThis.__w.terminate();')

    expect(listed.call).not_to include(a_string_ending_with('/scope/worker.js'))
  end

  # `client.postMessage` to a WORKER client targets that worker's own `navigator.serviceWorker`
  # 'message' event — a worker has the container just as a document does. Landing it on the
  # worker's creator-facing `self.onmessage` instead would deliver a spurious message (and, since
  # that path expects a serialized string, a null one).
  it 'delivers a message to a worker client through its navigator.serviceWorker' do
    session = session_with_frames({'a' => '/scope/page.html#a'})
    session.execute_script(<<~JS)
      globalThis.__fromWorker = null;
      globalThis.__w = new Worker('/scope/worker.js');
      globalThis.__w.onmessage = e => { globalThis.__fromWorker = e.data; };
    JS
    worker_report(session, via: 'a', post_to: '/scope/worker.js')
    poll_until { session.evaluate_script('globalThis.__fromWorker !== null') }
    got = session.evaluate_script('globalThis.__fromWorker') or raise 'the worker never relayed'

    expect(got).to eq({'fromSW' => {'relayed' => '/scope/worker.js'}})
  end

  # A SECOND service worker registered later starts with an empty mirror, and every context that
  # already existed is one of its clients too. Gating the re-report on "the registry is empty"
  # rather than "this worker is new" left it blind to everything built before it.
  it 'gives a later-registered worker the clients that already existed' do
    session = session_with_frames({'a' => '/scope/page.html#a'}, scope: '/scope/')
    session.execute_script(<<~JS)
      globalThis.__ready2 = false;
      navigator.serviceWorker.register('/sw2.js', {scope: '/'}).then(async reg => {
        const w = reg.installing || reg.waiting || reg.active;
        await new Promise(res => { if (w.state === 'activated') return res(); w.addEventListener('statechange', () => { if (w.state === 'activated') res(); }); });
        globalThis.__ready2 = true;
      });
    JS
    # `clients.claim()` rides the worker outbox, so activation resolving does not mean the top
    # page has a controller yet — wait for the handover itself, not for something near it.
    poll_until { session.evaluate_script('globalThis.__ready2 === true && !!navigator.serviceWorker.controller') }
    # Ask the SECOND worker (it controls the top page, which is outside '/scope/').
    urls = match_all(session, via: :top, options: {'includeUncontrolled' => true}).map {|c| c['url'] }

    expect(urls).to include(a_string_ending_with('#a'))
    expect(urls).to include(a_string_ending_with('/'))
  end

  # An auxiliary window is a top-level browsing context: focus inside it does NOT make its opener
  # focused (`document.hasFocus()` is false there). The focus chain walks PARENT frames, and a
  # window realm records parent 0 for "no parent frame" — which must not be read as "nested in
  # the main window".
  it 'does not focus the opener when an auxiliary window takes focus' do
    session = session_with_frames({'a' => '/scope/page.html#a'}, scope: '/')
    session.execute_script("document.getElementById('top').focus();")
    expect(match_all(session, via: 'a').find {|c| c['frameType'] == 'top-level' }['focused']).to be(true)

    session.execute_script(<<~JS)
      globalThis.__popup = window.open();
      globalThis.__popup.document.body.innerHTML = '<input id="p">';
      globalThis.__popup.document.getElementById('p').focus();
      globalThis.__popup.focus();
    JS
    clients = match_all(session, via: 'a', options: {'includeUncontrolled' => true})

    expect(clients.find {|c| c['frameType'] == 'top-level' }['focused']).to be(false)
    expect(clients.select {|c| c['focused'] }.map {|c| c['frameType'] }).to eq(['auxiliary'])
  end

  it 'includes a frame the CSP header sandboxes WITH allow-same-origin' do
    session = session_with_frames({'a' => '/scope/page.html#a', 'boxed' => '/scope/page.html?sandbox=allow-scripts+allow-same-origin#boxed'})
    urls    = match_all(session, via: 'a').map {|c| c['url'] }

    expect(urls.grep(/#boxed\z/).size).to eq(1)
  end
end
