# frozen_string_literal: true

require 'capybara/simulated'
require 'timeout'
require 'zlib'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'

# Resource Timing Level 2: every resource a document fetches is a `PerformanceResourceTiming`
# entry — scripts, stylesheets, `@import`s, images, frames, fetch / XHR / beacon — that the page
# reads back through `performance.getEntriesByType('resource')` or a `PerformanceObserver`. The
# driver recorded none, so a page's `<link>` load handler that asserted an entry threw and never
# removed its link (`CSSStyleSheet-constructable.html`), and every perf-monitoring library saw
# an empty timeline.
#
# The model: the driver's fetches are synchronous in-process calls, so the network milestones
# are the fetch's start and end (a reused connection: DNS and connect take no time), the sizes
# are the body on the wire and decoded, `transferSize` the spec's body-plus-300 estimate, 0 for
# a cache hit. A cross-origin response exposes its timings only through `Timing-Allow-Origin`,
# and an opaque (no-cors) one neither its status nor its type. The entry is named by the
# REQUEST URL (Fetch's "mark resource timing"), a redirect keeps that name and sets
# `redirectStart`; a network error is an entry with nothing but its times.
RSpec.describe 'resource timing', :app_answers_every_host do
  GZIPPED = Zlib.gzip('var gz = 1;')

  def app
    flips = 0
    ->(env) {
      host = env['HTTP_HOST'].to_s
      case env['PATH_INFO']
      when '/a.js'     then [200, {'content-type' => 'application/x-javascript'}, ['window.__a = 1;']]
      when '/b.js'     then [200, {'content-type' => 'text/javascript'}, ['window.__b = 1;']]
      when '/a.css'    then [200, {'content-type' => 'text/css', 'server-timing' => 'db;dur=12.5;desc="query", cache'}, ['@import url("/i.css"); p { color: red }']]
      when '/i.css'    then [200, {'content-type' => 'text/css'}, ['b { color: blue }']]
      when '/d.json'   then [200, {'content-type' => 'application/json; charset=utf-8'}, ['{"a":1}']]
      when '/gz.js'    then [200, {'content-type' => 'text/javascript', 'content-encoding' => 'gzip'}, [GZIPPED]]
      when '/gz-cached.js' then [200, {'content-type' => 'text/javascript', 'content-encoding' => 'gzip', 'cache-control' => 'max-age=600'}, [GZIPPED]]
      when '/cached'   then [200, {'content-type' => 'text/plain', 'cache-control' => 'max-age=600'}, ['cached body']]
      when '/redir'    then [302, {'location' => '/d.json'}, ['']]
      when '/i.png'    then [200, {'content-type' => 'image/png'}, [File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)]]
      when '/f.html'   then [200, {'content-type' => 'text/html'}, ['<p>frame</p>']]
      when '/f2.html'  then [200, {'content-type' => 'text/html'}, ['<link rel="stylesheet" href="/a.css"><img src="/i.png">']]
      when '/both.html' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><link rel="stylesheet" href="/a.css"><img src="/i.png"><iframe id="fr" src="/f2.html"></iframe>']]
      when '/frame-first.html'
        page = <<~HTML
          <!DOCTYPE html><iframe src="/f2.html"></iframe>
          <script>
            setTimeout(() => {
              document.head.insertAdjacentHTML('beforeend', '<link rel="stylesheet" href="/a.css">');
              document.body.append(Object.assign(new Image(), {src: '/i.png'}));
            }, 300);
          </script>
        HTML
        [200, {'content-type' => 'text/html'}, [page]]
      when '/hash.html' then [200, {'content-type' => 'text/html'}, ['<script>parent.__hashes = (parent.__hashes || []).concat([location.hash]); if (parent.__hashes.length < 2) setTimeout(function () { location.hash = "check"; location.reload(); }, 0);</script>']]
      when '/missing', '/missing.js', '/missing.css' then [404, {'content-type' => 'text/plain'}, ['no']]
      when '/xo'       then [200, {'content-type' => 'text/plain', 'access-control-allow-origin' => '*'}, ['cross origin']]
      when '/xo-tao'   then [200, {'content-type' => 'text/plain', 'access-control-allow-origin' => '*', 'timing-allow-origin' => '*'}, ['cross origin with tao']]
      when '/beacon'   then [204, {}, ['']]
      when '/xo.js'    then [200, {'content-type' => 'text/javascript', 'access-control-allow-origin' => '*'}, ['']]
      when '/w.js'     then [200, {'content-type' => 'text/javascript'}, ['postMessage(1)']]
      when '/cors.css' then [200, {'content-type' => 'text/css', 'access-control-allow-origin' => '*'}, ['p {}']]
      when '/flip.js'  then (flips += 1) == 1 ? [404, {'content-type' => 'text/plain'}, ['no']] : [200, {'content-type' => 'text/javascript'}, ['']]
      when '/m.js'     then [200, {'content-type' => 'text/javascript'}, ['import "/m2.js";']]
      when '/m2.js'    then [200, {'content-type' => 'text/javascript'}, ['window.__m2 = 1;']]
      else
        body = host.start_with?('other.') ? '<p>other</p>' : <<~HTML
          <!DOCTYPE html><html><head><link rel="stylesheet" href="/a.css"><script src="/a.js"></script></head>
          <body><img id="img" src="/i.png"><iframe id="fr" src="/f.html"></iframe></body></html>
        HTML
        [200, {'content-type' => 'text/html'}, [body]]
      end
    }
  end

  def session
    s = simulated_session(app)
    s.visit 'http://www.example.com/'
    s
  end

  # The entries whose name ENDS with `filter` (a path, or a host and path).
  def entries(s, filter = nil)
    s.evaluate_script(<<~JS)
      performance.getEntriesByType('resource').filter(function (e) { return #{filter ? "e.name.slice(-#{filter.length}) === #{filter.to_json}" : 'true'}; }).map(function (e) { return e.toJSON(); })
    JS
  end

  # Wait for an image the page just added: its response lands as a task.
  def await_images(s)
    Timeout.timeout(5) { sleep 0.05 until s.evaluate_script('Array.from(document.images).every(function (i) { return i.complete; })') }
  end

  # …the initiator types and statuses of the entries named so, once `count` are filed — those filed in 5 s where fewer.
  def filed(s, filter, count)
    list = []
    Timeout.timeout(5) { sleep 0.05 until (list = entries(s, filter)).length >= count }
  rescue Timeout::Error
    list
  ensure
    return list.map {|e| "#{e['initiatorType']}:#{e['responseStatus']}" }
  end

  def entry(s, filter)
    list = entries(s, filter)
    expect(list.length).to eq(1), "expected one entry for #{filter}, got #{list.map {|e| e['name'] }}"
    list.first
  end

  it 'records one entry per resource the document loaded, by initiator' do
    s = session
    by_name = entries(s).to_h {|e| [e['name'].sub('http://www.example.com', ''), e['initiatorType']] }
    expect(by_name).to include('/a.css' => 'link', '/i.css' => 'css', '/a.js' => 'script', '/i.png' => 'img')
    expect(by_name).to include('/f.html' => 'iframe')                         # a frame document is a fetch of its own realm
    imported = entry(s, '/i.css')                                             # an @import is a real fetch, recorded once
    expect(imported['responseStatus']).to eq(200)
    expect(imported['contentType']).to eq('text/css')
    s.execute_script("document.head.appendChild(document.createElement('style')).textContent = 'i { color: red }'")
    expect(entries(s, '/i.css').length).to eq(1)
    expect(entries(s).map {|e| e['entryType'] }.uniq).to eq(['resource'])
  end

  # …once for the PAGE: a new one — a reload, its Document reused in place — fetches its image and its imports anew, and
  # records them again (the memory cache is the page's: subresources.rs `timedOnce`)
  it 'records a reloaded page\'s image and import again' do
    s = session
    await_images(s)
    s.execute_script('window.__old = true; location.reload()')
    expect(poll_until { s.evaluate_script('window.__old') != true }).to be(true)
    await_images(s)
    expect([entries(s, '/i.png').length, entries(s, '/i.css').length]).to eq([1, 1])
  end

  # …each page its own: a frame whose parse loads the image and the import its parent's did records them for itself, and
  # so does a parent loading them after its frame (the page's memory cache is its own, whichever realm the engine ran
  # last as an image arrived). The two in either order: an import's entry is filed with its sheet, an image's as its
  # response comes in.
  it 'records a frame\'s and its parent\'s image and import each' do
    paths = ->(s, win) { s.evaluate_script("#{win}.performance.getEntriesByType('resource').map((e) => new URL(e.name).pathname).sort()") }
    await = ->(s, win) {
      poll_until { (%w[/i.css /i.png] - paths.(s, win)).empty? }
      paths.(s, win)
    }
    s = simulated_session(app)
    s.visit 'http://www.example.com/both.html'
    await_images(s)
    expect(await.(s, 'frames[0]')).to include('/i.css', '/i.png')
    t = simulated_session(app)
    t.visit 'http://www.example.com/frame-first.html'
    expect(await.(t, 'window')).to include('/i.css', '/i.png')
  end

  # A worker's script and a module graph's modules are fetched as the worker spawns and as the graph loads, their entries
  # filed after: each spans its fetch, not the instant it was filed at.
  it "times a worker's script and a module's imports over their fetches" do
    s = session
    s.execute_script(<<~JS)
      new Worker('/w.js');
      var m = document.createElement('script');
      m.type = 'module';
      m.src = '/m.js';
      document.head.appendChild(m);
    JS
    spans = %w[/w.js /m.js /m2.js].to_h {|name|
      e = Timeout.timeout(5) { sleep 0.05 until (list = entries(s, name)).any?; list.first }
      [name, e['duration'].positive? && e['startTime'] <= e['responseEnd']]
    }
    expect(spans).to eq('/w.js' => true, '/m.js' => true, '/m2.js' => true)
  end

  it 'records fetch, XMLHttpRequest and sendBeacon entries' do
    s = session
    s.execute_script("fetch('/d.json'); var x = new XMLHttpRequest(); x.open('GET', '/b.js', false); x.send(); navigator.sendBeacon('/beacon', 'x');")
    expect(entry(s, '/d.json')['initiatorType']).to eq('fetch')
    expect(entry(s, '/b.js')['initiatorType']).to eq('xmlhttprequest')
    expect(entry(s, '/beacon')['initiatorType']).to eq('beacon')
  end

  it 'reports the milestones of a synchronous in-process fetch as one instant' do
    s = session
    s.execute_script("fetch('/d.json')")
    e = entry(s, '/d.json')
    expect(e['fetchStart']).to eq(e['startTime'])
    expect(e['startTime']).to be > 0
    %w[domainLookupStart domainLookupEnd connectStart connectEnd requestStart responseStart].each do |k|
      expect(e[k]).to eq(e['fetchStart']), k
    end
    expect(e['responseEnd']).to be >= e['responseStart']
    expect(e['duration']).to eq(e['responseEnd'] - e['startTime'])
    expect(e['nextHopProtocol']).to eq('http/1.1')
    expect(e['secureConnectionStart']).to eq(0)
    expect(e['workerStart']).to eq(0)
  end

  it 'sizes the entry from the body and the spec\'s header estimate' do
    s = session
    s.execute_script("fetch('/d.json')")
    e = entry(s, '/d.json')
    expect(e['encodedBodySize']).to eq(7)
    expect(e['decodedBodySize']).to eq(7)
    expect(e['transferSize']).to eq(307)
    expect(e['responseStatus']).to eq(200)
  end

  it 'reports the decoded and wire sizes of a content-encoded body' do
    s = session
    s.execute_script("fetch('/gz.js')")
    e = entry(s, '/gz.js')
    expect(e['contentEncoding']).to eq('gzip')
    expect(e['encodedBodySize']).to eq(GZIPPED.bytesize)
    expect(e['decodedBodySize']).to eq('var gz = 1;'.bytesize)
  end

  it 'minimizes the content type and parses Server-Timing' do
    s = session
    expect(entry(s, '/a.js')['contentType']).to eq('text/javascript')      # application/x-javascript, minimized
    css = entry(s, '/a.css')
    expect(css['contentType']).to eq('text/css')
    expect(css['serverTiming'].map {|metric| metric.slice('name', 'duration', 'description') }).to eq([{'name' => 'db', 'duration' => 12.5, 'description' => 'query'}, {'name' => 'cache', 'duration' => 0, 'description' => ''}])
    s.execute_script("fetch('/d.json')")
    expect(entry(s, '/d.json')['contentType']).to eq('application/json')
  end

  it 'names a redirected fetch by its request URL and marks the redirect' do
    s = session
    s.execute_script("fetch('/redir')")
    e = entry(s, '/redir')
    expect(e['redirectStart']).to eq(e['startTime'])
    expect(e['redirectEnd']).to be >= e['redirectStart']
    expect(e['responseStatus']).to eq(200)
    expect(entries(s, '/d.json')).to be_empty
  end

  it 'records a network error as an entry with nothing but its times' do
    s = session
    s.execute_script("fetch('http://unreachable.invalid/x').catch(function () {}); var x = new XMLHttpRequest(); x.open('GET', '/missing', false); x.send();")
    e = entry(s, 'unreachable.invalid/x')
    expect(e['responseStatus']).to eq(0)
    expect(e['transferSize']).to eq(0)
    expect(e['domainLookupStart']).to eq(0)
    expect(e['fetchStart']).to eq(e['startTime'])
    expect(entry(s, '/missing')['responseStatus']).to eq(404)          # a 404 is a response, not a network error
    s.execute_script("var sc = document.createElement('script'); sc.src = '/missing.js'; document.head.appendChild(sc);")
    expect(entry(s, '/missing.js')['responseStatus']).to eq(404)
  end

  it 'records nothing for a navigation the document submits into a frame' do
    s = session
    s.execute_script("var f = document.createElement('form'); f.target = 'fr'; f.action = '/f.html?posted'; document.body.appendChild(f); f.submit();")
    expect(entries(s).map {|e| e['initiatorType'] }).not_to include('fetch')
  end

  it 'hides a cross-origin response\'s timings without Timing-Allow-Origin and exposes them with it' do
    s = session
    s.execute_script("fetch('http://other.example.com/xo'); fetch('http://other.example.com/xo-tao');")
    plain = entry(s, '/xo')
    expect(plain['responseStatus']).to eq(200)                           # a CORS response shows its status…
    expect(plain['contentType']).to eq('text/plain')
    expect(plain['domainLookupStart']).to eq(0)                          # …but not its timings or sizes
    expect(plain['transferSize']).to eq(0)
    expect(plain['nextHopProtocol']).to eq('')
    tao = entry(s, '/xo-tao')
    expect(tao['domainLookupStart']).to eq(tao['fetchStart'])
    expect(tao['encodedBodySize']).to eq('cross origin with tao'.bytesize)
    expect(tao['nextHopProtocol']).to eq('http/1.1')
  end

  it 'exposes neither status nor type of an opaque cross-origin image' do
    s = session
    s.execute_script("var i = new Image(); i.src = 'http://other.example.com/i.png'; document.body.appendChild(i);")
    await_images(s)
    e = entry(s, 'other.example.com/i.png')
    expect(e['responseStatus']).to eq(0)
    expect(e['contentType']).to eq('')
    expect(e['encodedBodySize']).to eq(0)
  end

  # …an image input's too, whatever `crossorigin` it carries: it has no CORS settings attribute, its request a no-cors
  # one (HTML: an image button's image is fetched as `<img>` with no `crossorigin` is).
  it 'exposes neither status nor type of a cross-origin image input, a crossorigin attribute and all' do
    s = session
    s.execute_script(<<~JS)
      var i = document.createElement('input');
      i.type = 'image';
      i.setAttribute('crossorigin', '');
      i.src = 'http://other.example.com/i.png?input';
      document.body.appendChild(i);
    JS
    # (…waited for by its entry: an input is none of `document.images`)
    Timeout.timeout(5) { sleep 0.05 until s.evaluate_script("performance.getEntriesByType('resource').some(function (e) { return e.name.endsWith('?input'); })") }
    e = entry(s, 'other.example.com/i.png?input')
    expect([e['initiatorType'], e['responseStatus'], e['contentType']]).to eq(['input', 0, ''])
  end

  # Whether a cross-origin response's status and type show is the request's mode's: an `@import`'s is a no-cors one
  # (CSS "fetch an @import"), a module preload's a CORS one whatever its `crossorigin`, an `<object>`'s and an
  # `<embed>`'s a navigation, whose cross-origin response's are hidden as a frame's are (Chrome: 0 / '', 200 /
  # text/javascript, 0 / '').
  it "shows a cross-origin response's status and type by its request's mode" do
    s = session
    s.execute_script(<<~JS)
      var style = document.createElement('style');
      style.textContent = '@import url("http://other.example.com/i.css");';
      document.head.appendChild(style);
      document.head.insertAdjacentHTML('beforeend', '<link rel="modulepreload" href="http://other.example.com/xo.js">');
      document.body.insertAdjacentHTML('beforeend', '<object data="http://other.example.com/i.png?object"></object>' +
                                                    '<embed src="http://other.example.com/i.png?embed">');
    JS
    shown = lambda {|name|
      e = Timeout.timeout(5) { sleep 0.05 until (list = entries(s, name)).any?; list.first }
      [e['responseStatus'], e['contentType']]
    }
    expect(shown.call('other.example.com/i.css')).to eq([0, ''])
    expect(shown.call('other.example.com/xo.js')).to eq([200, 'text/javascript'])
    expect(shown.call('i.png?object')).to eq([0, ''])
    expect(shown.call('i.png?embed')).to eq([0, ''])
  end

  # A fetch a `<link>` made serves an `@import` or a module graph of its URL only where it is one the memory cache keeps
  # for it: of the same mode, and loaded — a CORS sheet, a missing one and a failed module preload are fetched again,
  # each fetch an entry (Chrome).
  it "files the entry of a fetch a link's could not serve" do
    s = session
    s.execute_script(<<~JS)
      document.head.insertAdjacentHTML('beforeend', '<link rel=stylesheet crossorigin href=/cors.css><link rel=stylesheet href=/missing.css>' +
                                                    '<link rel=modulepreload href=/flip.js>');
      setTimeout(function () {
        document.head.insertAdjacentHTML('beforeend', '<style>@import "/cors.css"; @import "/missing.css";</style>');
        var m = document.createElement('script');
        m.type = 'module';
        m.src = '/flip.js';
        document.head.appendChild(m);
      }, 200);
    JS
    expect(filed(s, '/cors.css', 2)).to eq(%w[link:200 css:200])
    expect(filed(s, '/missing.css', 2)).to eq(%w[link:404 css:404])
    expect(filed(s, '/flip.js', 2)).to eq(%w[other:404 script:200])
  end

  it 'serves a repeated fetch from the HTTP cache with no transfer' do
    s = session
    s.execute_script("fetch('/cached').then(function () { return fetch('/cached'); })")
    first, second = entries(s, '/cached')
    expect(first['deliveryType']).to eq('')
    expect(first['transferSize']).to eq('cached body'.bytesize + 300)
    expect(second['deliveryType']).to eq('cache')
    expect(second['transferSize']).to eq(0)
    expect(second['encodedBodySize']).to eq('cached body'.bytesize)
  end

  it 'keeps the wire size of a content-encoded body across a cache hit' do
    s = session
    s.execute_script("fetch('/gz-cached.js').then(function () { return fetch('/gz-cached.js'); })")
    _, second = entries(s, '/gz-cached.js')
    expect(second['deliveryType']).to eq('cache')
    expect(second['encodedBodySize']).to eq(GZIPPED.bytesize)
    expect(second['decodedBodySize']).to eq('var gz = 1;'.bytesize)
  end

  # An image's entry reads its response's facts as every other kind's does: its Server-Timing among them.
  it "reports an image response's Server-Timing" do
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    a = lambda {|env|
      next [200, {'content-type' => 'image/png', 'server-timing' => 'decode;dur=3'}, [png]] if env['PATH_INFO'] == '/st.png'

      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><img src="/st.png">']]
    }
    s = simulated_session(a).tap {|session| session.visit '/' }
    timing = poll_until do
      e = s.evaluate_script("performance.getEntriesByType('resource').filter((e) => e.name.endsWith('/st.png')).map((e) => e.serverTiming.map((t) => [t.name, t.duration]))")
      e.empty? ? nil : e
    end
    expect(timing).to eq([[['decode', 3]]])
  end

  # A `fetch()` and an XHR a controlling service worker answers file its answer as their entry, as every
  # worker-answered request does: its body's size.
  it "sizes a worker-answered fetch() and XHR by the answer" do
    worker = <<~JS
      self.addEventListener('install', () => self.skipWaiting());
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      self.addEventListener('fetch', (e) => { if (e.request.url.includes('/answered')) e.respondWith(new Response('abcdef')); });
    JS
    page = '<!DOCTYPE html><meta charset=utf-8><body><script>navigator.serviceWorker.register("/sw.js"); setInterval(() => {}, 50);</script>'
    s = simulated_session(lambda {|env|
      env['PATH_INFO'] == '/sw.js' ? [200, {'content-type' => 'text/javascript'}, [worker]] : [200, {'content-type' => 'text/html'}, [page]]
    }).tap {|session| session.visit '/' }
    expect(poll_until { s.evaluate_script("navigator.serviceWorker.controller?.state === 'activated'") }).to be true
    s.evaluate_async_script(<<~'JS')
      const done = arguments[0];
      const xhr = new Promise((resolve) => { const x = new XMLHttpRequest(); x.open('GET', '/answered?xhr'); x.onload = resolve; x.send(); });
      Promise.all([fetch('/answered?fetch').then((r) => r.text()), xhr]).then(() => done());
    JS
    expect(s.evaluate_script("performance.getEntriesByType('resource').filter((e) => e.name.includes('answered')).map((e) => [e.initiatorType, e.encodedBodySize, e.responseStatus]).sort()")).to eq([
      ['fetch', 6, 200], ['xmlhttprequest', 6, 200]
    ])
  end

  # …and where the client followed redirects the worker answered with (its own chain of hops), the entry is
  # redirected, of the URL it ended at: a same-origin chain's timings shown, one through another origin answering no
  # Timing-Allow-Origin hidden — but its body's size, which its CORS lets the page read. (A redirect the worker followed
  # inside its answer is none of the entry's.)
  it "reports the redirects a client followed through its worker's answers" do
    worker = <<~JS
      self.addEventListener('install', () => self.skipWaiting());
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      self.addEventListener('fetch', (e) => {
        const path = new URL(e.request.url).pathname;
        if (path === '/hop') e.respondWith(Response.redirect('/final'));
        if (path === '/final') e.respondWith(new Response('final'));
        if (path === '/xhop') e.respondWith(Response.redirect('http://other.test/xfinal'));
      });
    JS
    page = '<!DOCTYPE html><meta charset=utf-8><body><script>navigator.serviceWorker.register("/sw.js"); setInterval(() => {}, 50);</script>'
    s = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/plain', 'access-control-allow-origin' => '*'}, ['xfinal']] if env['PATH_INFO'] == '/xfinal'
      next [200, {'content-type' => 'text/javascript'}, [worker]] if env['PATH_INFO'] == '/sw.js'

      [200, {'content-type' => 'text/html'}, [page]]
    }).tap {|session| session.visit '/' }
    expect(poll_until { s.evaluate_script("navigator.serviceWorker.controller?.state === 'activated'") }).to be true
    s.evaluate_async_script("const d = arguments[0]; Promise.all([fetch('/hop').then((r) => r.text()), fetch('/xhop').then((r) => r.text())]).then(() => d())")
    entries = s.evaluate_script("performance.getEntriesByType('resource').filter((e) => /hop$/.test(e.name)).map((e) => [e.name.split('/').pop(), e.redirectStart > 0, e.encodedBodySize])")
    expect(entries.sort).to eq([['hop', true, 5], ['xhop', false, 6]])
  end

  it 'gives an image the document already holds no second entry' do
    s = session
    s.execute_script("var i = new Image(); i.src = '/i.png'; document.body.appendChild(i);")
    await_images(s)
    expect(entries(s, '/i.png').length).to eq(1)
  end

  it 'records no entry for a data: URL' do
    s = session
    s.execute_script("fetch('data:text/plain,hi'); var i = new Image(); i.src = 'data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7'; document.body.appendChild(i);")
    expect(entries(s).select {|e| e['name'].start_with?('data:') }).to be_empty
  end

  # ── the buffer ──
  it 'holds 250 entries by default and drops the overflow after resourcetimingbufferfull' do
    s = session
    s.execute_script(<<~JS)
      window.__full = 0;
      performance.addEventListener('resourcetimingbufferfull', function () { __full++; });
      performance.clearResourceTimings();
      performance.setResourceTimingBufferSize(2);
      for (var i = 0; i < 4; i++) { var x = new XMLHttpRequest(); x.open('GET', '/b.js?' + i, false); x.send(); }
    JS
    expect(s.evaluate_script('__full')).to eq(1)
    expect(s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return e.name.slice(-1); })")).to eq(%w[0 1])
  end

  it 'lets the handler make room by clearing or growing the buffer' do
    s = session
    s.execute_script(<<~JS)
      performance.clearResourceTimings();
      performance.setResourceTimingBufferSize(1);
      performance.onresourcetimingbufferfull = function () { performance.setResourceTimingBufferSize(3); };
      for (var i = 0; i < 3; i++) { var x = new XMLHttpRequest(); x.open('GET', '/b.js?' + i, false); x.send(); }
    JS
    expect(s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return e.name.slice(-1); })")).to eq(%w[0 1 2])
  end

  it 'fires no event when the buffer is grown before the overflow task runs' do
    s = session
    s.execute_script(<<~JS)
      window.__full = 0;
      performance.addEventListener('resourcetimingbufferfull', function () { __full++; });
      performance.clearResourceTimings();
      performance.setResourceTimingBufferSize(1);
      for (var i = 0; i < 3; i++) { var x = new XMLHttpRequest(); x.open('GET', '/b.js?' + i, false); x.send(); }
      performance.setResourceTimingBufferSize(3);
    JS
    expect(s.evaluate_script('__full')).to eq(0)
    expect(s.evaluate_script("performance.getEntriesByType('resource').length")).to eq(3)
  end

  # ── observers ──
  it 'delivers entries to a PerformanceObserver, buffered ones on request' do
    s = session
    s.execute_script(<<~JS)
      window.__seen = []; window.__buffered = [];
      new PerformanceObserver(function (list) { __seen.push.apply(__seen, list.getEntriesByType('resource').map(function (e) { return e.name.slice(-5); })); }).observe({ entryTypes: ['resource', 'mark'] });
      new PerformanceObserver(function (list) { __buffered.push(list.getEntries().length); }).observe({ type: 'resource', buffered: true });
      performance.mark('early');
      fetch('/d.json');
    JS
    expect(s.evaluate_script('__seen')).to eq(['.json'])
    expect(s.evaluate_script('__buffered[0]')).to be >= 4                # everything the page loaded, replayed
    # `buffered` beside entryTypes replays nothing, as in Chrome and Firefox, where Performance Timeline's observe() step 3
    # is a TypeError
    s.execute_script(<<~JS)
      window.__late = [];
      new PerformanceObserver((list) => __late.push(...list.getEntries().map((e) => e.name))).observe({entryTypes: ['mark'], buffered: true});
      performance.mark('late');
    JS
    expect(s.evaluate_async_script('setTimeout(arguments[0], 50, 0)')).to eq(0)
    expect(s.evaluate_script('__late')).to eq(['late'])
    expect(s.evaluate_script('PerformanceObserver.supportedEntryTypes')).to include('resource')
  end

  # ── the interfaces ──
  it 'exposes the entry classes and a Performance interface with its methods on the prototype' do
    s = session
    expect(s.evaluate_script(<<~JS)).to eq([true, true, true, true, true, true])
      (function () {
        var e = performance.getEntriesByType('resource')[0], m = performance.mark('m');
        return [e instanceof PerformanceResourceTiming, e instanceof PerformanceEntry, m instanceof PerformanceMark,
                Object.getPrototypeOf(performance) === Performance.prototype, Performance.prototype.hasOwnProperty('getEntriesByName'),
                typeof e.toJSON().serverTiming === 'object'];
      })()
    JS
  end

  it 'gives an image a decode() that follows its load' do
    s = session
    s.execute_script("window.__d = []; document.getElementById('img').decode().then(function () { __d.push('ok'); }); var i = new Image(); i.src = '/missing'; document.body.appendChild(i); i.decode().then(function () { __d.push('ok2'); }, function (e) { __d.push(e.name); });")
    await_images(s)
    expect(s.evaluate_script('__d')).to eq(%w[ok EncodingError])
  end

  # ── frames (per-frame realms) ──
  it 'navigates an iframe again when its src is set to the same URL, with a second entry' do
    s = session
    s.execute_script("window.__loads = 0; var f = document.getElementById('fr'); f.addEventListener('load', function () { __loads++; }); f.src = f.src;")
    expect(s.evaluate_script('__loads')).to eq(1)
    expect(entries(s, '/f.html').length).to eq(2)
  end

  it 'keeps the document\'s current URL when a frame reloads itself' do
    s = session
    s.execute_script("var f = document.createElement('iframe'); f.src = '/hash.html'; document.body.appendChild(f);")
    expect(s.evaluate_script('window.__hashes')).to eq(['', '#check'])
  end

  it 'records css entries for background-image, cursor, and list-style-image' do
    # A browser fetches a CSS-embedded image when a rendered element uses it, at the rendering
    # update — even with no script — and files a `css` Resource Timing entry.
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = <<~HTML
      <!DOCTYPE html><html><head><style>
        #bg { background-image: url("/css.png?id=bg"); width: 10px; height: 10px }
        #cur { cursor: url("/css.png?id=cursor"), pointer }
        ul { list-style-image: url("/css.png?id=list") }
      </style></head><body>
        <div id="bg"></div>
        <div id="cur">hover</div>
        <ul><li>item</li></ul>
      </body></html>
    HTML
    a = ->(env) { env['PATH_INFO'].start_with?('/css.png') ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    names = poll_until do
      ns = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return e.initiatorType === 'css'; }).map(function (e) { return e.name.split('/').pop(); })")
      ns.length >= 3 ? ns : nil
    end
    expect(names).to include('css.png?id=bg', 'css.png?id=cursor', 'css.png?id=list')
  end

  it 'fetches the images the RENDERED tree uses: a shadow tree\'s, an image-set\'s chosen candidate, no hidden one' do
    # What a rendered element USES is fetched (rendered.rs `note_css_images`): an element in a shadow tree is rendered, a
    # `display: none` subtree is not, an `image-set()` fetches the candidate it selected (1x here) and nothing else,
    # and a `data:` image has nothing to fetch.
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = <<~HTML
      <!DOCTYPE html><html><head><style>
        #set { background-image: image-set(url("/css.png?id=set1") 1x, url("/css.png?id=set2") 2x); height: 5px }
        #gone { background-image: url("/css.png?id=gone") }
        #data { background-image: url("data:image/png;base64,iVBORw0KGgo="); height: 5px }
      </style></head><body>
        <div id="set"></div>
        <div style="display: none"><div id="gone"></div></div>
        <div id="data"></div>
        <div id="host"></div>
        <script>
          document.getElementById('host').attachShadow({mode: 'open'}).innerHTML =
            '<style>p { background-image: url("/css.png?id=shadow") }</style><p>in shadow</p>';
        </script>
      </body></html>
    HTML
    a = ->(env) { env['PATH_INFO'].start_with?('/css.png') ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    names = poll_until do
      ns = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return e.initiatorType === 'css'; }).map(function (e) { return e.name.split('/').pop(); })")
      ns.length >= 2 ? ns : nil
    end
    expect(names.sort).to eq(['css.png?id=set1', 'css.png?id=shadow'])
  end

  it 'fetches the image an element comes to use after the page settled, no rule set changing' do
    # The rendering update fetches what the restyles since the last one gave a rendered element — an inline style of an
    # element inserted later, a `style` attribute rewritten, a hidden element shown — not only what a new sheet declares.
    # (…on a page whose event loop turns, as an app's does: a settled one has no rendering update to run)
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = <<~HTML
      <!DOCTYPE html><html><head><meta charset="utf-8"><style>#late { background-image: url("/css.png?id=shown") }</style></head>
      <body><div id="rewritten" style="height: 5px"></div><div id="late" style="display: none"></div>
      <script>setInterval(() => {}, 50)</script></body></html>
    HTML
    a = ->(env) { env['PATH_INFO'].start_with?('/css.png') ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    css = "performance.getEntriesByType('resource').filter(function (e) { return e.initiatorType === 'css'; }).map(function (e) { return e.name.split('/').pop(); }).sort()"
    expect(s.evaluate_script(css)).to eq([])
    s.execute_script(<<~JS)
      const div = document.body.appendChild(document.createElement('div'));
      div.style.backgroundImage = 'url("/css.png?id=inserted")';
      document.getElementById('rewritten').setAttribute('style', 'height: 5px; cursor: url("/css.png?id=rewritten"), auto');
      document.getElementById('late').style.display = 'block';
    JS
    names = poll_until do
      ns = s.evaluate_script(css)
      ns.length >= 3 ? ns : nil
    end
    expect(names).to eq(['css.png?id=inserted', 'css.png?id=rewritten', 'css.png?id=shown'])
  end

  it 'fetches the images a ::before / ::after box and a content url() use' do
    # A generated box is rendered, so its images are fetched (Chrome: `::before` and `content` both, measured); a
    # pseudo-element with no `content` generates no box, and fetches none — nor does one of a `display: none` element
    # (Chrome).
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = <<~HTML
      <!DOCTYPE html><html><head><meta charset="utf-8"><style>
        #a::before { content: ''; background-image: url("/css.png?id=before") }
        #a::after { background-image: url("/css.png?id=nobox") }
        #b::after { content: url("/css.png?id=content") }
        #h { display: none }
        #h::before { content: 'x'; background-image: url("/css.png?id=hidden-host") }
      </style></head><body><div id="a">a</div><div id="b">b</div><div id="h">h</div></body></html>
    HTML
    a = ->(env) { env['PATH_INFO'].start_with?('/css.png') ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    names = poll_until do
      ns = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return e.initiatorType === 'css'; }).map(function (e) { return e.name.split('/').pop(); }).sort()")
      ns.length >= 2 ? ns : nil
    end
    expect(names).to eq(['css.png?id=before', 'css.png?id=content'])
  end

  it 'fetches an image an animation frame callback gave an element in that frame' do
    # The rendering update styles the page after its animation frame callbacks (HTML "update the rendering"), and the
    # images that styling uses are fetched there — on a page with nothing else to run, no later frame would.
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = <<~HTML
      <!DOCTYPE html><html><head><meta charset="utf-8"></head><body><div id="d">d</div>
      <script>requestAnimationFrame(() => { document.getElementById('d').style.backgroundImage = 'url("/css.png?id=raf")'; });</script>
      </body></html>
    HTML
    a = ->(env) { env['PATH_INFO'].start_with?('/css.png') ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    names = poll_until do
      ns = s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return e.name.split('/').pop(); })")
      ns.include?('css.png?id=raf') ? ns : nil
    end
    expect(names).to include('css.png?id=raf')
  end

  it 'fetches a CSS image through the controlling service worker, from the network where it does not answer' do
    # Handle Fetch: a `fetch` event no `respondWith` answered falls back to the network; either way the image has its
    # Resource Timing entry, an answered one with the answer's status and size.
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    worker = <<~JS
      self.addEventListener('install', () => self.skipWaiting());
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      const seen = [];
      self.addEventListener('fetch', (e) => {
        if (e.request.destination !== 'image') return;
        seen.push(new URL(e.request.url).search);
        if (e.request.url.endsWith('?answered')) e.respondWith(new Response('abcd', { headers: { 'content-type': 'image/png' } }));
      });
      self.onmessage = (e) => e.source.postMessage(seen.slice());
    JS
    doc = <<~HTML
      <!DOCTYPE html><html><head><meta charset="utf-8"></head><body>
      <script>
        navigator.serviceWorker.addEventListener('message', (e) => { window.seen = e.data; });
        navigator.serviceWorker.register('/sw.js');
        setInterval(() => {}, 50);
      </script></body></html>
    HTML
    served = []
    a = lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/css.png' then served << env['QUERY_STRING']; [200, {'content-type' => 'image/png'}, [png]]
      else [200, {'content-type' => 'text/html'}, [doc]]
      end
    }
    s = simulated_session(a)
    s.visit '/'
    expect(poll_until { s.evaluate_script("navigator.serviceWorker.controller?.state === 'activated'") }).to be true
    s.execute_script(<<~JS)
      document.head.appendChild(document.createElement('style')).textContent =
        '.t { background-image: url("/css.png?late") } .u { background-image: url("/css.png?answered") }';
      document.body.appendChild(document.createElement('div')).className = 't';
      document.body.appendChild(document.createElement('div')).className = 'u';
    JS
    entries = poll_until do
      ns = s.evaluate_script("performance.getEntriesByType('resource').filter((e) => e.initiatorType === 'css').map((e) => [e.name.split('/').pop(), e.responseStatus, e.encodedBodySize > 0])")
      ns.length >= 2 ? ns.sort : nil
    end
    s.execute_script("navigator.serviceWorker.controller.postMessage('seen')")
    expect([poll_until { s.evaluate_script('window.seen') }.sort, served, entries]).to eq([
      ['?answered', '?late'], ['late'], [['css.png?answered', 200, true], ['css.png?late', 200, true]]
    ])
  end

  it 'fetches an image an @import-ed sheet declares on every page that links it' do
    # The second page keeps the first one's parse of the linked sheet, @import included — the
    # imported sheet never arrives again, and its image is the page's all the same.
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    a = ->(env) {
      case env['PATH_INFO']
      when '/app.css'     then [200, {'content-type' => 'text/css'}, ['@import url("/bg.css");']]
      when '/bg.css'      then [200, {'content-type' => 'text/css'}, ['#bg { background-image: url("/bg.png"); width: 10px; height: 10px }']]
      when '/bg.png'      then [200, {'content-type' => 'image/png'}, [png]]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><html><head><link rel="stylesheet" href="/app.css"></head><body><div id="bg"></div></body></html>']]
      end
    }
    s = simulated_session(a)
    %w[/one /two].each do |path|
      s.visit "http://www.example.com#{path}"
      names = poll_until do
        ns = s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return e.name.split('/').pop(); })")
        ns.include?('bg.png') ? ns : nil
      end
      expect(names).to include('bg.png'), "on #{path}: #{names}"
    end
  end

  it 'records timing entries for media and plugin resources with the right initiator' do
    # The driver does not play media, but a browser fetches a media / plugin element's resource and
    # files its entry — 'video' / 'audio' for the media (poster, src or <source>), 'track' for a
    # showing <track>, 'embed' / 'object' for the plugin resource.
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = <<~HTML
      <!DOCTYPE html><html><body>
        <video poster="/m.png?id=poster"><source src="/m.mp4?id=vsrc" type="video/mp4"><track default src="/m.vtt?id=track"></video>
        <audio src="/m.aud?id=asrc"></audio>
        <embed src="/m.dat?id=embed">
        <object type="image/png" data="/m.png?id=object"></object>
      </body></html>
    HTML
    a = ->(env) { env['PATH_INFO'].start_with?('/m.') ? [200, {'content-type' => 'application/octet-stream'}, [env['PATH_INFO'].end_with?('.png') || env['PATH_INFO'].include?('.png') ? png : 'x']] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    got = poll_until do
      m = s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return [e.name.split('/').pop(), e.initiatorType]; })")
      m.length >= 6 ? m : nil
    end
    expect(got).to include(
      ['m.png?id=poster', 'video'], ['m.mp4?id=vsrc', 'video'], ['m.vtt?id=track', 'track'],
      ['m.aud?id=asrc', 'audio'], ['m.dat?id=embed', 'embed'], ['m.png?id=object', 'object']
    )
  end

  it 'fetches a media element\'s resource once, its entry its load\'s, through the controlling service worker' do
    # The load algorithm's fetch is the resource's one request, its entry that fetch's: the worker's answer's where it
    # answers — a video's and an audio's — and the network's where it lets the request through.
    video = File.binread(File.expand_path('wpt/media/movie_5.webm', __dir__))
    worker = <<~JS
      self.addEventListener('install', () => self.skipWaiting());
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      const seen = [];
      self.addEventListener('fetch', (e) => {
        if (!['video', 'audio'].includes(e.request.destination)) return;
        seen.push(e.request.destination + new URL(e.request.url).search);
        if (e.request.url.endsWith('?answered')) e.respondWith(new Response('abcdef', { headers: { 'content-type': 'audio/ogg' } }));
      });
      self.onmessage = (e) => e.source.postMessage(seen.slice());
    JS
    doc = <<~HTML
      <!DOCTYPE html><html><head><meta charset="utf-8"></head><body>
      <script>
        navigator.serviceWorker.addEventListener('message', (e) => { window.seen = e.data; });
        document.body.append(Object.assign(document.createElement('video'), { src: '/m.webm?before' }));
        navigator.serviceWorker.register('/sw.js');
        setInterval(() => {}, 50);
      </script></body></html>
    HTML
    served = []
    a = lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/m.webm' then served << env['QUERY_STRING']; [200, {'content-type' => 'video/webm'}, [video]]
      else [200, {'content-type' => 'text/html'}, [doc]]
      end
    }
    s = simulated_session(a)
    s.visit '/'
    expect(poll_until { s.evaluate_script("navigator.serviceWorker.controller?.state === 'activated'") }).to be true
    s.execute_script(<<~JS)
      document.body.append(Object.assign(document.createElement('video'), { src: '/m.webm?through' }));
      document.body.append(Object.assign(document.createElement('audio'), { src: '/m.webm?answered' }));
    JS
    entries = poll_until do
      ns = s.evaluate_script("performance.getEntriesByType('resource').filter((e) => e.name.includes('m.webm')).map((e) => [e.name.split('/').pop(), e.initiatorType, e.encodedBodySize])")
      ns.length >= 3 ? ns.sort : nil
    end
    s.execute_script("navigator.serviceWorker.controller.postMessage('seen')")
    expect([poll_until { s.evaluate_script('window.seen') }.sort, served, entries]).to eq([
      ['audio?answered', 'video?through'],
      ['before', 'through'],
      [['m.webm?answered', 'audio', 6], ['m.webm?before', 'video', video.bytesize], ['m.webm?through', 'video', video.bytesize]]
    ])
  end

  it 'fetches no media data a src attribute or preload rules out, nor anything in a document with no browsing context' do
    # Media resource selection: a `src` attribute, even an empty one (a failure, no fetch), wins over the `<source>`
    # children; `preload` is an enumerated attribute, `NONE` is `none`; a `createHTMLDocument` document loads nothing.
    doc = <<~HTML
      <!DOCTYPE html><html><head><meta charset="utf-8"></head><body>
        <video src=""><source src="/m.mp4?id=after-empty-src"></video>
        <video preload="NONE" src="/m.mp4?id=preload-none"></video>
        <audio src="/m.aud?id=shown"></audio>
        <script>
          const inert = document.implementation.createHTMLDocument('');
          const video = inert.createElement('video');
          video.src = '/m.mp4?id=inert';
          inert.body.appendChild(video);
        </script>
      </body></html>
    HTML
    a = ->(env) { env['PATH_INFO'].start_with?('/m.') ? [200, {'content-type' => 'application/octet-stream'}, ['x']] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    got = poll_until do
      m = s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return e.name.split('/').pop(); })")
      m.include?('m.aud?id=shown') ? m : nil
    end
    expect(got.grep(/^m\./)).to eq(['m.aud?id=shown'])
  end

  it 'records an <input type=image> as \'input\' and an EventSource as \'other\'' do
    # Both record on connection (the image-button load path and the EventSource constructor),
    # without waiting on the rendering update. `<body background>` ('body') records at the
    # rendering update — covered by the WPT `initiator-type/{misc,input}` gate.
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = <<~HTML
      <!DOCTYPE html><html><body>
        <input type="image" src="/x.png?id=input">
        <script>new EventSource('/x.sse?id=es');</script>
      </body></html>
    HTML
    a = ->(env) { env['PATH_INFO'].start_with?('/x.') ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    got = poll_until do
      m = s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return [e.name.split('/').pop(), e.initiatorType]; })")
      m.length >= 2 ? m : nil
    end
    expect(got).to include(['x.png?id=input', 'input'], ['x.sse?id=es', 'other'])
  end

  it 'selects the srcset candidate and labels an SVG image, per initiator' do
    # `<img src srcset=..w>` fetches the srcset candidate (not src); a `srcset=..99x` at DPR 1 falls
    # back to src; an SVG `<image>` is initiator 'image'.
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = <<~HTML
      <!DOCTYPE html><html><body>
        <img src="/i.png?id=src" srcset="/i.png?id=srcset 67w" sizes="67px">
        <img src="/i.png?id=highdpr-src" srcset="/i.png?id=highdpr 99x">
        <svg><image href="/i.png?id=svg"></image></svg>
      </body></html>
    HTML
    a = ->(env) { env['PATH_INFO'].start_with?('/i.png') ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    got = poll_until do
      m = s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return [e.name.split('/').pop(), e.initiatorType]; })")
      m.length >= 3 ? m : nil
    end
    expect(got).to include(['i.png?id=srcset', 'img'], ['i.png?id=highdpr-src', 'img'], ['i.png?id=svg', 'image'])
    expect(got.map(&:first)).not_to include('i.png?id=src', 'i.png?id=highdpr')   # the unselected candidates
  end

  it 'times <link> resources: a prefetch as \'link\', a modulepreload as \'other\'' do
    doc = <<~HTML
      <!DOCTYPE html><html><head>
        <link rel="prefetch" href="/p.css">
        <link rel="modulepreload" href="/mod.js">
      </head><body>hi</body></html>
    HTML
    a = ->(env) {
      case env['PATH_INFO']
      when '/p.css'  then [200, {'content-type' => 'text/css'}, ['p{}']]
      when '/mod.js' then [200, {'content-type' => 'text/javascript'}, ['export const x = 1;']]
      else [200, {'content-type' => 'text/html'}, [doc]]
      end
    }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    got = poll_until do
      m = s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return [e.name.split('/').pop(), e.initiatorType]; })")
      m.length >= 2 ? m : nil
    end
    expect(got).to include(['p.css', 'link'], ['mod.js', 'other'])
  end

  it 'times a module and the modules it imports as \'script\'' do
    doc = '<!DOCTYPE html><html><body><script type="module" src="/parent.mjs"></script></body></html>'
    a = ->(env) {
      case env['PATH_INFO']
      when '/parent.mjs' then [200, {'content-type' => 'text/javascript'}, ["import './child.mjs'; window.__p = 1;"]]
      when '/child.mjs'  then [200, {'content-type' => 'text/javascript'}, ['window.__c = 1;']]
      else [200, {'content-type' => 'text/html'}, [doc]]
      end
    }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    got = poll_until do
      m = s.evaluate_script("performance.getEntriesByType('resource').map(function (e) { return [e.name.split('/').pop(), e.initiatorType]; })")
      m.length >= 2 ? m : nil
    end
    expect(got).to include(['parent.mjs', 'script'], ['child.mjs', 'script'])
  end

  it 'times a dynamically imported module as \'script\'' do
    doc = '<!DOCTYPE html><html><body><script>import("/dyn.mjs")</script></body></html>'
    a = ->(env) {
      case env['PATH_INFO']
      when '/dyn.mjs' then [200, {'content-type' => 'text/javascript'}, ['window.__d = 1;']]
      else [200, {'content-type' => 'text/html'}, [doc]]
      end
    }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    got = poll_until do
      m = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return /dyn\\.mjs$/.test(e.name); }).map(function (e) { return e.initiatorType; })")
      m.any? ? m : nil
    end
    expect(got).to eq(['script'])   # filed once, at the rendering update after the import resolves
  end

  it 'times a module imported by two importers once (both engines)' do
    doc = '<!DOCTYPE html><html><body><script type="module" src="/root.mjs"></script></body></html>'
    a = ->(env) {
      case env['PATH_INFO']
      when '/root.mjs'   then [200, {'content-type' => 'text/javascript'}, ["import './a.mjs'; import './b.mjs';"]]
      when '/a.mjs'      then [200, {'content-type' => 'text/javascript'}, ["import './shared.mjs';"]]
      when '/b.mjs'      then [200, {'content-type' => 'text/javascript'}, ["import './shared.mjs';"]]
      when '/shared.mjs' then [200, {'content-type' => 'text/javascript'}, ['window.__s = 1;']]
      else [200, {'content-type' => 'text/html'}, [doc]]
      end
    }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    shared = poll_until do
      n = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return /shared\\.mjs$/.test(e.name); }).length")
      n.positive? ? n : nil
    end
    expect(shared).to eq(1)
  end

  it 'times a worker main script: classic as \'other\', module as \'script\'' do
    doc = <<~HTML
      <!DOCTYPE html><html><body><script>
        new Worker('/w.js?classic', {type: 'classic'});
        new Worker('/w.js?module', {type: 'module'});
      </script></body></html>
    HTML
    a = ->(env) {
      case env['PATH_INFO']
      when '/w.js' then [200, {'content-type' => 'text/javascript'}, ['self.onmessage = function () {};']]
      else [200, {'content-type' => 'text/html'}, [doc]]
      end
    }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    got = poll_until do
      m = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return /w\\.js/.test(e.name); }).map(function (e) { return [e.name.split('?').pop(), e.initiatorType]; })")
      m.length >= 2 ? m : nil
    end
    expect(got).to include(['classic', 'other'], ['module', 'script'])
  end

  # (…fetched on the worker's thread, its creator going on meanwhile: filed as the response comes — one a controlling
  # service worker lets through to the network too, and in the frame whose Worker it is)
  it "times a worker's script its service worker lets through, in the realm that made the worker" do
    worker = "addEventListener('install', () => skipWaiting()); addEventListener('activate', (e) => e.waitUntil(clients.claim())); addEventListener('fetch', () => {});"
    a = ->(env) {
      case env['PATH_INFO']
      when '/sw.js', '/scope/w.js' then [200, {'content-type' => 'text/javascript'}, [env['PATH_INFO'] == '/sw.js' ? worker : 'postMessage(1);']]
      else [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>']]
      end
    }
    s = simulated_session(a)
    s.visit 'http://www.example.com/scope/'
    s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      navigator.serviceWorker.register('/sw.js', {scope: '/scope/'}).then(async (reg) => {
        while (!navigator.serviceWorker.controller || reg.active.state !== 'activated') await new Promise((r) => setTimeout(r, 10));
        const f = document.createElement('iframe');
        f.src = '/scope/frame';
        f.onload = () => { f.contentWindow.eval("new Worker('/scope/w.js?framed').onmessage = () => parent.framed = true"); new Worker('/scope/w.js?top').onmessage = () => done(); };
        document.body.append(f);
      });
    JS
    names = ->(w) { s.evaluate_script("#{w}.performance.getEntriesByType('resource').filter((e) => /w\\.js/.test(e.name)).map((e) => [e.name.split('?').pop(), e.initiatorType])") }
    poll_until { s.evaluate_script('window.framed') }
    expect(names.('window')).to eq([%w[top other]])
    expect(names.('frames[0]')).to eq([%w[framed other]])
  end

  # A fetch takes time, however fast the host answers it: its response ends after its start on the clock the page reads,
  # which is there by then — the model's network took none, so most fetches ended as they began, to the clock's tick
  # (service-workers/service-worker/performance-timeline.https.html passed by chance). Chrome and Firefox: so each.
  it 'ends a fetch after its start, by the time the page reads' do
    s = session
    spans = <<~JS
      const spans = async (urls) => {
        for (const url of urls) await fetch(url).then((r) => r.text()).catch(() => {});
        const now = performance.now();
        return performance.getEntriesByType('resource').filter((e) => e.initiatorType === 'fetch')
          .map((e) => [e.responseEnd > e.startTime, e.duration > 0, e.responseEnd <= now]);
      };
    JS
    urls = (1..20).flat_map { ['/d.json', '/cached', 'http://other.example.com/refused'] }
    page = s.evaluate_async_script("const done = arguments[0]; #{spans} spans(#{urls.to_json}).then(done)")
    expect(page).to eq([[true] * 3] * 60)
    worker = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const source = #{"#{spans} spans(#{urls.map {|u| URI.join('http://www.example.com/', u).to_s }.to_json}).then(postMessage)".to_json};
      const worker = new Worker(URL.createObjectURL(new Blob([source])));
      worker.onmessage = (e) => done(e.data);
    JS
    expect(worker).to eq([[true] * 3] * 60)
  end

  it 'times a <picture> <source>-selected image as \'img\', and fetches only the source' do
    png = File.binread(Dir.glob('spec/wpt/resource-timing/resources/blue.png').first)
    doc = <<~HTML
      <!DOCTYPE html><html><body>
      <picture>
        <source srcset="/blue.png?source" type="image/png">
        <img src="/blue.png?imgfallback">
      </picture>
      </body></html>
    HTML
    a = ->(env) { env['PATH_INFO'] == '/blue.png' ? [200, {'content-type' => 'image/png'}, [png]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    got = poll_until do
      m = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return /blue\\.png/.test(e.name); }).map(function (e) { return [e.name.split('?').pop(), e.initiatorType]; })")
      m.any? ? m : nil
    end
    expect(got).to eq([['source', 'img']])   # the matching <source> wins; the img's own src is never fetched
  end

  it 'times an SVG external <use> reference as \'other\'; a same-document #ref makes no request' do
    doc = <<~HTML
      <!DOCTYPE html><html><body>
      <svg style="display:none"><use href="/sprite.svg?ext"></use></svg>
      <svg style="display:none"><use href="#local"></use></svg>
      </body></html>
    HTML
    a = ->(env) { env['PATH_INFO'] == '/sprite.svg' ? [200, {'content-type' => 'image/svg+xml'}, ['<svg xmlns="http://www.w3.org/2000/svg"/>']] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    got = poll_until do
      m = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return /svg/.test(e.name); }).map(function (e) { return [e.name.split('/').pop(), e.initiatorType]; })")
      m.any? ? m : nil
    end
    expect(got).to eq([['sprite.svg?ext', 'other']])   # the #local reference is same-document — no entry
  end

  # Fetch's "fetch response handover": a cancelled request's response is a network error, whose timing is reported as any
  # response's is (Chrome 159 and Firefox 162).
  it "files a network error's entry of a request aborted, timed out or opened anew as its server takes its time" do
    s = simulated_session(lambda {|env|
      sleep 0.2 if env['PATH_INFO'] == '/slow'
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html>']]
    })
    s.visit 'http://www.example.com/'
    {
      'x.send(); setTimeout(() => x.abort(), 50)'                                                                      => 'xmlhttprequest',
      'x.timeout = 50; x.send()'                                                                                       => 'xmlhttprequest',
      "x.send(); setTimeout(() => x.open('GET', '/other'), 50)"                                                        => 'xmlhttprequest',
      "const c = new AbortController(); fetch('/slow', {signal: c.signal}).catch(() => {}); setTimeout(() => c.abort(), 50)" => 'fetch'
    }.each do |run, initiator|
      got = s.evaluate_async_script(<<~JS)
        const done = arguments[0], x = new XMLHttpRequest();
        performance.clearResourceTimings();
        x.open('GET', '/slow');
        #{run};
        setTimeout(() => done(performance.getEntriesByType('resource').map((e) => [
          new URL(e.name).pathname, e.initiatorType, e.responseStatus, e.transferSize, e.duration >= 40 && e.duration < 150
        ])), 400);
      JS
      expect([run, got]).to eq([run, [['/slow', initiator, 0, 0, true]]])
    end
  end

  # …and so of what an element, or `window.stop()`, lets go of (Chrome 159, and Firefox 162, whose entry of an image has no
  # duration; 2026-12-28).
  it "files a network error's entry of a request an element or stop() lets go of" do
    s = simulated_session(lambda {|env|
      sleep 0.2 if env['PATH_INFO'] == '/slow'
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><body><img id=i>']]
    })
    s.visit 'http://www.example.com/'
    begun = {
      'img'            => "i.src = '/slow'",
      'script'         => "document.head.append(Object.assign(document.createElement('script'), {src: '/slow'}))",
      'link'           => "document.head.append(Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/slow'}))",
      'xmlhttprequest' => "const x = new XMLHttpRequest(); x.open('GET', '/slow'); x.send()",
      'fetch'          => "fetch('/slow').catch(() => {})",
      # (…a background's image, asked for as the page is next rendered: Firefox lets it go on, the text's way is Chrome's)
      'css'            => "i.style.background = 'url(/slow)'"
    }
    lets_go = begun.map {|initiator, run| [initiator, run, 'stop()'] } + [
      ['img', begun['img'], "i.src = 'data:,'"],
      ['img', begun['img'], "i.removeAttribute('src')"],
      ['css', "document.head.append(Object.assign(document.createElement('style'), {textContent: '@import \"/slow\";'}))", 'stop()']
    ]
    lets_go.each do |initiator, run, let_go|
      got = s.evaluate_async_script(<<~JS)
        const done = arguments[0];
        performance.clearResourceTimings();
        #{run};
        setTimeout(() => { #{let_go}; }, 50);
        setTimeout(() => done(performance.getEntriesByType('resource').map((e) => [
          new URL(e.name).pathname, e.initiatorType, e.responseStatus, e.transferSize, e.duration >= 20 && e.duration < 150
        ])), 400);
      JS
      expect([run, let_go, got]).to eq([run, let_go, [['/slow', initiator, 0, 0, true]]])
    end
  end
end
