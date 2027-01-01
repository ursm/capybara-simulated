# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The module map (module_map.rs): a document's modules keyed by (URL, module type), the module type its import's `type`
# attribute names — never its URL — and a module script's graph fetched as it is prepared, each module's imports fetched
# as it comes in, in parallel, the script run once its last module is in. Every expectation is Chrome's and Firefox's
# (csim-bench mod8 probes, 2026-11-27).
RSpec.describe 'the module map' do
  MODULE_MAP_TYPES = {
    'js'   => 'text/javascript',
    'json' => 'application/json',
    'css'  => 'text/css',
    'txt'  => 'text/plain',
    'html' => 'text/html'
  }.freeze

  # A page whose script logs into `L` (shown in `#out` once its title is `done`), and the files it fetches: a fixed body
  # at each path of `files`, `?ct=` naming the response's type in place of its extension's, `/slow/<ms>/…` the same file
  # as late; `/redir?to=` a redirect; every request counted (`/counts`).
  let(:counts) { Hash.new(0) }
  let(:referers) { {} }

  def session_of(page, files = {})
    counts, referers = self.counts, self.referers
    simulated_session(lambda {|env|
      path, query = env['PATH_INFO'], Rack::Utils.parse_query(env['QUERY_STRING'])
      referers[[path, env['QUERY_STRING']].reject(&:empty?).join('?')] = env['HTTP_REFERER']
      next [200, {'content-type' => 'application/json'}, [counts.to_json]] if path == '/counts'
      next [302, {'location' => query['to']}, []] if path == '/redir'

      counts[[path, env['QUERY_STRING']].reject(&:empty?).join('?')] += 1
      if (slow = path.match(%r{\A/slow/(\d+)(/.*)\z}))
        sleep(slow[1].to_i / 1000.0)
        path = slow[2]
      end
      next [200, {'content-type' => 'text/html'}, [<<~HTML]] if path == '/'
        <!DOCTYPE html><meta charset="utf-8"><title>x</title><pre id="out"></pre>
        <script>
          const L = window.L = [];
          onerror = (message, file, line, column, error) => L.push('error:' + (error && error.name));
          window.done = () => { document.getElementById('out').textContent = L.join(' '); document.title = 'done'; };
        </script>#{page}
      HTML
      next [404, {}, ['']] unless files.key?(path)

      headers = {'content-type' => query['ct'] || MODULE_MAP_TYPES.fetch(path.split('.').last, 'text/plain')}
      headers['cache-control'] = 'max-age=3600' if query.key?('fresh')
      headers['cache-control'] = 'no-store' if query.key?('nostore')
      [200, headers, [files[path]]]
    })
  end

  def log_of(page, files = {})
    session = session_of(page, files)
    session.visit '/'
    expect(session).to have_title('done', wait: 10)
    session.find('#out', visible: :all).text(:all)
  end

  describe 'a module type' do
    let(:files) {
      {
        '/d.json'  => '{"x": 1}',
        '/d.txt'   => '{"x": 2}',
        '/p.json'  => '{"__proto__": {"p": 1}, "a": [-0, {"__proto__": null}]}',
        '/bad.json' => '{"x": 1,}',
        '/s.css'   => 'p { color: rgb(1, 2, 3) }',
        '/t.txt'   => "hello\n",
        '/x.js'    => "L.push('x-ran'); export const x = 1;"
      }
    }

    it 'is the one its `type` attribute names, whatever the URL' do
      expect(log_of(<<~HTML, files)).to eq('json:1 txt-as-json:2 text:"hello\\n" css:CSSStyleSheet:1')
        <script type="module">
          import a from '/d.json' with { type: 'json' };
          import b from '/d.txt?ct=application/json' with { type: 'json' };
          import t from '/t.txt' with { type: 'text' };
          import s from '/s.css' with { type: 'css' };
          L.push('json:' + a.x, 'txt-as-json:' + b.x, 'text:' + JSON.stringify(t), 'css:' + s.constructor.name + ':' + s.cssRules.length);
          done();
        </script>
      HTML
    end

    it 'is JavaScript where no `type` names one, a JSON response then no module' do
      expect(log_of(<<~HTML, files.merge('/imp.js' => "import d from '/d.json'; L.push('ran2');"))).to eq('error1 error2')
        <script type="module" onerror="L.push('error1')">import d from '/d.json'; L.push('ran');</script>
        <script type="module" src="/imp.js" onload="L.push('load2')" onerror="L.push('error2')"></script>
        <script>setTimeout(done, 200)</script>
      HTML
    end

    it "fails its module script's graph with a TypeError where its `type` names none" do
      expect(log_of(<<~HTML, files)).to eq('error:TypeError error:TypeError')
        <script type="module">import x from '/x.js' with { type: 'bogus' }; L.push('ran');</script>
        <script type="module">import x from '/x.js' with { type: 'javascript-or-wasm' }; L.push('ran');</script>
        <script>setTimeout(done, 200)</script>
      HTML
    end

    it "makes a JSON module's value as JSON.parse makes it, and a parse error of JSON that is none" do
      expect(log_of(<<~HTML, files)).to eq('true true true true true error:SyntaxError')
        <script type="module">
          import p from '/p.json' with { type: 'json' };
          L.push(Object.getPrototypeOf(p) === Object.prototype, Object.hasOwn(p, '__proto__'), Object.is(p.a[0], -0),
                 Object.getPrototypeOf(p.a[1]) === Object.prototype, Object.hasOwn(p.a[1], '__proto__'));
        </script>
        <script type="module">import b from '/bad.json' with { type: 'json' }; L.push('ran');</script>
        <script>setTimeout(done, 200)</script>
      HTML
    end

    it 'keys the map by URL and module type: one URL fetched for each type it is imported as' do
      expect(log_of(<<~HTML, files)).to eq('json:2 js-failed n=2')
        <script type="module">
          import d from '/d.txt?ct=application/json&k' with { type: 'json' };
          L.push('json:' + d.x);
          import('/d.txt?ct=application/json&k').then(() => L.push('js-ran'), () => L.push('js-failed'))
            .then(() => fetch('/counts')).then((r) => r.json()).then((c) => { L.push('n=' + c['/d.txt?ct=application/json&k']); done(); });
        </script>
      HTML
    end
  end

  describe "a module script's graph" do
    let(:files) {
      {
        '/x.js'    => "L.push('x-ran'); export const x = 1;",
        '/y.js'    => "L.push('y-ran'); export const y = 2;",
        '/m.js'    => "import '/slow/300/x.js'; L.push('m-ran');",
        '/par.js'  => "import '/slow/200/x.js'; import '/slow/200/y.js'; L.push('par-ran');",
        '/sub/meta.js' => "export const u = import.meta.url; export { v } from './rel.js';",
        '/sub/rel.js'  => "export const v = 'sub';",
        '/rel.js'      => "export const v = 'top';"
      }
    }

    it 'is fetched before it runs, the event loop running on as its imports come in' do
      expect(log_of(<<~HTML, files)).to eq('t100 x-ran m-ran')
        <script>setTimeout(() => L.push('t100'), 100); setTimeout(done, 1000);</script>
        <script type="module" src="/m.js"></script>
      HTML
    end

    it "fetches a module's imports in parallel" do
      expect(log_of(<<~HTML, files)).to eq('t100 x-ran y-ran par-ran t300')
        <script>setTimeout(() => L.push('t300'), 300); setTimeout(() => L.push('t100'), 100); setTimeout(done, 1000);</script>
        <script type="module" src="/par.js"></script>
      HTML
    end

    it "lands an `async` inline module's graph as its imports come in, after a deferred one's" do
      expect(log_of(<<~HTML, files)).to eq('y-ran dcl x-ran async-ran load')
        <script>setTimeout(done, 1000); addEventListener('DOMContentLoaded', () => L.push('dcl')); addEventListener('load', () => L.push('load'));</script>
        <script type="module" async>import '/slow/300/x.js'; L.push('async-ran');</script>
        <script type="module" src="/slow/100/y.js"></script>
      HTML
    end

    it "fetches a module once however many graphs import it" do
      expect(log_of(<<~HTML, files)).to eq('x-ran a b n=1')
        <script type="module">import '/x.js?once'; L.push('a');</script>
        <script type="module">import '/x.js?once'; L.push('b');</script>
        <script type="module">import('/x.js?once').then(() => fetch('/counts')).then((r) => r.json()).then((c) => { L.push('n=' + c['/x.js?once']); done(); });</script>
      HTML
    end

    # HTML "fetch the descendants of and link": the first failure its loading meets decides — a fetch that failed while no
    # error to rethrow was set nulls the graph (`error` at the element), a parse error met first is rethrown at the window
    # (Firefox both; Chrome nulls a graph with any failed fetch).
    it 'fails as the first failure its loading meets' do
      graphs = files.merge('/a.js' => 'export const a = ;', '/e.js' => "import '/slow/300/a.js'; import '/missing.js';",
                           '/f.js' => "import '/a.js'; import '/slow/300/missing.js';")
      expect(log_of(<<~HTML, graphs)).to eq('e:error error:SyntaxError f:load')
        <script>setTimeout(done, 1000);</script>
        <script type="module" src="/e.js" onload="L.push('e:load')" onerror="L.push('e:error')"></script>
        <script type="module" src="/f.js" onload="L.push('f:load')" onerror="L.push('f:error')"></script>
      HTML
    end

    # …and is over as soon as it fails: no waiting for its other imports (Firefox; Chrome waits out a parse error's).
    it 'is over as soon as it fails' do
      graphs = files.merge('/g.js' => "import '/missing.js'; import '/slow/400/x.js';")
      expect(log_of(<<~HTML, graphs)).to eq('g:error t200')
        <script>setTimeout(() => L.push('t200'), 200); setTimeout(done, 900);</script>
        <script type="module" src="/g.js" onload="L.push('g:load')" onerror="L.push('g:error')"></script>
      HTML
    end

    # A JSON module nested past what a literal compiles to is JSON.parse's value all the same (Chrome).
    it 'imports a JSON module however deeply it nests' do
      deep = files.merge('/deep.json' => ('[' * 20_000) + (']' * 20_000))
      expect(log_of(<<~HTML, deep)).to eq('deep:true')
        <script type="module">import d from '/deep.json' with { type: 'json' }; L.push('deep:' + Array.isArray(d[0][0])); done();</script>
      HTML
    end

    # …and a module a cache answers files its Resource Timing entry as one fetched does.
    it "files a Resource Timing entry for a module the cache answers" do
      session = session_of(<<~HTML, files)
        <script type="module" src="/x.js?fresh" onload="L.push(performance.getEntriesByType('resource').some((e) => e.name.endsWith('/x.js?fresh'))); done()"></script>
      HTML
      2.times do
        session.visit '/'
        expect(session).to have_title('done', wait: 10)
        expect(session.find('#out', visible: :all).text(:all)).to eq('x-ran true')
      end
    end

    # …filed as the module lands, whatever its graph still waits for.
    it 'files the Resource Timing entry of a module whose import is still coming' do
      expect(log_of(<<~HTML, files.merge('/w.js' => "import '/slow/400/x.js';"))).to eq('/w.js t200 x-ran /slow/400/x.js')
        <script>
          new PerformanceObserver((list) => {
            for (const { name } of list.getEntries()) if (name.endsWith('.js')) L.push(new URL(name).pathname);
          }).observe({ type: 'resource' });
          setTimeout(() => L.push('t200'), 200);
          setTimeout(done, 900);
        </script>
        <script type="module" src="/w.js"></script>
      HTML
    end

    # HostLoadImportedModule: an `import()` is fetched with its referencing script's fetch options — a classic script's
    # and an inline module script's their element's (`referrerpolicy` here), an event handler's the defaults.
    it "fetches an import() with its referring script's fetch options" do
      log_of(<<~HTML, files)
        <script referrerpolicy="no-referrer">import('/x.js?classic');</script>
        <script type="module" referrerpolicy="no-referrer">import('/x.js?module');</script>
        <script>import('/x.js?plain'); setTimeout(done, 300);</script>
      HTML
      expect(referers.slice('/x.js?classic', '/x.js?module', '/x.js?plain')).to eq('/x.js?classic' => nil, '/x.js?module' => nil, '/x.js?plain' => 'http://www.example.com/')
    end

    # …two inline scripts of one text, or two inline module scripts of one base URL, each its own: the referring script is
    # what its record carries, not its name (Chrome and Firefox `c1=none c2=url m3=none m4=url`, rr029p `ref_opts`).
    it "tells apart the referring scripts of one name" do
      log_of(<<~HTML, files)
        <script>window.N = 0;</script>
        <script referrerpolicy="no-referrer">import('/x.js?c' + (++N));</script>
        <script referrerpolicy="unsafe-url">import('/x.js?c' + (++N));</script>
        <script type="module" referrerpolicy="no-referrer">import('/x.js?m' + (++N));</script>
        <script type="module" referrerpolicy="unsafe-url">import('/x.js?m' + (++N));</script>
        <script>setTimeout(done, 300);</script>
      HTML
      expect(referers.slice('/x.js?c1', '/x.js?c2', '/x.js?m3', '/x.js?m4').transform_values {|r| r && 'url' }).to eq('/x.js?c1' => nil, '/x.js?c2' => 'url', '/x.js?m3' => nil, '/x.js?m4' => 'url')
    end

    # HTML "fetch a modulepreload module script graph": the preload's module script is its document's module map's entry —
    # a module script that imports it takes it, however uncacheable its response; a JSON one's by the type its `as` names.
    it "takes the module a modulepreload put in the map" do
      preloads = files.merge('/d.json' => '{"x": 1}')
      expect(log_of(<<~HTML, preloads)).to eq('x-ran 1 n=1 n=1')
        <link rel="modulepreload" href="/x.js?nostore">
        <link rel="modulepreload" as="json" href="/d.json?nostore">
        <script type="module">
          import '/x.js?nostore';
          import d from '/d.json?nostore' with { type: 'json' };
          L.push(d.x);
          fetch('/counts').then((r) => r.json()).then((c) => { L.push('n=' + c['/x.js?nostore'], 'n=' + c['/d.json?nostore']); done(); });
        </script>
      HTML
    end

    # …fetched in parallel as its link is processed, blocking nothing; its `load` as its module lands — one a graph is
    # fetching already the same fetch, its `load` as that lands — and an `as` naming a destination no module is its
    # `error` (Chrome; WPT preload/modulepreload-as.html).
    it 'fetches a modulepreload as a slot of its own, its event as its module lands' do
      preloads = files.merge('/w.js' => "L.push('w-ran');")
      expect(log_of(<<~HTML, preloads)).to eq('blocked:false t100 a-load b-load mp-w-load w-ran audio-error')
        <script type="module">import '/slow/300/w.js';</script>
        <script>
          setTimeout(() => L.push('t100'), 100);
          const link = (href, name, as) => {
            const l = Object.assign(document.createElement('link'), { rel: 'modulepreload', href });
            if (as) l.as = as;
            l.onload = () => L.push(name + '-load'); l.onerror = () => L.push(name + '-error');
            return l;
          };
          const t0 = performance.now();
          document.head.append(link('/slow/200/x.js?a', 'a'), link('/slow/200/x.js?b', 'b'));
          L.push('blocked:' + (performance.now() - t0 > 50));
          setTimeout(() => document.head.append(link('/slow/300/w.js', 'mp-w')), 50);
          setTimeout(() => document.head.append(link('/x.js?audio', 'audio', 'audio')), 600);
          setTimeout(done, 800);
        </script>
      HTML
    end

    # A graph a failure ended leaves the fetches it still waited on to land in the map: a later import of one of them
    # takes it (Chrome, Firefox: fetched once).
    it 'leaves the fetches a failed graph waited on in the map' do
      graphs = files.merge('/g.js' => "import '/missing.js'; import '/slow/200/x.js?inflight';")
      expect(log_of(<<~HTML, graphs)).to eq('g:error x-ran n=1')
        <script type="module" src="/g.js" onerror="L.push('g:error'); import('/slow/200/x.js?inflight').then(() => fetch('/counts')).then((r) => r.json()).then((c) => { L.push('n=' + c['/slow/200/x.js?inflight']); done(); })"></script>
      HTML
    end

    # …and a module that could not be fetched files its Resource Timing entry all the same (Chrome and Firefox).
    it 'files a Resource Timing entry for a module that is not found' do
      expect(log_of(<<~HTML, files)).to eq('script')
        <script type="module" src="/nf.js" onerror="setTimeout(() => { L.push(performance.getEntriesByType('resource').filter((e) => e.name.endsWith('/nf.js')).map((e) => e.initiatorType).join()); done(); })"></script>
      HTML
    end

    it "takes a redirected module's base URL from its response, keying it by its request's" do
      expect(log_of(<<~HTML, files)).to eq('http://www.example.com/sub/meta.js sub n=2')
        <script type="module">
          import { u, v } from '/redir?to=/sub/meta.js';
          import '/sub/meta.js';
          L.push(u, v);
          setTimeout(() => fetch('/counts').then((r) => r.json()).then((c) => { L.push('n=' + c['/sub/meta.js']); done(); }), 100);
        </script>
      HTML
    end
  end

  # A controlling service worker that lets a module's request through: the network's response, landing as far after its
  # fetch as its server took — the event loop running on meanwhile — and one module however many ask for it.
  # Update's "fetch a module worker script graph" waits for the whole graph before the job goes on: register() settles as
  # late as a slow import's server took (Chrome and Firefox `t100 registered sw:2`, csim-bench mod8 `sw_mod`).
  describe "a module service worker's graph" do
    it "settles its registration as late as its imports' servers took" do
      files = {'/z.js' => '', '/swm.js' => "import '/slow/200/z.js'; self.addEventListener('message', (e) => e.source.postMessage('sw:' + Math.round(performance.now() / 100)));"}
      expect(log_of(<<~HTML, files)).to eq('t100 registered sw:2')
        <script>
          setTimeout(() => L.push('t100'), 100);
          navigator.serviceWorker.register('/swm.js', { type: 'module' }).then((reg) => {
            L.push('registered');
            const w = reg.installing || reg.waiting || reg.active;
            navigator.serviceWorker.onmessage = (e) => { L.push(e.data); done(); };
            w.postMessage('hi');
          }, (e) => { L.push('fail:' + e.name); done(); });
        </script>
      HTML
    end
  end

  describe 'under a service worker that lets its requests through' do
    it "lands a module's imports as late as their servers take" do
      files = {'/x.js' => "L.push('x-ran'); export const x = 1;", '/m.js' => "import '/slow/300/x.js'; L.push('m-ran', 'm-on-time:' + (performance.now() < 450));",
               '/sw.js' => "addEventListener('install', () => skipWaiting()); addEventListener('activate', (e) => e.waitUntil(clients.claim())); addEventListener('fetch', () => {});"}
      session = session_of(<<~HTML, files)
        <script>
          if (!navigator.serviceWorker.controller) {
            navigator.serviceWorker.register('/sw.js').then(() => navigator.serviceWorker.ready).then(() => { L.push('registered'); done(); });
          } else {
            setTimeout(() => { L.push('t100'); import('/slow/300/x.js').then(() => L.push('dyn-ok'), () => L.push('dyn-fail')); }, 100);
            setTimeout(() => L.push('t400'), 400);
            setTimeout(done, 1000);
          }
        </script>
        <script type="module" src="/m.js"></script>
      HTML
      session.visit '/'
      expect(session).to have_title('done', wait: 10)
      session.visit '/'
      expect(session).to have_title('done', wait: 10)
      # (…its server's time on the clock once: a timer due after it runs after it, as the uncontrolled page's does)
      expect(session.find('#out', visible: :all).text(:all).split).to start_with('t100', 'x-ran').and include('m-ran', 'm-on-time:true', 'dyn-ok').and end_with('t400')
    end

    # …and one whose worker talks to the page as it answers a module's request — the page's script, which the message
    # runs, never inside the module map's landing (module_map.rs `advance`): the message waits for the window's next
    # step, an import it makes waits on the entry being fetched.
    it "runs none of the page's script inside a module's landing" do
      files = {'/x.js' => "L.push('x-ran'); export const x = 1;", '/m.js' => "import '/slow/200/x.js'; L.push('m-ran');",
               '/sw.js' => <<~JS}
                 addEventListener('install', () => skipWaiting());
                 addEventListener('activate', (e) => e.waitUntil(clients.claim()));
                 addEventListener('fetch', (e) => {
                   if (!e.request.url.includes('/slow/')) return;
                   e.respondWith(clients.matchAll().then((all) => { all.forEach((c) => c.postMessage('told')); return fetch(e.request); }));
                 });
               JS
      session = session_of(<<~HTML, files)
        <script>
          if (!navigator.serviceWorker.controller) {
            navigator.serviceWorker.register('/sw.js').then(() => navigator.serviceWorker.ready).then(() => { L.push('registered'); done(); });
          } else {
            navigator.serviceWorker.onmessage = (e) => {
              L.push(e.data);
              import('/slow/200/x.js').then(() => L.push('dyn-ok'), () => L.push('dyn-fail'));
            };
            setTimeout(done, 1000);
          }
        </script>
        <script type="module" src="/m.js"></script>
      HTML
      session.visit '/'
      expect(session).to have_title('done', wait: 10)
      session.visit '/'
      expect(session).to have_title('done', wait: 10)
      expect(session.find('#out', visible: :all).text(:all).split).to include('told', 'x-ran', 'm-ran', 'dyn-ok').and(satisfy {|log| !log.include?('dyn-fail') })
    end
  end

  # A module worker's graph is the worker's module map's: its imports' module types their `type` attributes' (CSS none — a
  # worker has no CSSStyleSheet: the graph fails, the Worker's `error`), its `import()`s through the same map (Chrome and
  # Firefox `json:1 error dyn:1`, csim-bench mod8 `w_mod`).
  describe "a module worker's graph" do
    it 'takes the module types its imports name' do
      files = {'/d.json' => '{"x": 1}', '/s.css' => 'p { color: red }', '/z.js' => 'export const z = 1;',
               '/wjson.js' => "import d from '/d.json' with { type: 'json' }; import '/slow/100/z.js'; postMessage('json:' + d.x);",
               '/wcss.js' => "import s from '/s.css' with { type: 'css' }; postMessage('css-ran');",
               '/wdyn.js' => "import('/d.json', { with: { type: 'json' } }).then((m) => postMessage('dyn:' + m.default.x), (e) => postMessage('dynfail:' + e.name));"}
      expect(log_of(<<~HTML, files)).to eq('json:1 error dyn:1')
        <script>
          const run = (u) => new Promise((r) => { const w = new Worker(u, { type: 'module' }); w.onmessage = (e) => r(e.data); w.onerror = (e) => { e.preventDefault(); r('error'); }; });
          Promise.all(['/wjson.js', '/wcss.js', '/wdyn.js'].map(run)).then((xs) => { L.push(...xs); done(); });
        </script>
      HTML
    end
  end

  # …and lands as late as its servers took: the page's timer due meanwhile runs first, the messages posted to the worker
  # before its script ran delivered after it, in order (Chrome and Firefox `t100 m:ran m:got:a,b t300`, csim-bench mod8
  # `w_time2`).
  describe "a module worker's graph under a slow server" do
    it 'runs its script once its last module is in, the messages posted meanwhile after it' do
      files = {'/z.js' => 'export const z = 1;',
               '/wmd.js' => "import '/slow/200/z.js'; const got = []; onmessage = (e) => { got.push(e.data); if (got.length === 2) postMessage('got:' + got.join(',')); }; postMessage('ran');"}
      expect(log_of(<<~HTML, files)).to eq('t100 m:ran m:got:a,b t300')
        <script>
          const w = new Worker('/wmd.js', { type: 'module' }); let n = 0;
          w.onmessage = (e) => { L.push('m:' + e.data); if (++n === 2) setTimeout(done, 200); };
          w.onerror = (e) => { e.preventDefault(); L.push('m:error'); done(); };
          w.postMessage('a'); setTimeout(() => w.postMessage('b'), 50);
          setTimeout(() => L.push('t100'), 100);
          setTimeout(() => L.push('t300'), 300);
        </script>
      HTML
    end
  end

  # HTML "merge existing and new import maps": a map registered after a specifier resolved keeps that resolution, its
  # other rules merged (Chrome `a1 a1 b b`; Firefox registers no map once a module has loaded: `b!TypeError c!TypeError`
  # — the spec's merge is explicit, csim-bench mod8 `im_late`).
  # HTML HostLoadImportedModule for an `import()`: its graph fetched in parallel, the event loop running on, the import
  # settled as a networking task's turn comes once its last module is in — or, one every module of which the map has
  # already, in a microtask — rejected with an error of the realm's own kind. Chrome's and Firefox's (rr029p probes) but
  # the map's: those two wait for a task even then, where HTML completes "fetch a single module script" at once (WPT
  # dynamic-import/microtasks/basic.any.js).
  describe 'an import()' do
    let(:files) do
      {'/x.js' => "L.push('x-ran'); export const x = 1;", '/y.js' => "L.push('y-ran'); export const y = 2;",
       '/bad.js' => 'syntax error here(', '/linkerr.js' => "import { nope } from './x.js';", '/throws.js' => "throw new RangeError('boom');",
       '/deep.js' => "import '/missing.js';", '/d.json' => '{"x": 1}', '/s.css' => 'p { color: rgb(1, 2, 3) }', '/t.txt' => 'hello'}
    end

    it 'lands as late as its servers took, a timer due meanwhile first' do
      expect(log_of(<<~HTML, files)).to eq('t100 y-ran imp')
        <script>setTimeout(() => L.push('t100'), 100); setTimeout(done, 1000); import('/slow/300/y.js').then(() => L.push('imp'));</script>
      HTML
    end

    it 'runs a module the map has already in a microtask, as HTML has it' do
      expect(log_of(<<~HTML, files)).to eq('x-ran after micro y-ran imp-pre imp-ran t0')
        <link rel="modulepreload" href="/y.js"><script type="module" src="/x.js"></script>
        <script>
          setTimeout(() => {
            Promise.resolve().then(() => L.push('micro'));
            setTimeout(() => L.push('t0'), 0);
            import('/y.js').then(() => L.push('imp-pre'));
            import('/x.js').then(() => L.push('imp-ran'));
            L.push('after');
          }, 300);
          setTimeout(done, 600);
        </script>
      HTML
    end

    it "rejects with an error of the realm's own kind, a parse error the same one every time" do
      expect(log_of(<<~HTML, files)).to eq('bare:TypeError 404:TypeError parse:SyntaxError deep:TypeError link:SyntaxError eval:RangeError mime:TypeError json:TypeError bogus:TypeError foo:TypeError own:true same:true')
        <script>
          const RealTypeError = TypeError;
          const k = (p, tag) => p.then(() => L.push(tag + ':ok'), (e) => L.push(tag + ':' + e.constructor.name));
          (async () => {
            await k(import('nope'), 'bare');
            await k(import('/missing.js'), '404');
            await k(import('/bad.js'), 'parse');
            await k(import('/deep.js'), 'deep');
            await k(import('/linkerr.js'), 'link');
            await k(import('/throws.js'), 'eval');
            await k(import('/x.js?ct=text/plain'), 'mime');
            await k(import('/d.json'), 'json');
            await k(import('/x.js', { with: { type: 'bogus' } }), 'bogus');
            await k(import('/x.js', { with: { foo: 'bar' } }), 'foo');
            window.TypeError = function Fake() {};
            await import('nope').catch((e) => L.push('own:' + (e instanceof RealTypeError)));
            await import('/bad.js').catch((a) => import('/bad.js').catch((b) => L.push('same:' + (a === b))));
            done();
          })();
        </script>
      HTML
    end

    # HostLoadImportedModule's FinishLoadingImportedModule inside import() for one that fails as it begins (Chrome and
    # Firefox, rvp `p_sync`).
    it 'rejects one that fails as it begins at once' do
      expect(log_of(<<~HTML, files)).to eq('bare:TypeError bogus:TypeError foo:TypeError badurl:TypeError micro t0')
        <script>
          setTimeout(() => L.push('t0'), 0);
          import('nobare').catch((e) => L.push('bare:' + e.name));
          import('/x.js', { with: { type: 'bogus' } }).catch((e) => L.push('bogus:' + e.name));
          import('/x.js', { with: { foo: 'x' } }).catch((e) => L.push('foo:' + e.name));
          import('http://[bad').catch((e) => L.push('badurl:' + e.name));
          Promise.resolve().then(() => L.push('micro'));
          setTimeout(done, 300);
        </script>
      HTML
    end

    # HostGetSupportedImportAttributes has `type` alone: another is an early error of the module, before its specifiers are
    # resolved or its types looked at (Chrome, whose words these are, and Firefox; 2027-01-01).
    it 'takes a static import with an attribute but type for a syntax error' do
      expect(log_of(<<~HTML, files.merge('/attr.js' => "import '/x.js' with { foo: 'x' }; L.push('ran');"))).to eq((['error:SyntaxError Invalid attribute key "foo".'] * 3).join(' '))
        <script>addEventListener('error', (e) => L.push(e.error.message))</script>
        <script type="module">import 'nobare' with { foo: 'x' };</script>
        <script type="module">import '/x.js' with { type: 'bogus', foo: 'x' };</script>
        <script type="module" src="/attr.js" onerror="L.push('onerror')"></script>
        <script>addEventListener('load', () => setTimeout(done, 100))</script>
      HTML
    end

    # HTML timer initialization steps: a string a timer compiles takes the initiating script's base URL — the inline
    # script's, as it was made, not the document's after a <base> came (Firefox and HTML; Chrome the document's: rvp
    # `sub/p_eh`).
    it "resolves a string timer's import against the script that set it" do
      log_of(<<~HTML, files.merge('/sub/x.js' => "export default 1;"))
        <script>
          window.go = () => setTimeout("import('./x.js?st').catch(() => {})", 0);
        </script>
        <script>
          document.head.append(Object.assign(document.createElement('base'), { href: '/sub/' }));
          go();
          setTimeout(done, 300);
        </script>
      HTML
      expect(counts.keys.grep(/x\.js\?st/)).to eq(['/x.js?st'])
    end

    # A server of the HTML `pages` and the `scripts` by path, every other request answered with an empty module and kept in
    # `requests`.
    def pages_session(pages, requests, scripts = {})
      simulated_session(lambda {|env|
        path = env['PATH_INFO']
        next [200, {'content-type' => 'text/html'}, [pages.fetch(path)]] if pages.key?(path)
        next [200, {'content-type' => 'text/javascript'}, [scripts.fetch(path)]] if scripts.key?(path)

        requests << path
        [200, {'content-type' => 'text/javascript'}, ['export default 1;']]
      })
    end

    # …the script that MADE it, not the one that calls it (ECMA-262: a Function's ScriptOrModule is the active one as it
    # was created; Chrome and Firefox, rvp `fx` probes).
    it 'resolves an import() of a Function against the script that made it, not one that calls it' do
      requests = []
      session = pages_session({
        '/b/page' => <<~HTML
          <!DOCTYPE html><meta charset="utf-8"><script src="/b/x/mk.js"></script><base href="/b/s/">
          <script type="module">mk('./t.js'); setTimeout(() => { document.title = 'done'; }, 300);</script>
        HTML
      }, requests, {'/b/x/mk.js' => 'window.mk = new Function("u", "return import(u)");'})
      session.visit '/b/page'
      expect(session).to have_title('done', wait: 10)
      expect(requests).to eq(['/b/x/t.js'])
    end

    # …each script's own, where two make code of the same text: V8 caches a `Function`'s and an indirect `eval`'s code by
    # its source alone, and handed the second script the first one's, its referring script with it (WPT
    # dynamic-import/code-cache-base-url; Chrome and Firefox resolve each against its maker). The source is keyed by its
    # maker (v8_shim.cc `csim_key_generated_code`) — which `toString` shows nothing of.
    it 'resolves the import() of code two scripts made of the same text against each one' do
      requests = []
      maker = <<~JS
        window.made = (window.made || []).concat(String(new Function("return import('./fn.js')")));
        new Function("return import('./fn.js')")();
        (0, eval)("import('./ev.js')");
      JS
      session = pages_session({
        '/page' => <<~HTML
          <!DOCTYPE html><meta charset="utf-8"><script src="/a/mk.js"></script><script src="/b/mk.js"></script>
          <script>setTimeout(() => { document.title = 'done'; }, 300);</script>
        HTML
      }, requests, {'/a/mk.js' => maker, '/b/mk.js' => maker})
      session.visit '/page'
      expect(session).to have_title('done', wait: 10)
      expect(requests.sort).to eq(['/a/ev.js', '/a/fn.js', '/b/ev.js', '/b/fn.js'])
      expect(session.evaluate_script('window.made')).to eq(["function anonymous(\n) {\nreturn import('./fn.js')\n}"] * 2)
    end

    # ECMA-262: code an indirect `eval` or a `Function` makes has the script that made it as its ScriptOrModule — not the
    # record V8's eval cache hands one source's code compiled again, whose host-defined options are those of the first
    # document that compiled it.
    it 'resolves an import() of code an eval or a Function made against the script that made it, in a later document too' do
      script = <<~HTML
        <script>
          (0, eval)("import('./ev.js')");
          new Function("return import('./fn.js')")();
          setTimeout(() => { document.title = 'done'; }, 300);
        </script>
      HTML
      requests = []
      session = pages_session({
        '/one/page' => %(<!DOCTYPE html><meta charset="utf-8">#{script}),
        # (…a script of its own first, so that the second one's record is not the one the first page's had)
        '/two/page' => %(<!DOCTYPE html><meta charset="utf-8"><script>/* import */</script><base href="/else/">#{script})
      }, requests)
      session.visit '/one/page'
      expect(session).to have_title('done', wait: 10)
      session.visit '/two/page'
      expect(session).to have_title('done', wait: 10)
      expect(requests.sort).to eq(['/else/ev.js', '/else/fn.js', '/one/ev.js', '/one/fn.js'])
    end

    # HTML timer initialization steps: the initiating script is the active script — the caller's, a script of the parent
    # calling a frame's setTimeout or an eval of the frame's (HTML and Firefox; Chrome the frame's base URL: csim-bench
    # `xrealm` probe, 2026-11-27).
    it "resolves a frame's string timer's import against the parent's script that set it" do
      requests = []
      session = pages_session({
        '/par/page' => <<~HTML,
          <!DOCTYPE html><meta charset="utf-8"><iframe src="/fr/frame"></iframe>
          <script>
            onload = () => {
              const w = frames[0];
              w.setTimeout("import('./st.js')", 0);
              w.eval(`setTimeout("import('./ev.js')", 0)`);
              setTimeout(() => { document.title = 'done'; }, 300);
            };
          </script>
        HTML
        '/fr/frame' => '<!DOCTYPE html><meta charset="utf-8"><p>frame</p>'
      }, requests)
      session.visit '/par/page'
      expect(session).to have_title('done', wait: 10)
      expect(requests.sort).to eq(['/par/ev.js', '/par/st.js'])
    end

    # …and a CSS module's sheet resolves its url()s against the module's URL (Chrome and Firefox, rvp `p_cssurl`; WPT
    # css-module/relative-urls).
    it "resolves a CSS module's url()s against the module" do
      css = {'/sub/u.css' => '.u { background-image: url(img.png) }'}
      expect(log_of(<<~HTML, files.merge(css))).to eq('bg:url("/sub/img.png")')
        <script type="module">
          const sheet = (await import('/sub/u.css', { with: { type: 'css' } })).default;
          document.adoptedStyleSheets = [sheet];
          const d = document.createElement('div'); d.className = 'u'; document.body.append(d);
          L.push('bg:' + getComputedStyle(d).backgroundImage.replace(location.origin, ''));
          done();
        </script>
      HTML
    end

    it 'makes JSON, CSS and text modules of their own values, whatever a page made of JSON.parse or CSSStyleSheet' do
      expect(log_of(<<~HTML, files)).to eq('json:{"x":1} css:CSSStyleSheet:1 text:hello')
        <script>
          JSON.parse = () => 'evil';
          window.CSSStyleSheet = function Fake() {};
          Promise.all([import('/d.json', { with: { type: 'json' } }), import('/s.css', { with: { type: 'css' } }), import('/t.txt', { with: { type: 'text' } })])
            .then(([j, c, t]) => {
              L.push('json:' + JSON.stringify(j.default), 'css:' + c.default.constructor.name + ':' + c.default.cssRules.length, 'text:' + t.default);
              done();
            });
        </script>
      HTML
    end
  end

  # HTML HostGetImportMetaProperties: `import.meta.resolve`, the module script's own, resolving by its base URL and its
  # realm's import map — a TypeError for a specifier that resolves to none (Chrome and Firefox, rr029p `m_meta`).
  describe 'import.meta' do
    it 'has a resolve of its module script' do
      files = {'/sub/m.js' => "L.push('ext:' + import.meta.resolve('./a.js').replace(location.origin, ''));"}
      expect(log_of(<<~HTML, files)).to eq('url,resolve /a1.js /x.js throw:TypeError true/true/true 1:resolve detached:/q.js same:true ext:/sub/a.js')
        <script type="importmap">{"imports": {"lib": "/x.js"}}</script>
        <script type="module">
          const o = location.origin;
          L.push(Object.keys(import.meta).join(','), import.meta.resolve('./a1.js').replace(o, ''), import.meta.resolve('lib').replace(o, ''));
          try { import.meta.resolve('nope'); L.push('none'); } catch (e) { L.push('throw:' + e.constructor.name); }
          const d = Object.getOwnPropertyDescriptor(import.meta, 'resolve');
          L.push([d.writable, d.enumerable, d.configurable].join('/'), import.meta.resolve.length + ':' + import.meta.resolve.name);
          const r = import.meta.resolve;
          L.push('detached:' + r('./q.js').replace(o, ''), 'same:' + (import.meta.resolve === import.meta.resolve));
          await import('/sub/m.js');
          done();
        </script>
      HTML
    end
  end

  # HTML "fetch a single module script": a fetch that failed leaves nothing in the module map (whatwg/html#10327).
  it 'asks again for a module whose fetch failed' do
    session = session_of(<<~HTML, '/t.txt' => 'export {};')
      <script>
        (async () => {
          for (const url of ['/t.txt', '/t.txt', '/none.js', '/none.js']) await import(url).catch((e) => L.push(e.name));
          L.push(JSON.stringify(await (await fetch('/counts')).json()));
          done();
        })();
      </script>
    HTML
    session.visit '/'
    expect(session).to have_title('done', wait: 10)
    expect(session.evaluate_script('L.slice(0, 4)')).to eq(['TypeError'] * 4)
    expect(counts.values_at('/t.txt', '/none.js')).to eq([2, 2])
  end

  describe 'an import map' do
    it 'changes no specifier already resolved' do
      files = {'/a1.js' => "export default 'a1';", '/a2.js' => "export default 'a2';", '/b.js' => "export default 'b';"}
      expect(log_of(<<~HTML, files)).to eq('a1 a1 b b')
        <script type="importmap">{"imports": {"a": "/a1.js"}}</script>
        <script type="module">
          import a from 'a';
          L.push(a);
          const map = document.createElement('script');
          map.type = 'importmap';
          map.textContent = JSON.stringify({ imports: { a: '/a2.js', b: '/b.js' }, scopes: { '/': { a: '/a2.js', c: '/b.js' } } });
          document.head.append(map);
          Promise.all(['a', 'b', 'c'].map((s) => import(s).catch((e) => ({ default: s + '!' + e.name }))))
            .then((ms) => { L.push(...ms.map((m) => m.default)); done(); });
        </script>
      HTML
    end
  end
end
