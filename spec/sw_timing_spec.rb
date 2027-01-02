# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'

# What Navigation Timing and Resource Timing tell of a request a service worker was offered (Service Workers "Handle
# Fetch"): `workerStart`, when it was offered; a navigation's `fetchStart`, when its fetch event was dispatched; the
# response from the worker's answer on, or the network's after the worker let it go. The times are the virtual clock's,
# in units of a second here (from 200 ms short of it), and Chrome 159's within what its processes take, but where an
# example says otherwise (Firefox 162 has `workerStart` 0 whatever a worker does: the text decides). A page's clock shows
# the real time scripts took too: hundreds of milliseconds of a worker's first event on a busy machine.
RSpec.describe "a request's timing with a service worker", :app_answers_every_host do
  include PollUntil

  SW_TIMING_HTML    = "new Response('<!doctype html>made', {headers: {'content-type': 'text/html'}})"
  SW_TIMING_HELPERS = <<~JS
    const wait = (ms) => new Promise((r) => setTimeout(r, ms));
    const units = (t) => Math.floor((t + 200) / 1000);
    window.times = (e) => ({
      worker:    e.workerStart > 0 ? units(e.workerStart - e.startTime) : null,
      redirects: e.redirectEnd > 0 ? units(e.redirectEnd - e.startTime) : null,
      at:        [e.fetchStart, e.requestStart, e.responseStart, e.responseEnd].map((t) => (t > 0 ? units(t - e.startTime) : null)),
      transfer:  e.transferSize,
      protocol:  e.nextHopProtocol
    });
    window.navigation_ = (w) => times(w.performance.getEntriesByType('navigation')[0]);
    window.entry = async (w, url) => {
      const name = new URL(url, location.href).href;
      for (;;) {
        const entries = w.performance.getEntriesByName(name, 'resource');
        if (entries.length > 0) return times(entries[0]);
        await wait(20);
      }
    };
    window.registered = async (state) => {
      const registration = await navigator.serviceWorker.register('/sw.js', {scope: '/s/'});
      const worker = registration.installing || registration.waiting || registration.active;
      while (worker.state !== state && worker.state !== 'activated') await new Promise((r) => worker.addEventListener('statechange', r, {once: true}));
    };
    window.framed = async (url) => {
      const frame = document.createElement('iframe');
      frame.src = url;
      const loaded = new Promise((r) => { frame.onload = r; });
      document.body.append(frame);
      await loaded;
      return frame;
    };
  JS

  def session_with(worker)
    @requests = []
    app       = lambda {|env|
      @requests << env['PATH_INFO']
      query = Rack::Utils.parse_query(env['QUERY_STRING'])
      sleep query['sleep'].to_f / 1000 if query['sleep']
      allowed = query['tao'] ? {'timing-allow-origin' => '*'} : {}
      next [302, {**allowed, 'location' => query['to']}, []] if query['to']

      case env['PATH_INFO']
      when '/sw.js'     then [200, {'content-type' => 'text/javascript', 'service-worker-allowed' => '/'}, ["const wait = (ms) => new Promise((r) => setTimeout(r, ms));\n#{worker}"]]
      when '/s/importer.js' then [200, {'content-type' => 'text/javascript'}, [query['script']]]
      when /\.svg\z/    then [200, {'content-type' => 'image/svg+xml'}, ["<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'/>"]]
      when /\.js\z/     then [200, {'content-type' => 'text/javascript'}, ['//']]
      when /\.css\z/    then [200, {'content-type' => 'text/css'}, ['a {}']]
      when /\.txt\z/    then [200, {'content-type' => 'text/plain', 'access-control-allow-origin' => '*', **allowed}, ['text']]
      when '/s/blank'   then [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\"><script>#{SW_TIMING_HELPERS}</script>"]]
      when %r{\A/[so]/} then [200, {'content-type' => 'text/html', **allowed}, ['<!doctype html>served']]
      else [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\"><script>#{SW_TIMING_HELPERS}</script><body>"]]
      end
    }
    simulated_session(app).tap {|session| session.visit '/' }
  end

  def answer(session, js)
    session.execute_script "window.got = null; (async () => { #{js} })().then((v) => { window.got = v; }, (e) => { window.got = String(e); });"
    poll_until { session.evaluate_script('window.got') }
  end

  # The navigation of a frame to `url`: its document's entry of it, and its container's.
  def navigated(worker, url, state: 'activated')
    answer(session_with(worker), <<~JS).values_at('own', 'container')
      await registered(#{state.to_json});
      const frame = await framed(#{url.to_json});
      return {own: navigation_(frame.contentWindow), container: await entry(window, #{url.to_json})};
    JS
  end
  def handling(body) = "onfetch = (e) => { if (e.request.url.includes('/s/hit')) { #{body} } };"
  def times(worker, redirects, at, transfer, protocol = '')
    {'worker' => worker, 'redirects' => redirects, 'at' => at, 'transfer' => transfer, 'protocol' => protocol}
  end
  SERVED = '<!doctype html>served'.bytesize + 300

  describe "a navigation's" do
    it 'is its answer from the head of it to its end, one the worker made over no wire' do
      streamed = <<~JS
        const body = () => new ReadableStream({async start(c) { c.enqueue(new Uint8Array(8)); await wait(3000); c.close(); }});
        e.respondWith(wait(2000).then(() => new Response(body(), {headers: {'content-type': 'text/html'}})));
      JS
      expect(navigated(handling(streamed), '/s/hit')).to eq([times(0, nil, [0, 0, 2, 5], 0)] * 2)
    end

    it "is the network's response the worker hands on" do
      expect(navigated(handling('e.respondWith(fetch(e.request));'), '/s/hit?sleep=2000')).to eq([times(0, nil, [0, 0, 2, 2], SERVED)] * 2)
    end

    it "asks the network as the worker lets it go, the time its handler's script took before" do
      spin = handling('const t = performance.now(); while (performance.now() - t < 2000);')
      expect(navigated(spin, '/s/hit?sleep=3000')).to eq([times(0, nil, [0, 2, 5, 5], SERVED, 'http/1.1')] * 2)
    end

    # (…Chrome's `workerStart` comes after the wait, where the text's "start time" is before it)
    it 'waits for the worker to activate before its fetch event' do
      worker = "onactivate = (e) => e.waitUntil(wait(3000)); #{handling("e.respondWith(wait(2000).then(() => #{SW_TIMING_HTML}));")}"
      own, container = navigated(worker, '/s/hit', state: 'activating')
      expect(own).to eq(times(0, nil, [3, 3, 5, 5], 0))
      expect(container).to eq(times(0, nil, [0, 0, 5, 5], 0))
    end

    it 'is of the last hop of a redirected one alone' do
      worker = handling("e.respondWith(wait(2000).then(() => #{SW_TIMING_HTML}));")
      expect(navigated(worker, '/o/r?sleep=1000&to=/s/hit')).to eq([times(1, 1, [1, 1, 3, 3], 0)] * 2)
    end
    it 'is none where a redirect of its worker leads out of its scope' do
      worker = handling("e.respondWith(wait(2000).then(() => Response.redirect('/o/x?sleep=1000')));")
      expect(navigated(worker, '/s/hit')).to eq([times(nil, 2, [2, 2, 3, 3], SERVED, 'http/1.1')] * 2)
    end

    it "is the network's after its wait for a worker that is gone by then" do
      worker = "onactivate = (e) => e.waitUntil(wait(3000).then(() => registration.unregister())); #{handling("e.respondWith(#{SW_TIMING_HTML});")}"
      own, container = navigated(worker, '/s/hit?sleep=1000', state: 'activating')
      expect([own, container].map {|t| t.values_at('worker', 'at') }).to eq([[nil, [3, 3, 4, 4]], [nil, [0, 3, 4, 4]]])
    end

    # (…the network's response, asked for beside the handler and once, whatever the handler's script took: Chrome; Firefox
    # has no such route)
    it "is the network's where its route races it with the handler, and the network wins" do
      worker  = "oninstall = (e) => e.waitUntil(e.addRoutes({condition: {urlPattern: '/s/*'}, source: 'race-network-and-fetch-handler'}));"
      session = session_with("#{worker} #{handling('')}")
      got     = answer(session, "await registered('activated'); return navigation_((await framed('/s/hit?sleep=2000')).contentWindow);")
      expect(got).to eq(times(0, nil, [0, 0, 2, 2], SERVED))
      expect(@requests.count('/s/hit')).to eq(1)
    end

    # (…Chrome's answers, but that it has no `workerCacheLookupStart` for a cache that had nothing, and a `workerStart` for
    # every subresource, where Service Workers "Handle Fetch" sets the one, and "Create Fetch Event and Dispatch" alone the
    # other; Firefox has no router)
    it "tells how its worker's router rules routed it" do
      worker = <<~JS
        oninstall = (e) => e.waitUntil((async () => {
          const cache = await caches.open('c');
          await cache.put('/s/cached', new Response('cached', {headers: {'content-type': 'text/html'}}));
          await cache.put('/s/a.js', new Response('', {headers: {'content-type': 'text/javascript'}}));
          const route = (urlPattern, source) => e.addRoutes({condition: {urlPattern}, source});
          await route('/s/network*', 'network');
          await route('/s/*event', 'fetch-event');
          await route('/s/*.js', 'cache');
          await route('/s/cached*', {cacheName: 'c'});
        })());
        onfetch = (e) => { if (e.request.url.endsWith('made-event')) e.respondWith(new Response('made', {headers: {'content-type': 'text/html'}})); };
      JS
      session = session_with(worker)
      got     = answer(session, <<~JS)
        await registered('activated');
        const routed = (e) => [e.workerMatchedSourceType, e.workerFinalSourceType, e.workerStart > 0, e.workerRouterEvaluationStart > 0, e.workerCacheLookupStart > 0];
        const own = async (url) => {
          const w = (await framed(url)).contentWindow;
          const entries = [w.performance.getEntriesByType('navigation')[0], performance.getEntriesByName(new URL(url, location.href).href)[0]].map(routed);
          if (String(entries[0]) !== String(entries[1])) throw new Error(JSON.stringify(entries));
          return entries[0];
        };
        const w = (await framed('/s/blank')).contentWindow;
        const script = async (url) => {
          const s = Object.assign(w.document.createElement('script'), {src: url});
          const over = new Promise((r) => { s.onload = s.onerror = r; });
          w.document.head.append(s);
          await over;
          return routed(w.performance.getEntriesByName(new URL(url, location.href).href)[0]);
        };
        return {
          network: await own('/s/network'),
          event:   await own('/s/made-event'),
          through: await own('/s/an-event'),
          cached:  await own('/s/cached'),
          missed:  await own('/s/cached?1'),
          none:    await own('/s/none'),
          script:  [await script('/s/a.js'), await script('/s/b.js'), await script('/s/network.js')]
        };
      JS
      expect(got).to eq(
        'network' => ['network', 'network', false, true, false],
        'event'   => ['fetch-event', 'fetch-event', true, true, false],
        'through' => ['fetch-event', 'network', true, true, false],
        'cached'  => ['cache', 'cache', false, true, true],
        'missed'  => ['cache', 'network', false, true, true],
        'none'    => ['', '', true, true, false],
        'script'  => [['cache', 'cache', false, true, true], ['cache', 'network', false, true, true], ['network', 'network', false, true, false]]
      )
    end

    it 'is none of a worker with no fetch handler' do
      expect(navigated('', '/s/hit?sleep=2000')).to eq([times(nil, nil, [0, 0, 2, 2], SERVED, 'http/1.1')] * 2)
    end

    it "is a visit's, in a window whose worker another hosts too" do
      session = session_with(handling('e.respondWith(wait(2000).then(() => fetch(e.request)));'))
      answer(session, "await registered('activated'); return true;")
      own     = "(() => { const e = performance.getEntriesByType('navigation')[0]; const at = (t) => Math.floor((t + 200) / 1000); return [e.workerStart > 0 && e.workerStart <= e.fetchStart, at(e.workerStart), at(e.responseStart)]; })()"
      session.visit '/s/hit?sleep=3000'
      expect(session.evaluate_script(own)).to eq([true, 0, 5])
      session.switch_to_window session.open_new_window
      session.visit '/s/hit?sleep=3000'
      expect(session.evaluate_script(own)).to eq([true, 0, 5])
    end

    it 'orders the activation, the fetch event and its handler on their absolute times' do
      worker = <<~JS
        onactivate = (e) => e.waitUntil((async () => { await wait(1000); self.activated = performance.timeOrigin + performance.now(); })());
        #{handling("const now = performance.timeOrigin + performance.now(); e.respondWith(new Response(JSON.stringify([self.activated, now]), {headers: {'content-type': 'text/html'}}));")}
      JS
      session = session_with(worker)
      expect(answer(session, <<~JS)).to eq([true, true, true, true])
        await registered('activating');
        const w = (await framed('/s/hit')).contentWindow;
        const [activated, handled] = JSON.parse(w.document.body.textContent);
        const e = w.performance.getEntriesByType('navigation')[0];
        const at = (t) => w.performance.timeOrigin + t;
        return [at(e.workerStart) < activated, activated < at(e.fetchStart), at(e.fetchStart) < handled, handled < at(e.responseStart) + 1];
      JS
    end
  end

  describe "a navigation preload's" do
    let(:preload) { 'onactivate = (e) => e.waitUntil(registration.navigationPreload.enable());' }

    it "comes in as long after the fetch event as its server took, beside the worker's own work" do
      expect(navigated("#{preload} #{handling('e.respondWith(wait(1000).then(() => e.preloadResponse));')}", '/s/hit?sleep=2000')).to eq([times(0, nil, [0, 0, 2, 2], SERVED)] * 2)
      expect(navigated("#{preload} #{handling("e.respondWith(#{SW_TIMING_HTML});")}", '/s/hit?sleep=2000')).to eq([times(0, nil, [0, 0, 0, 0], 0)] * 2)
    end

    # (…Chrome files it a task after the promise settles; WPT navigation-preload/resource-timing waits for it)
    it "files one entry in the worker's timeline" do
      worker = "#{preload} #{handling(<<~JS)}"
        e.respondWith(e.preloadResponse.then(() => {
          const entries = performance.getEntriesByType('resource').map((r) => [r.name, r.initiatorType, Math.floor((r.duration + 200) / 1000), r.transferSize]);
          return new Response(JSON.stringify(entries), {headers: {'content-type': 'text/html'}});
        }));
      JS
      session = session_with(worker)
      got     = answer(session, "await registered('activated'); return [location.origin, (await framed('/s/hit?sleep=2000')).contentDocument.body.textContent];")
      expect(JSON.parse(got[1])).to eq([["#{got[0]}/s/hit?sleep=2000", 'navigation', 2, SERVED]])
    end
  end

  describe "a subresource's" do
    def fetched(worker, url)
      answer(session_with(worker), <<~JS)
        await registered('activated');
        const w = (await framed('/s/blank')).contentWindow;
        await (await w.fetch(#{url.to_json})).text();
        return await entry(w, #{url.to_json});
      JS
    end

    it "is its worker's answer, offered as it was made" do
      expect(fetched(handling("e.respondWith(wait(2000).then(() => new Response('made')));"), '/s/hit.txt')).to eq(times(0, nil, [0, 0, 2, 2], 0))
    end

    it "is the network's as the worker lets it go" do
      spin = handling('const t = performance.now(); while (performance.now() - t < 2000);')
      expect(fetched(spin, '/s/hit.txt?sleep=3000')).to eq(times(0, nil, [0, 2, 5, 5], 304, 'http/1.1'))
    end

    # (…both engines show the page its own worker's `workerStart` where the rest is hidden: Chrome, and WPT
    # service-workers/resource-timing.sub, which the text's "opaque timing info" has 0)
    it "shows of another origin's what its Timing-Allow-Origin lets it, but when its own worker was offered it" do
      hidden = 'http://other.test/s/hit.txt?sleep=2000'
      expect(fetched(handling(''), hidden)).to eq(times(0, nil, [0, nil, nil, 2], 0))
      expect(fetched(handling('e.respondWith(fetch(e.request));'), "#{hidden}&tao=1")).to eq(times(0, nil, [0, 0, 2, 2], 0))
    end

    it "shows none of another origin's response a worker answers the page's own request with" do
      worker = handling("e.respondWith(fetch('http://other.test/o/x.txt?sleep=2000'));")
      expect(fetched(worker, '/s/hit.txt')).to eq(times(0, nil, [0, nil, nil, 2], 0))
    end

    it "is an image's, a script's, a style sheet's and a synchronous request's too" do
      session = session_with(handling("e.respondWith(wait(2000).then(() => new Response('', {headers: {'content-type': new URL(e.request.url).searchParams.get('type')}})));"))
      got     = answer(session, <<~JS)
        await registered('activated');
        const w = (await framed('/s/blank')).contentWindow, d = w.document;
        const urls = ['/s/hit?type=image/png', '/s/hit?type=text/javascript', '/s/hit?type=text/css', '/s/hit?type=text/plain'];
        const elements = [['img', {src: urls[0]}], ['script', {src: urls[1]}], ['link', {rel: 'stylesheet', href: urls[2]}]];
        const seen = [];
        for (const [name, attributes] of elements) {
          d.head.append(Object.assign(d.createElement(name), attributes));
          seen.push(await entry(w, attributes.src || attributes.href));
        }
        const xhr = new w.XMLHttpRequest();
        xhr.open('GET', urls[3], false);
        xhr.send();
        seen.push(await entry(w, urls[3]));
        return seen;
      JS
      expect(got).to eq([times(0, nil, [0, 0, 2, 2], 0)] * 4)
    end

    # (…Chrome's `redirectStart` and `requestStart` part from these; the times of what each waited for are its)
    it 'is of the last hop of one its worker redirects, whatever its kind, its page waiting as long' do
      worker = handling(<<~JS)
        const url = new URL(e.request.url), type = {js: 'text/javascript', css: 'text/css', svg: 'image/svg+xml'}[url.pathname.split('.')[1]];
        if (url.searchParams.has('made')) e.respondWith(new Response("<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'/>".slice(type === 'image/svg+xml' ? 0 : 999), {headers: {'content-type': type}}));
        else e.respondWith(wait(1000).then(() => Response.redirect(url.searchParams.get('next'))));
      JS
      session = session_with(worker)
      kinds   = {
        image:   ['img', 'svg', {}, 'src'],
        script:  ['script', 'js', {}, 'src'],
        module:  ['script', 'js', {type: 'module'}, 'src'],
        sheet:   ['link', 'css', {rel: 'stylesheet'}, 'href'],
        preload: ['link', 'css', {rel: 'preload', as: 'style'}, 'href']
      }
      got = answer(session, <<~JS)
        await registered('activated');
        const w = (await framed('/s/blank')).contentWindow, d = w.document, seen = {};
        const through = async (kind, name, extension, attributes, source, next) => {
          const url = `/s/hit.${extension}?kind=${kind}&next=${encodeURIComponent(next)}`;
          const element = Object.assign(d.createElement(name), attributes, {[source]: url});
          const began = w.performance.now(), over = new Promise((r) => { element.onload = () => r('load'); element.onerror = () => r('error'); });
          d.head.append(element);
          const event = await over;
          const elapsed = w.performance.now() - began, {worker, redirects, at} = await entry(w, url);
          const [{duration}] = w.performance.getEntriesByName(new URL(url, location.href).href, 'resource');
          return [event, elapsed > duration - 1, worker, redirects, at.slice(2)];
        };
        // (…the script time of the worker's first event is on the page's clock with its answer, and none on the event loop's,
        // which its next timer falls due on: that event over, and the loop's clock past it, before any is timed)
        await w.fetch('/s/hit.svg?made=first');
        await wait(1000);
        for (const [kind, [name, extension, attributes, source]] of Object.entries(#{kinds.to_json})) {
          seen[kind] = [
            await through(kind, name, extension, attributes, source, `/s/hit.${extension}?made=${kind}`),
            await through(kind, name, extension, attributes, source, `/s/on.${extension}?kind=${kind}&sleep=2000`)
          ];
        }
        return seen;
      JS
      expect(got).to eq(kinds.to_h {|kind, _| [kind.to_s, [['load', true, 1, 1, [1, 1]], ['load', true, 1, 1, [3, 3]]]] })
    end

    it "is an import's in a worker, whose clock is on by what it waited" do
      session = session_with(handling("e.respondWith(wait(1000).then(() => new Response('', {headers: {'content-type': 'text/javascript'}})));"))
      script  = <<~JS
        const began = performance.now();
        importScripts('/s/hit.js');
        postMessage([performance.now() - began, performance.getEntriesByType('resource')[0].duration]);
      JS
      got = answer(session, <<~JS)
        await registered('activated');
        const w = (await framed('/s/blank')).contentWindow;
        const worker = new w.Worker('/s/importer.js?script=' + encodeURIComponent(#{script.to_json}));
        return await new Promise((r) => { worker.onmessage = (e) => r(e.data); });
      JS
      # (…up to a frame late: FRAME_STEP_MS, and its scripts' time; 2000 were it counted twice)
      expect(got).to all(be_between(999, 1500))
    end

    it "is a streamed answer's to an XMLHttpRequest, which completes with it" do
      worker = handling(<<~JS)
        e.respondWith(new Response(new ReadableStream({async start(c) { c.enqueue(new Uint8Array(8)); await wait(3000); c.enqueue(new Uint8Array(8)); c.close(); }})));
      JS
      got = answer(session_with(worker), <<~JS)
        await registered('activated');
        const w = (await framed('/s/blank')).contentWindow;
        const xhr = new w.XMLHttpRequest(), url = '/s/hit.txt';
        xhr.open('GET', url);
        const over = new Promise((r) => { xhr.onloadend = () => r(w.performance.getEntriesByType('resource').length); });
        xhr.send();
        const filed = await over;
        const aborted = new w.XMLHttpRequest(), events = [];
        for (const type of ['load', 'abort', 'loadend']) aborted.addEventListener(type, () => events.push(type));
        aborted.open('GET', url + '?2');
        aborted.send();
        await wait(1000);
        aborted.abort();
        await wait(4000);
        return [filed, xhr.responseText.length, await entry(w, url), events];
      JS
      expect(got).to eq([1, 16, times(0, nil, [0, 0, 0, 3], 0), %w[abort loadend]])
    end

    it 'is given up on with its document, a streamed answer to an XMLHttpRequest under way' do
      worker = handling(<<~JS)
        e.respondWith(new Response(new ReadableStream({async start(c) { c.enqueue(new Uint8Array(8)); await wait(3000); c.close(); }})));
      JS
      got = answer(session_with(worker), <<~JS)
        await registered('activated');
        const w = (await framed('/s/blank')).contentWindow;
        const xhr = new w.XMLHttpRequest(), events = [];
        for (const type of ['load', 'abort', 'loadend']) xhr.addEventListener(type, () => events.push([type, xhr.status, xhr.responseText.length]));
        xhr.open('GET', '/s/hit.txt');
        xhr.send();
        await wait(1000);
        w.stop();
        await wait(4000);
        return events;
      JS
      expect(got).to eq([['abort', 0, 0], ['loadend', 0, 0]])
    end

    # (…Chrome; Firefox has no such route)
    it 'is as long as its server took where its route races the network with the handler, and the network wins' do
      worker = "oninstall = (e) => e.waitUntil(e.addRoutes({condition: {urlPattern: '/s/*.txt'}, source: 'race-network-and-fetch-handler'}));"
      {
        'through'  => '',
        'streamed' => 'const t = performance.now(); while (performance.now() - t < 250); e.respondWith(new Response(new ReadableStream()));'
      }.each do |name, body|
        got = answer(session_with("#{worker} #{handling(body)}"), <<~JS)
          await registered('activated');
          const w = (await framed('/s/blank')).contentWindow, order = [];
          setTimeout(() => order.push('50'), 50);
          setTimeout(() => order.push('500'), 500);
          const began = performance.now();
          const text = await (await w.fetch('/s/hit.txt?sleep=200')).text();
          order.push(text);
          const took = performance.now() - began;
          await wait(500);
          // (…as much short of the server's 200 ms as the page's clock was ahead by its scripts' time as it asked)
          return [order, took > 100];
        JS
        expect([name, *got]).to eq([name, %w[50 text 500], true])
      end
    end
  end
end
