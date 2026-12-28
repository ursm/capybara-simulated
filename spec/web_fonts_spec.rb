# frozen_string_literal: true

require 'capybara/simulated'
require 'zlib'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/engine_global'

# Web fonts: a family the document declares an `@font-face` for is FETCHED the first time text
# needs it (Chrome loads a web font on first use) and measured with the downloaded file's own
# advances — Ahem's every glyph is one em wide, so `abcd` at 20px is 80px, whatever face
# fontconfig would substitute. The fetch is a `css` Resource Timing entry, and `document.fonts`
# is the CSS Font Loading set: one `FontFace` per `@font-face` rule with its status, `ready`,
# `check()` / `load()`, and a loading cycle's `loadingdone` / `loadingerror` events. A WOFF file
# is unwrapped natively, a WOFF2 one Brotli-decoded, and either measures with the face's own
# advances.
RSpec.describe 'web fonts', engine_global: true do
  AHEM = File.binread(File.expand_path('wpt/fonts/Ahem.ttf', __dir__))

  # Ahem encoded as a WOFF2 (Brotli), generated once from Ahem.ttf with `woff2_compress`.
  AHEM_WOFF2 = File.binread(File.expand_path('fixtures/fonts/Ahem.woff2', __dir__))

  # Ahem wrapped as a WOFF (1.0): the SFNT tables zlib-compressed one by one.
  def woff_of(sfnt)
    num = sfnt[4, 2].unpack1('n')
    tables = (0...num).map {|i|
      tag, csum, off, len = sfnt[12 + i * 16, 16].unpack('a4NNN')
      data = sfnt[off, len]
      comp = Zlib::Deflate.deflate(data)
      [tag, csum, comp.bytesize < data.bytesize ? comp : data, data.bytesize]
    }
    offset = 44 + num * 20
    dir = +''
    body = +''
    tables.each do |tag, csum, data, orig|
      dir << [tag, offset + body.bytesize, data.bytesize, orig, csum].pack('a4NNNN')
      body << data << ("\0" * ((4 - data.bytesize % 4) % 4))
    end
    total = 12 + num * 16 + tables.sum {|_, _, _, orig| orig + (4 - orig % 4) % 4 }
    (['wOFF', sfnt[0, 4], offset + body.bytesize, num, 0, total, 1, 0, 0, 0, 0, 0, 0].pack('a4a4NnnNnnNNNNN') + dir + body).b
  end

  def app
    ->(env) {
      case env['PATH_INFO']
      when '/ahem.ttf'  then [200, {'content-type' => 'font/ttf'}, [AHEM]]
      when '/ahem.woff' then [200, {'content-type' => 'font/woff'}, [woff_of(AHEM)]]
      when '/ahem.woff2' then [200, {'content-type' => 'font/woff2'}, [AHEM_WOFF2]]
      when '/missing.ttf' then [404, {'content-type' => 'text/plain'}, ['no']]
      when '/based/only.ttf' then [200, {'content-type' => 'font/ttf'}, [AHEM]]
      when '/inner-face.html'
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><style>@font-face { font-family: A; src: url(/ahem.ttf); }</style><span id="t" style="font: 20px A">abcd</span>']]
      when '/outer.html'
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><iframe src="/inner-face.html"></iframe>']]
      when '/framed.html'
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><iframe src="/based.html"></iframe><span id="t" style="font: 20px A">abcd</span>']]
      when '/based.html' then [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><base href="/based/"><body>']]
      when '/broken.ttf'  then [200, {'content-type' => 'font/ttf'}, ['not a font']]
      when '/weights.html'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><html><head><style>
            body { margin: 0; font: 20px monospace }
            @font-face { font-family: A; src: url("/ahem.ttf"); }
            @font-face { font-family: A; src: url("/ahem.ttf"); font-weight: bold; }
          </style></head><body><span id="s" style="font-family: A">abcd</span></body></html>
        HTML
      when '/chain.html'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><html><head><style>
            body { margin: 0; font: 20px monospace }
            @font-face { font-family: Chain; src: url("/missing.ttf"), url("/broken.ttf"), url("/ahem.ttf"); }
            @font-face { font-family: Broken; src: url("/broken.ttf"); }
            @font-face { font-family: Styled; src: url("/ahem.ttf"); font-style: italic; font-weight: 100; }
            @font-face { font-family: Styled; src: url("/missing.ttf"); font-style: normal; font-weight: 900; }
            @font-face { font-family: Later; src: url("/missing.ttf"); }
            @font-face { font-family: Later; src: url("/ahem.ttf"); }
          </style></head><body>
            <span id="chain" style="font-family: Chain">abcd</span>
            <span id="broken" style="font-family: Broken">abcd</span>
            <span id="italic" style="font-family: Styled; font-style: italic; font-weight: 900">abcd</span>
            <span id="upright" style="font-family: Styled; font-weight: 100">abcd</span>
            <span id="later" style="font-family: Later">abcd</span>
          </body></html>
        HTML
      when '/css/rel.css' then [200, {'content-type' => 'text/css'}, ['@font-face { font-family: Rel; src: url(ahem.ttf); }']]
      when '/css/ahem.ttf' then [200, {'content-type' => 'font/ttf'}, [AHEM]]
      when '/css/imp.css' then [200, {'content-type' => 'text/css'}, ['@font-face { font-family: Imp; src: url("ahem.ttf"); }']]
      when '/css/outer.css' then [200, {'content-type' => 'text/css'}, ['@import url(imp.css); @font-face { font-family: Outer; src: url("ahem.ttf"); } p { margin: 0 }']]
      when '/css/p.css' then [200, {'content-type' => 'text/css'}, ['@font-face { font-family: PrintOnly; src: url("ahem.ttf"); } #q { color: rgb(255, 0, 0) }']]
      when '/css/n.css' then [200, {'content-type' => 'text/css'}, ['@font-face { font-family: NoSupp; src: url("ahem.ttf"); } #q { color: rgb(0, 0, 255) }']]
      when '/css/y.css' then [200, {'content-type' => 'text/css'}, ['@font-face { font-family: YesSupp; src: url("ahem.ttf"); }']]
      when '/css/cond.css' then [200, {'content-type' => 'text/css'}, ['@import url(p.css) layer print; @import url(n.css) supports(display: nope); @import url(y.css) supports(display: grid);']]
      when '/cond.html'
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><link rel="stylesheet" href="/css/cond.css"><p id="q">q</p>']]
      when '/dup.html'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><style>@font-face { font-family: Dup; src: url("/ahem.ttf"); }</style>
          <style>@font-face { font-family: Dup; src: url("/ahem.ttf"); }</style>
          <link rel="stylesheet" href="/cyc-a.css">
        HTML
      when '/held.html'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><html><head><link rel="stylesheet" href="/css/outer.css"><style>body { margin: 0; font: 20px monospace }</style></head>
          <body><span id="imp" style="font-family: Imp">abcd</span><span id="outer" style="font-family: Outer">abcd</span></body></html>
        HTML
      when '/cyc-a.css' then [200, {'content-type' => 'text/css'}, ['@import url(/cyc-b.css); @font-face { font-family: CycA; src: url(/ahem.ttf); }']]
      when '/cyc-b.css' then [200, {'content-type' => 'text/css'}, ['@import url(/cyc-a.css); @font-face { font-family: CycB; src: url(/ahem.ttf); }']]
      when '/nested.html'
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><html><head>
            <link rel="stylesheet" href="/css/rel.css">
            <style>
              @import url("/css/imp.css");
              body { margin: 0; font: 20px monospace }
              @media screen { @font-face { font-family: InMedia; src: url("/ahem.ttf"); } }
              @supports (display: block) { @font-face { font-family: InSupports; src: url("/ahem.ttf"); } }
              @font-face { font-family: Bold; src: url("/ahem.ttf"); font-weight: bold; }
              @font-face { font-family: Bold; src: url("/missing.ttf"); font-weight: normal; }
            </style>
            <style media="print">@font-face { font-family: Print; src: url("/ahem.ttf"); }</style>
            <link rel="alternate stylesheet" title="alt" href="/css/imp.css">
          </head><body>
            <span id="rel" style="font-family: Rel">abcd</span>
            <span id="imp" style="font-family: Imp">abcd</span>
            <span id="media" style="font-family: InMedia">abcd</span>
            <span id="sup" style="font-family: InSupports">abcd</span>
            <span id="print" style="font-family: Print">abcd</span>
            <span id="bold" style="font-family: Bold; font-weight: bold">abcd</span>
            <span id="regular" style="font-family: Bold">abcd</span>
          </body></html>
        HTML
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><html><head><style>
            body { margin: 0; font: 20px monospace }
            @font-face { font-family: MyAhem; src: url("/ahem.ttf") format("truetype"); }
            @font-face { font-family: WoffAhem; src: url("/ahem.woff") format("woff"); }
            @font-face { font-family: TwoSrc; src: url("/ahem.woff2") format("woff2"), url("/ahem.ttf") format("truetype"); }
            @font-face { font-family: OnlyWoff2; src: url("/ahem.woff2") format("woff2"); }
            @font-face { font-family: Gone; src: url("/missing.ttf"); }
            @font-face { font-family: Overridden; src: url("/ahem.ttf"); ascent-override: 100%; descent-override: 100%; line-gap-override: 100%; }
            @font-face { font-family: Doubled; src: url("/ahem.ttf"); size-adjust: 200%; }
            @font-face { font-family: Combined; src: url("/ahem.ttf"); size-adjust: 200%; ascent-override: 100%; }
            @font-face { font-family: Scoped; src: url("/ahem.ttf"); size-adjust: 200%; unicode-range: U+41-5A; }
            @font-face { font-family: ScopedBase; src: url("/ahem.ttf"); }
            @font-face { font-family: Low; src: url("/ahem.ttf"); unicode-range: U+61-7A; }
          </style></head><body>
            <span id="t" style="font-family: MyAhem">abcd</span>
            <span id="w" style="font-family: WoffAhem">abcd</span>
            <span id="two" style="font-family: TwoSrc">abcd</span>
            <span id="m" style="font-family: monospace">abcd</span>
          </body></html>
        HTML
      end
    }
  end

  def session(path = '/')
    s = simulated_session(app)
    s.visit "http://www.example.com#{path}"
    s
  end

  def width(s, id)
    s.evaluate_script("document.getElementById(#{id.to_json}).getBoundingClientRect().width")
  end

  it 'measures text with the downloaded face' do
    s = session
    expect(width(s, 't')).to eq(80)                                        # four one-em glyphs at 20px
    expect(width(s, 'm')).not_to eq(80)
  end

  it 'unwraps a WOFF face on the host' do
    s = session
    expect(width(s, 'w')).to eq(80)
  end

  it 'takes the first supported src — a WOFF2 ahead of a TrueType one' do
    s = session
    expect(width(s, 'two')).to eq(80)                                      # the WOFF2 Ahem, decoded
    names = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return e.initiatorType === 'css'; }).map(function (e) { return e.name.split('/').pop(); })")
    expect(names).to include('ahem.woff2')                                 # the WOFF2 src was the one fetched
  end

  it 'records the fetch as a css Resource Timing entry, once per face' do
    s = session
    s.execute_script("var e = document.createElement('span'); e.style.fontFamily = 'MyAhem'; e.textContent = 'again'; document.body.appendChild(e); e.getBoundingClientRect();")
    entries = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return e.name.slice(-9) === '/ahem.ttf'; }).map(function (e) { return [e.initiatorType, e.responseStatus, e.encodedBodySize]; })")
    expect(entries).to eq([['css', 200, AHEM.bytesize]])
  end

  it 'exposes the CSS-connected faces on document.fonts with their status' do
    s = session
    faces = s.evaluate_script("Array.from(document.fonts).map(function (f) { return [f.family, f.status]; })")
    expect(faces).to include(['MyAhem', 'loaded'], ['WoffAhem', 'loaded'], ['Gone', 'unloaded'])
    expect(s.evaluate_script("[document.fonts.size, document.fonts.check('12px MyAhem'), document.fonts.check('12px Gone'), document.fonts.check('12px monospace')]")).to eq([11, true, false, true])
    expect(s.evaluate_script("Object.prototype.toString.call(document.fonts)")).to eq('[object FontFaceSet]')
  end

  it 'loads a face on demand through load() and rejects one that fails' do
    s = session
    s.execute_script(<<~JS)
      window.__l = [];
      document.fonts.load('16px Gone').then(function (fs) { __l.push(['gone', fs.length]); }, function (e) { __l.push(['gone', e.name]); });
      var f = new FontFace('Late', 'url(/ahem.ttf)');
      __l.push(['late before', f.status]);
      document.fonts.add(f);
      f.load().then(function (x) { __l.push(['late', x.status, document.fonts.check('10px Late')]); });
    JS
    expect(s.evaluate_script('__l')).to match_array([['late before', 'unloaded'], ['gone', 'NetworkError'], ['late', 'loaded', true]])
    expect(s.evaluate_script("Array.from(document.fonts).filter(function (f) { return f.family === 'Gone'; })[0].status")).to eq('error')
  end

  # A face another realm loads moves a frame's set all the same, and the set's events are its own realm's — its
  # FontFaceSetLoadEvent, its `fontfaces` arrays — whichever realm's face went loading or failed.
  it "fires a set's load events in the set's realm for a face of another realm's" do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><iframe srcdoc="<p>x"></iframe>']] })
    s.visit '/'
    s.execute_script(<<~JS)
      window.__l = [];
      const w = frames[0], set = w.document.fonts;
      for (const t of ['loading', 'loadingdone', 'loadingerror']) {
        set.addEventListener(t, (e) => __l.push([t, e instanceof w.FontFaceSetLoadEvent, e.fontfaces instanceof w.Array]));
      }
      const f = new FontFace('X', 'url(/nope.woff)');
      set.add(f);
      f.load().catch(() => {});
    JS
    expect(s.evaluate_script('__l')).to eq([['loading', true, true], ['loadingdone', true, true], ['loadingerror', true, true]])
  end

  # (…`ready` fulfilled as the set switches to loaded, its `loadingdone` / `loadingerror` a task queued then: CSS Font
  # Loading "switch the FontFaceSet to loaded", steps 4-5 (ED 22 October 2026) — where Chrome fires both events first
  # and Firefox fulfils it between them: `loading | done:1 | error:1 | ready:loaded` and `loading | done:1 | ready:loaded
  # | error:1`, Chrome 158 / Firefox 162, 2026-12-09)
  it 'runs a loading cycle with loadingdone and loadingerror events, ready fulfilled as it ends' do
    s = session
    s.execute_script(<<~JS)
      window.__ev = []; window.__err = [];
      document.fonts.addEventListener('loading', function () { __ev.push('loading'); });
      document.fonts.addEventListener('loadingdone', function (e) { __ev.push('done'); });
      document.fonts.addEventListener('loadingerror', function (e) { __err.push.apply(__err, e.fontfaces.map(function (f) { return f.family; })); });
      var el = document.createElement('span'); el.style.fontFamily = 'Gone'; el.textContent = 'x'; document.body.appendChild(el);
      document.fonts.ready.then(function (set) { __ev.push('ready:' + set.status); });
    JS
    # A fetch opens a cycle, and closes it. (OPEN: Chrome and Firefox have the set `loading` as the layout that needs
    # the face is flushed — `ready` read then is the cycle's own. Here the download begins a task later, so a `ready`
    # read in the same script is the fulfilled one of before, and its reaction may run before `loading`.)
    events = s.evaluate_script('__ev')
    expect(events).to contain_exactly('loading', 'ready:loaded', 'done')
    expect(events.index('loading')).to be < events.index('done')
    expect(s.evaluate_script('__err')).to eq(['Gone'])                   # the 404 face errors
    faces = s.evaluate_script("Array.from(document.fonts).filter(function (f) { return ['MyAhem', 'WoffAhem', 'TwoSrc'].indexOf(f.family) !== -1; }).map(function (f) { return f.status; })")
    expect(faces).to eq(%w[loaded loaded loaded])                        # the working faces are in
  end

  it 'measures a face script added to the set' do
    s = session
    s.execute_script("document.fonts.add(new FontFace('Added', 'url(/ahem.ttf)')); var el = document.createElement('span'); el.id = 'added'; el.style.fontFamily = 'Added'; el.textContent = 'abcd'; document.body.appendChild(el);")
    expect(width(s, 'added')).to eq(80)
  end

  # …and a worker's, to its own set (`self.fonts`): its font source, which an OffscreenCanvas there measures with (CSS Font
  # Loading §4.1, "Worker FontFaceSources").
  it "measures a worker's canvas text with a face added to the worker's set" do
    s = session
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const src = `(async () => {
        const c = new OffscreenCanvas(10, 10).getContext('2d');
        const f = new FontFace('W', 'url(${location.origin}/ahem.ttf)');
        self.fonts.add(f);
        await f.load();
        c.font = '20px W';
        self.postMessage([f.status, c.measureText('abcd').width]);
      })();`;
      const w = new Worker(URL.createObjectURL(new Blob([src])));
      w.onmessage = (e) => done(e.data);
      w.onerror = (e) => done('error ' + e.message);
    JS
    expect(got).to eq(['loaded', 80])
  end

  # A script's face resolves its `src` against its realm's API base URL — the document's base URL — and a set matches its
  # faces by their stretch before their style and weight (CSS Fonts 4 §5.2): `condensed` takes the condensed face only.
  it "resolves a script face's src against the document's base URL, and matches a set's faces by their stretch" do
    s = session('/based.html')
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const c = new FontFace('S', 'url(only.ttf)', {stretch: 'condensed'}), n = new FontFace('S', 'url(/missing.ttf)');
      document.fonts.add(c);
      document.fonts.add(n);
      Promise.allSettled([c.load(), n.load()]).then(() => done([c.status, n.status, document.fonts.check('condensed 20px S'), document.fonts.check('20px S')]));
    JS
    expect(got).to eq(['loaded', 'error', true, false])
  end

  # A FontFace's `src` is ONE `src` value, whole: trailing text is no descriptor of the face's but an error, as Chrome's.
  it 'errors a face whose src string runs past its one value' do
    s = session
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const f = new FontFace('A', 'url(/ahem.ttf); font-weight: 900');
      f.loaded.catch((e) => done([f.status, f.weight, e.name]));
    JS
    expect(got).to eq(['error', 'normal', 'SyntaxError'])
  end

  # A face another realm made, in this document's set, is this document's to measure with — renamed, it is no longer
  # the face of the family it was.
  it "follows a descriptor rewritten on another realm's face in the set" do
    s = session('/framed.html')
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const f = new (document.querySelector('iframe').contentWindow.FontFace)('A', 'url(/ahem.ttf)');
      document.fonts.add(f);
      f.load().then(() => {
        const before = t.getBoundingClientRect().width;
        f.family = 'Q';
        done([before, t.getBoundingClientRect().width === before]);
      });
    JS
    expect(got).to eq([80, false])
  end

  # A CSS-connected face whose file layout already fetched starts loaded in its own realm's set — read through another
  # realm's FontFaceSet methods too, which settle it by what ITS document's text asked for: a face nothing used is
  # `unloaded`, though another face downloaded its URL (Chrome and Firefox, csim-bench rv `sh1nob`).
  it "starts a CSS-connected face loaded by its own realm's fetches, whichever realm reads the set" do
    s = session('/outer.html')
    got = s.evaluate_script(<<~JS)
      (() => {
        const d = frames[0].document;
        d.getElementById('t').getBoundingClientRect();
        [...d.fonts];
        d.styleSheets[0].insertRule('@font-face { font-family: C; src: url(/ahem.ttf); }', 1);
        const seen = [];
        FontFaceSet.prototype.forEach.call(d.fonts, (f) => seen.push(f.family + ':' + f.status));
        return seen;
      })()
    JS
    expect(got).to eq(%w[A:loaded C:unloaded])
  end

  # load() tries a face's sources in order: an installed `local()` font ahead of a download that fails loads the face.
  it 'loads a script face from its first source that gives a font, a local() one ahead of a download' do
    s = session
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const f = new FontFace('X', 'local("Liberation Sans"), url(/missing.ttf)');
      f.load().then(() => done(f.status), () => done(f.status));
    JS
    expect(got).to eq('loaded')
  end

  # A set's loading cycle is of the faces it holds: one loaded that no set holds settles on its own, and the document's
  # set fires none of its events for it (Chrome: `p:error` alone, the set empty).
  it 'loads a face no set holds without running a set loading cycle' do
    s = session
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0], seen = [], before = document.fonts.size;
      for (const type of ['loading', 'loadingdone', 'loadingerror']) document.fonts.addEventListener(type, () => seen.push(type));
      const f = new FontFace('X', 'url(/missing.ttf)');
      f.load().catch(() => setTimeout(() => done([f.status, seen, document.fonts.size === before]), 50));
    JS
    expect(got).to eq(['error', [], true])
  end

  # A CSS-connected face is one its document's set holds: its own load() settles through that set's cycle, whose events
  # are FontFaceSetLoadEvents — `loading` with no faces, `loadingerror` with the face that failed (Chrome).
  it "settles a CSS-connected face's own load() through its document's set" do
    s = session
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0], seen = [];
      for (const type of ['loading', 'loadingerror']) document.fonts.addEventListener(type, (e) => seen.push(type + ':' + e.fontfaces.map((f) => f.family).join()));
      const style = document.createElement('style');
      style.textContent = '@font-face { font-family: Gone2; src: url(/missing.ttf); }';
      document.head.appendChild(style);
      const face = [...document.fonts].find((f) => f.family === 'Gone2');
      face.load().catch(() => setTimeout(() => done([face.status, seen]), 50));
    JS
    expect(got).to eq(['error', ['loading:', 'loadingerror:Gone2']])
  end

  # A `size-adjust` of 0% scales the face's every advance to nothing: its text has no width (Chrome: 0).
  it 'lays text out at no width under a size-adjust of 0%' do
    s = session
    s.execute_script(<<~JS)
      const style = document.createElement('style');
      style.textContent = '@font-face { font-family: Zero; src: url(/ahem.ttf); size-adjust: 0%; }';
      document.head.appendChild(style);
      const el = document.createElement('span'); el.id = 'zero'; el.style.font = '20px Zero'; el.textContent = 'abc';
      document.body.appendChild(el);
    JS
    expect(width(s, 'zero')).to eq(0)
  end

  # A face settles once in its set's loading cycle, however often its file is asked for again — the document's face
  # list handed over anew after another document's was.
  it "settles a face once in its set's cycle when the face list is handed over again" do
    s = session
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0], seen = [];
      document.fonts.addEventListener('loadingdone', (e) => seen.push(e.fontfaces.length));
      document.fonts.add(new FontFace('Twice', 'url(/ahem.ttf)'));
      const ctx = document.createElement('canvas').getContext('2d');
      ctx.font = '20px Twice';
      ctx.measureText('a');
      document.implementation.createHTMLDocument('').fonts.size;
      ctx.measureText('a');
      setTimeout(() => done(seen), 50);
    JS
    expect(got).to eq([1])
  end

  # ── which rules apply, and against what base ──
  it 'resolves a src against the stylesheet that declares it' do
    s = session('/nested.html')
    expect(width(s, 'rel')).to eq(80)
    names = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return e.initiatorType === 'css'; }).map(function (e) { return e.name.replace('http://www.example.com', ''); })")
    expect(names).to include('/css/ahem.ttf')
  end

  it 'sees faces inside @import, @media and @supports, and not those of a print or alternate sheet' do
    s = session('/nested.html')
    expect([width(s, 'imp'), width(s, 'media'), width(s, 'sup')]).to eq([80, 80, 80])
    expect(width(s, 'print')).not_to eq(80)
    families = s.evaluate_script("Array.from(document.fonts).map(function (f) { return f.family; })")
    expect(families).to include('Rel', 'Imp', 'InMedia', 'InSupports')
    expect(families).not_to include('Print')
    expect(families.count('Imp')).to eq(1)                                # the alternate sheet's copy is off
  end

  it 'picks the face by weight' do
    s = session('/nested.html')
    expect(width(s, 'bold')).to eq(80)
    expect(width(s, 'regular')).not_to eq(80)                                 # the normal-weight face 404s
  end

  it 'falls through a src list past a missing and a broken file to the first that loads' do
    s = session('/chain.html')
    expect(width(s, 'chain')).to eq(80)
    expect(s.evaluate_script("Array.from(document.fonts).filter(function (f) { return f.family === 'Chain'; })[0].status")).to eq('loaded')
  end

  it 'errors a face whose only file is not a font' do
    s = session('/chain.html')
    expect(width(s, 'broken')).not_to eq(80)
    expect(s.evaluate_script("Array.from(document.fonts).filter(function (f) { return f.family === 'Broken'; })[0].status")).to eq('error')
  end

  it 'matches font-style before font-weight, and takes the later of two equal rules' do
    s = session('/chain.html')
    expect(width(s, 'italic')).to eq(80)                                      # the italic face, though its weight is far off
    expect(width(s, 'upright')).not_to eq(80)                                 # the upright face (404) beats the italic one
    expect(width(s, 'later')).to eq(80)                                       # the later rule wins the tie
  end

  it "keeps the page's faces when another document's are asked for" do
    s = session('/weights.html')
    got = s.evaluate_script(<<~JS)
      (function () {
        document.getElementById('s').getBoundingClientRect();                   // (…the page's faces indexed first)
        var other = document.implementation.createHTMLDocument('');
        other.head.innerHTML = '<style>@font-face { font-family: Zed; src: url(/missing.ttf); }</style>';
        other.fonts.size;                                                       // (…then another document's)
        return ['bold', 'italic'].map(function (v) {
          var e = document.createElement('span'); e.style.fontFamily = 'A'; e.textContent = 'abcd';
          if (v === 'bold') e.style.fontWeight = 'bold'; else e.style.fontStyle = 'italic';
          document.body.appendChild(e);
          return e.getBoundingClientRect().width;
        });
      })()
    JS
    expect(got).to eq([80, 80])                                                 # still Ahem, both
  end

  # A family whose quoted name holds a comma is one family (CSS Fonts 4 §2.1), its @font-face the one it names.
  it 'takes a quoted family name with a comma in it as one family' do
    s = session('/weights.html')
    s.execute_script(<<~JS)
      var st = document.createElement('style');
      st.textContent = '@font-face { font-family: "Ah, em"; src: url("/ahem.ttf"); }';
      document.head.appendChild(st);
      var el = document.createElement('span');
      el.id = 'comma';
      el.style.fontFamily = '"Ah, em", monospace';
      el.textContent = 'abcd';
      document.body.appendChild(el);
    JS
    expect(width(s, 'comma')).to eq(80)
  end

  it 'does not loop on an @import cycle' do
    s = session
    s.execute_script("var st = document.createElement('style'); st.textContent = '@import url(/cyc-a.css);'; document.head.appendChild(st); var el = document.createElement('span'); el.id = 'cyc'; el.style.fontFamily = 'CycA'; el.textContent = 'ab'; document.body.appendChild(el);")
    expect(width(s, 'cyc')).to eq(40)
    fetches = s.evaluate_script("performance.getEntriesByType('resource').filter(function (e) { return /cyc-[ab].css/.test(e.name); }).length")
    expect(fetches).to be <= 2                                                # each imported sheet once, no runaway
  end

  it 'shares one temp file across identical buffer faces' do
    s = session
    s.execute_script("fetch('/ahem.ttf').then(function (r) { return r.arrayBuffer(); }).then(function (buf) { for (var i = 0; i < 50; i++) new FontFace('B' + i, buf); window.__done = 1; });")
    expect(s.evaluate_script('window.__done')).to eq(1)                       # 50 buffer faces, no fd blow-up (content-addressed)
  end

  it 'follows insertRule and deleteRule on an existing sheet' do
    s = session
    s.execute_script("var el = document.createElement('span'); el.id = 'ins'; el.style.fontFamily = 'Inserted'; el.textContent = 'abcd'; document.body.appendChild(el);")
    expect(width(s, 'ins')).not_to eq(80)
    s.execute_script("document.styleSheets[0].insertRule('@font-face { font-family: Inserted; src: url(/ahem.ttf); }', 0)")
    expect(width(s, 'ins')).to eq(80)
    s.execute_script("document.styleSheets[0].deleteRule(0)")
    expect(width(s, 'ins')).not_to eq(80)
  end

  # …and a `<style>` declaring one inserted or removed, measured in the SAME task: the face index is keyed on the
  # cascade version, which moves when the sheets the cascade takes do. (Keyed on the settle generation too, it saw
  # every DOM mutation, and rebuilt itself on each of them.)
  it 'follows a <style> declaring a face inserted and removed within one task' do
    s = session
    got = s.evaluate_script(<<~JS)
      (() => {
        const el = document.createElement('span'); el.style.fontFamily = 'Styled'; el.textContent = 'abcd'; document.body.appendChild(el);
        const w = () => el.getBoundingClientRect().width, before = w();
        const st = document.createElement('style'); st.textContent = '@font-face { font-family: Styled; src: url(/ahem.ttf); }';
        document.head.appendChild(st);
        const with_ = w();
        st.remove();
        return [before, with_, w()];
      })()
    JS
    expect(got[0]).not_to eq(80)
    expect(got[1..]).to eq([80, got[0]])
  end

  it 'lays text out again when a face is added to the set and loaded' do
    s = session
    s.execute_script("var el = document.createElement('span'); el.id = 'late'; el.style.fontFamily = 'Late'; el.textContent = 'abcd'; document.body.appendChild(el);")
    expect(width(s, 'late')).not_to eq(80)
    s.execute_script("var f = new FontFace('Late', 'url(/ahem.ttf)'); document.fonts.add(f); window.__ld = f.load();")
    expect(width(s, 'late')).to eq(80)
  end

  # …but a face layout asks for itself is no change of the rule set: asking — its download begun, or its file there at
  # once — keeps the layout epoch. Refreshing the cascade for it threw every kept subtree away — a whole relayout per page
  # load on a Redmine page for its Noto Sans.
  it 'keeps the layout epoch when layout fetches a face' do
    s = simulated_session(app)
    s.visit 'http://www.example.com/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const el = document.createElement('span');
        el.style.fontFamily = 'OnlyWoff2'; el.textContent = 'abcd';           // a face nothing has used yet
        document.body.appendChild(el);
        const epoch = RustyRacer.steps.layoutEpoch();
        el.getBoundingClientRect();
        document.body.getBoundingClientRect();
        return RustyRacer.steps.layoutEpoch() === epoch;
      })()
    JS
    expect(got).to be(true)
  end

  # A sheet's faces are read from the cascade's own parse — its `@import`s' first, each against its own URL — and not
  # from a CSSOM built for the purpose: the one that declared a Redmine page's Noto Sans cost 4 ms a load. A sheet a
  # script has built the CSSOM of is read from there, since the script may have edited it. (That none was built before is
  # the driver's alone to see, `hostSteps.ownerSheetMade`: no page can.)
  it 'finds a linked sheet\'s faces, and its imports\', without building its CSSOM' do
    s = session('/held.html')
    expect([width(s, 'imp'), width(s, 'outer')]).to eq([80, 80])
    got = s.evaluate_script(<<~JS)
      (() => {
        const link = document.querySelector('link');
        const before = [RustyRacer.steps.ownerSheetMade(link), Array.from(document.fonts).map((f) => f.family).sort().join(',')];
        link.sheet.insertRule('@font-face { font-family: Late; src: url("ahem.ttf"); }', 1);
        return [before, Array.from(document.fonts).map((f) => f.family).sort().join(',')];
      })()
    JS
    expect(got).to eq([[false, 'Imp,Outer'], 'Imp,Late,Outer'])
  end

  # Each face is ONE FontFace, however many sheets share its text and however its rules were read: two `<style>`s of
  # one text, and an import cycle, once each (Chrome: `[CycB, CycA]`); and the face a script holds stays the one
  # `document.fonts` lists after the sheet's CSSOM is built and the cascade moves — and after a script edits one of the
  # two `<style>`s, which then holds a copy of their shared parse of its own.
  it 'lists every face once, and the same FontFace whether or not the sheet has been built' do
    s = session('/dup.html')
    got = s.evaluate_script(<<~JS)
      (() => {
        const faces = () => Array.from(document.fonts);
        const before = faces(), linked = before[2];
        document.querySelector('link').sheet.cssRules;
        document.head.appendChild(document.createElement('style')).textContent = 'p { color: red }';
        const built = faces()[2] === linked;
        const [first, second] = document.querySelectorAll('style');
        second.sheet.insertRule('p { color: blue }', 0);
        const once = faces();
        first.sheet.insertRule('p { color: green }', 0);
        const twice = faces();
        return [
          before.map((f) => f.family).join(','), new Set(before).size === before.length, built,
          before.every((f, i) => once[i] === f), before.every((f, i) => twice[i] === f)
        ];
      })()
    JS
    expect(got).to eq(['Dup,Dup,CycB,CycA', true, true, true, true])
  end

  # …and a sheet of the same text elsewhere — a shadow root's, a constructed one in no tree — edited, leaves the
  # document's face alone.
  it 'keeps a face\'s FontFace when another sheet of its text is edited' do
    s = session('/dup.html')
    got = s.evaluate_script(<<~JS)
      (() => {
        const text = '@font-face { font-family: Dup; src: url("/ahem.ttf"); }';
        const before = Array.from(document.fonts);
        const host = document.body.appendChild(document.createElement('div'));
        const root = host.attachShadow({ mode: 'open' });
        root.appendChild(document.createElement('style')).textContent = text;
        getComputedStyle(host).color;
        root.querySelector('style').sheet.insertRule('p { color: blue }', 0);
        const loose = new CSSStyleSheet();
        loose.replaceSync(text);
        loose.insertRule('p { color: blue }', 0);
        const after = Array.from(document.fonts);
        return [after.length, before.every((f, i) => after[i] === f)];
      })()
    JS
    expect(got).to eq([4, true])
  end

  # A document of the realm's no browsing context renders — `createHTMLDocument`'s, a DOMParser's — is styled by no
  # engine, so its sheets connect no face, and the realm document's are not its own (Firefox: 0; Chrome lists the
  # realm document's faces there).
  it 'connects no face to a document no engine styles' do
    s = session('/dup.html')
    got = s.evaluate_script(<<~JS)
      (() => {
        const inert = document.implementation.createHTMLDocument('');
        inert.head.appendChild(inert.createElement('style')).textContent = '@font-face { font-family: Own; src: url("/ahem.ttf"); }';
        const parsed = new DOMParser().parseFromString('<style>@font-face { font-family: P; src: url("/ahem.ttf"); }</style>', 'text/html');
        return [document.fonts.size, inert.fonts.size, parsed.fonts.size];
      })()
    JS
    expect(got).to eq([4, 0, 0])
  end

  # …and a face keeps its FontFace while rules are inserted and deleted around it, as a browser keys it by its rule.
  it 'keeps a face\'s FontFace across an insertRule and a deleteRule before it' do
    s = session('/held.html')
    got = s.evaluate_script(<<~JS)
      (() => {
        const fonts = () => Array.from(document.fonts);
        const held = fonts();
        const sheet = document.querySelector('link').sheet;
        sheet.insertRule('@font-face { font-family: Ins; src: url("ahem.ttf"); }', 1);
        const inserted = fonts();
        sheet.deleteRule(1);
        return [inserted.map((f) => f.family).join(','), held.every((f) => inserted.includes(f)), held.every((f) => fonts().includes(f))];
      })()
    JS
    expect(got).to eq(['Imp,Ins,Outer', true, true])
  end

  # A controlled document fetches a face's source through its service worker (destination `font`) — a face its sheets
  # declared before the page was controlled included, once it is.
  it 'fetches a face listed before the page was controlled through the service worker once it is' do
    worker = <<~JS
      self.addEventListener('install', () => self.skipWaiting());
      self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()));
      const seen = [];
      self.addEventListener('fetch', (e) => { if (e.request.destination === 'font') seen.push(new URL(e.request.url).pathname); });
      self.onmessage = (e) => e.source.postMessage(seen.slice());
    JS
    page = <<~HTML
      <!DOCTYPE html><meta charset="utf-8">
      <style>@font-face { font-family: Late; src: url("/ahem.ttf"); }</style><p>x</p>
      <script>
        navigator.serviceWorker.addEventListener('message', (e) => { window.seen = e.data; });
        document.fonts.size;
        navigator.serviceWorker.register('/sw.js');
      </script>
    HTML
    a = lambda {|env|
      case env['PATH_INFO']
      when '/sw.js' then [200, {'content-type' => 'text/javascript'}, [worker]]
      when '/ahem.ttf' then [200, {'content-type' => 'font/ttf'}, [AHEM]]
      else [200, {'content-type' => 'text/html'}, [page]]
      end
    }
    s = simulated_session(a)
    s.visit '/'
    expect(poll_until { s.evaluate_script("navigator.serviceWorker.controller?.state === 'activated'") }).to be true
    s.execute_script(<<~JS)
      document.head.appendChild(document.createElement('style')).textContent = 'p { color: red }';
      document.querySelector('p').style.fontFamily = 'Late';
      document.body.getBoundingClientRect();
      navigator.serviceWorker.controller.postMessage('seen');
    JS
    expect(poll_until { s.evaluate_script('window.seen') }).to eq(['/ahem.ttf'])
  end

  # CSS Font Loading §2.2: a CSS-connected face's attributes are its rule's descriptors. A CSSOM edit of the rule is read
  # by the same FontFace; a `<style>` given new text is a new sheet, whose rule is a face of its own — even given its
  # old text back, unread in between (Chrome makes a new one for the CSSOM edit too, and keeps the old one for the same
  # text: Blink quirks the spec does not have); and a value a script set on the face stays until the rule says
  # something new.
  it 'reflects its rule\'s descriptors on a CSS-connected FontFace' do
    s = session('/held.html')
    got = s.evaluate_script(<<~JS)
      (() => {
        const v = () => Array.from(document.fonts).find((f) => f.family === 'V');
        const desc = (f) => [f.weight, f.style, f.stretch].join(':');
        const style = document.head.appendChild(document.createElement('style'));
        style.textContent = '@font-face { font-family: V; src: url(/ahem.ttf); font-weight: 400 }';
        const first = v();
        first.weight = '600';
        const scripted = desc(v());
        style.textContent = '@font-face { font-family: V; src: url(/ahem.ttf); font-weight: 700; font-style: italic; font-stretch: 75% }';
        const second = v(), rewritten = desc(second);
        style.sheet.cssRules[0].style.fontWeight = '300';
        const edited = v();
        const text = style.textContent;
        style.textContent = '@font-face { font-family: V; src: url(/ahem.ttf); font-weight: 900 }';
        style.textContent = text;
        return [scripted, rewritten, second === first, desc(edited), edited === second, v() === edited, Object.keys(second).length];
      })()
    JS
    expect(got).to eq(['600:normal:normal', '700:italic:75%', false, '300:italic:75%', true, false, 0])
  end

  # An `@import`'s conditions hold of the sheet it imports, faces and rules alike: `layer print` is a media query after
  # a layer, `supports()` a condition (a bare declaration included).
  it 'imports a sheet only where its media query and supports() condition hold' do
    s = session('/cond.html')
    got = s.evaluate_script("[Array.from(document.fonts).map((f) => f.family).join(','), getComputedStyle(document.getElementById('q')).color]")
    expect(got).to eq(['YesSupp', 'rgb(0, 0, 0)'])
  end

  it 'fails a cross-origin face the server does not share' do
    s = session
    s.execute_script("var st = document.createElement('style'); st.textContent = '@font-face { font-family: Xo; src: url(http://other.example.com/ahem.ttf); }'; document.head.appendChild(st); var el = document.createElement('span'); el.id = 'xo'; el.style.fontFamily = 'Xo'; el.textContent = 'abcd'; document.body.appendChild(el);")
    expect(width(s, 'xo')).not_to eq(80)
    expect(s.evaluate_script("Array.from(document.fonts).filter(function (f) { return f.family === 'Xo'; })[0].status")).to eq('error')
  end

  it 'measures with a WOFF2 face' do
    s = session
    s.execute_script("var el = document.createElement('span'); el.id = 'w2'; el.style.fontFamily = 'OnlyWoff2'; el.textContent = 'abcd'; document.body.appendChild(el);")
    expect(width(s, 'w2')).to eq(80)                                       # four one-em Ahem glyphs at 20px
    expect(s.evaluate_script("Array.from(document.fonts).filter(function (f) { return f.family === 'OnlyWoff2'; })[0].status")).to eq('loaded')
  end

  it 'draws a WOFF2 face with its own outlines' do
    # The container's glyf / loca are stored transformed; drawing needs them rebuilt, not just the metrics tables.
    s = session
    s.execute_script(<<~JS)
      window.__px = null;
      document.fonts.load('20px OnlyWoff2').then(function () {
        var ctx = document.createElement('canvas').getContext('2d');
        ctx.font = '20px OnlyWoff2';
        ctx.fillText('X', 0, 20);
        __px = [ctx.getImageData(10, 10, 1, 1).data[3], ctx.getImageData(30, 10, 1, 1).data[3]];
      });
    JS
    expect(s.evaluate_script('__px')).to eq([255, 0])                      # Ahem's X is its whole em box
  end

  it 'rejects a font shorthand it cannot parse' do
    s = session
    expect(s.evaluate_script("['12px inherit', 'MyAhem', '', '12px', 'var(--x) MyAhem', '12px initial'].map(function (f) { try { document.fonts.check(f); return 'ok'; } catch (e) { return e.name; } })")).to eq(%w[SyntaxError] * 6)
    s.execute_script("window.__r = null; document.fonts.load('12px inherit').then(function () { __r = 'ok'; }, function (e) { __r = e.name; });")
    expect(s.evaluate_script('__r')).to eq('SyntaxError')
    expect(s.evaluate_script("[document.fonts.check('bold 16px MyAhem'), document.fonts.check('12px/1.5 \"MyAhem\", monospace')]")).to eq([true, true])
  end

  # CSS Font Loading's "find the matching font faces": for each family the shorthand names, the faces font matching picks
  # for its style and weight, and of a `unicode-range` split the ones covering a character of the text (" " where none
  # is given) — not every face of the family. Chrome 155 and Firefox, the same script: check false; the G face out of
  # " b" and in for "A"; a bold load fetches the 700 face alone, an italic one the italic face alone.
  it 'loads and checks only the faces font matching picks' do
    s = session
    got = s.evaluate_script(<<~JS)
      (() => {
        const f400 = new FontFace('F', 'url(nope400.woff)', { weight: '400' });
        const f700 = new FontFace('F', 'url(nope700.woff)', { weight: '700' });
        const fi = new FontFace('F', 'url(nopei.woff)', { style: 'italic' });
        const g = new FontFace('G', 'url(nopeg.woff)', { unicodeRange: 'U+0041' });
        for (const f of [f400, f700, fi, g]) document.fonts.add(f);
        const out = [document.fonts.check('16px F'), document.fonts.check('16px G', 'b'), document.fonts.check('16px G', 'A')];
        document.fonts.load('bold 16px F').catch(() => {});
        out.push([f400, f700, fi].map((f) => f.status).join());
        document.fonts.load('italic 16px F').catch(() => {});
        out.push([f400, f700, fi].map((f) => f.status).join());
        document.fonts.load('16px G', 'b').catch(() => {});
        return out.concat(g.status);
      })()
    JS
    expect(got).to eq([false, true, false, 'unloaded,loading,unloaded', 'unloaded,loading,loading', 'unloaded'])
  end

  it 'builds a face from a buffer and measures with it' do
    s = session
    s.execute_script(<<~JS)
      window.__b = [];
      fetch('/ahem.ttf').then(function (r) { return r.arrayBuffer(); }).then(function (buf) {
        var f = new FontFace('Buf', buf); document.fonts.add(f);
        return f.loaded.then(function () { __b.push(f.status); var el = document.createElement('span'); el.id = 'buf'; el.style.fontFamily = 'Buf'; el.textContent = 'abcd'; document.body.appendChild(el); });
      });
      var bad = new FontFace('Bad', new ArrayBuffer(10)); bad.loaded.catch(function (e) { __b.push(e.name); });
    JS
    expect(s.evaluate_script('__b')).to match_array(%w[loaded SyntaxError])
    expect(width(s, 'buf')).to eq(80)
  end

  # What a browser's font sanitizer refuses, and what it lets pass (font_check.rs): each as Chrome 159 and Firefox 162 have it
  # (2026-12-28), `load()` rejecting with a SyntaxError.
  describe 'a damaged font' do
    let(:woff) { woff_of(AHEM) }

    # The status of a FontFace of each file of `files`, by its name.
    def statuses(files)
      files.each_value {|bytes| expect(bytes.encoding).to eq(Encoding::BINARY) }
      session.evaluate_script(<<~JS)
        (async () => {
          const statuses = {};
          for (const [name, bytes] of Object.entries(#{files.transform_values {|bytes| [bytes].pack('m0') }.to_json})) {
            const face = new FontFace('Damaged', Uint8Array.from(atob(bytes), (c) => c.charCodeAt(0)).buffer);
            await face.load().catch((e) => { if (e.name !== 'SyntaxError') throw e; });
            statuses[name] = face.status;
          }
          return statuses;
        })()
      JS
    end

    # `bytes` with `value` written at `at`.
    def patched(bytes, at, value) = bytes.b.tap {|copy| copy[at, value.bytesize] = value.b }
    def long(number) = [number].pack('N')

    # Ahem's tables by their tags, and an SFNT of the tables `tables`.
    let(:tables) { (0...AHEM[4, 2].unpack1('n')).to_h {|i| AHEM[12 + i * 16, 16].unpack('a4x4NN').then {|tag, at, length| [tag, AHEM[at, length]] } } }
    def padded(data) = data + "\0" * (-data.bytesize % 4)
    def sfnt_of(tables)
      at = 12 + 16 * tables.size
      directory = tables.map {|tag, data| [tag, 0, at, data.bytesize].pack('a4NNN').tap { at += padded(data).bytesize } }
      ["\0\1\0\0", [tables.size, 0, 0, 0].pack('n4'), *directory, *tables.values.map {|data| padded(data) }].join.b
    end

    it 'is refused for a WOFF header or directory that does not add up' do
      expect(statuses(
        'whole'       => woff,
        'version'     => patched(woff, 20, "\0\x09\0\x09"),
        'checksum'    => patched(woff, 44 + 16, long(0)),
        'flavor'      => patched(woff, 4, 'abcd'),
        'length'      => patched(woff, 8, long(woff.bytesize + 4)),
        'reserved'    => patched(woff, 14, "\0\1"),
        'total'       => patched(woff, 16, long(woff[16, 4].unpack1('N') + 4)),
        'offset'      => patched(woff, 44 + 4, long(woff[48, 4].unpack1('N') + 1)),
        'cut'         => woff[0...-4].b,
        'trailed'     => patched("#{woff}junk", 8, long(woff.bytesize + 4)),
        'metadata'    => patched(woff, 24, long(1 << 20) + long(10) + long(10)),
        'zlib stream' => patched(woff, woff[48, 4].unpack1('N') + 2, "\xFF\xFF\xFF\xFF"),
        'WOFF2'       => AHEM_WOFF2.b,
        'WOFF2 cut'   => AHEM_WOFF2[0...-4].b,
        'WOFF2 total' => patched(AHEM_WOFF2, 16, long(AHEM_WOFF2.bytesize - 1))
      )).to eq(
        'whole' => 'loaded', 'version' => 'loaded', 'checksum' => 'loaded', 'flavor' => 'error', 'length' => 'error', 'reserved' => 'error',
        'total' => 'error', 'offset' => 'error', 'cut' => 'error', 'trailed' => 'error', 'metadata' => 'error', 'zlib stream' => 'error',
        'WOFF2' => 'loaded', 'WOFF2 cut' => 'error', 'WOFF2 total' => 'error'
      )
    end

    it 'is refused for a table every font needs that is missing or empty, and for no other' do
      optional = tables.keys - %w[OS/2 cmap glyf head hhea hmtx loca maxp name post]
      expect(optional).to eq(%w[gasp])
      expect(statuses(tables.keys.to_h {|tag| [tag, sfnt_of(tables.except(tag))] })).to eq(tables.keys.to_h {|tag| [tag, optional.include?(tag) ? 'loaded' : 'error'] })
      expect(statuses(tables.keys.to_h {|tag| [tag, sfnt_of(tables.merge(tag => ''))] }).values).to all(eq('error'))
    end

    it 'is refused for a table that does not parse' do
      filled = ->(byte) { tables.to_h {|tag, data| [tag, sfnt_of(tables.merge(tag => (byte * data.bytesize).b))] } }
      loaded = ->(files) { statuses(files).select {|_, status| status == 'loaded' }.keys }
      expect(loaded.call(tables.to_h {|tag, data| [tag, sfnt_of(tables.merge(tag => data[0, data.bytesize / 2]))] })).to eq(%w[name])
      expect(loaded.call(filled.call("\xFF"))).to eq(%w[gasp hmtx loca])
      expect(loaded.call(filled.call("\0"))).to eq(%w[OS/2 gasp glyf hmtx loca])
    end

    # (…a table no browser reads, `ZZZZ`, may be damaged in the file round it)
    it 'is refused for a stream of a WOFF only where the table is read' do
      damaged = ->(tag) {
        woff_of(sfnt_of(tables.merge(tag => "\0\1\0\0" * 64))).tap {|woff|
          entry      = (44...woff.bytesize).step(20).find {|at| woff[at, 4] == tag }
          at, length = woff[entry + 4, 8].unpack('NN')
          woff.setbyte(at + length - 1, woff.getbyte(at + length - 1) ^ 1)
        }.b
      }
      expect(statuses(%w[ZZZZ DSIG GSUB vmtx].to_h {|tag| [tag, damaged.call(tag)] })).to eq('ZZZZ' => 'loaded', 'DSIG' => 'loaded', 'GSUB' => 'error', 'vmtx' => 'error')
    end

    it 'is refused for an OS/2 table by the fields of its version' do
      os2   = tables['OS/2'].ljust(96, "\0").b
      sized = ->(version, length) { sfnt_of(tables.merge('OS/2' => patched(os2, 0, [version].pack('n'))[0, length])) }
      expect(statuses(
        'version 1 of 77' => sized.call(1, 77),
        'version 1 of 78' => sized.call(1, 78),
        'version 1 of 83' => sized.call(1, 83),
        'version 2 of 95' => sized.call(2, 95)
      )).to eq('version 1 of 77' => 'error', 'version 1 of 78' => 'loaded', 'version 1 of 83' => 'loaded', 'version 2 of 95' => 'loaded')
    end

    it 'is refused for a collection of no font' do
      size       = 12 + 4
      moved      = AHEM.b.tap {|font| font[4, 2].unpack1('n').times {|i| font[12 + 16 * i + 8, 4] = long(font[12 + 16 * i + 8, 4].unpack1('N') + size) } }
      collection = ->(count) { ('ttcf'.b + long(0x10000) + long(count) + long(size) + moved).b }
      expect(statuses('one' => collection.call(1), 'none' => collection.call(0))).to eq('one' => 'loaded', 'none' => 'error')
    end

    describe 'of CFF outlines' do
      let(:glyphs) { tables['maxp'][4, 2].unpack1('n') }

      def index(objects)
        return "\0\0".b if objects.empty?

        ends = objects.reduce([1]) {|offsets, object| [*offsets, offsets.last + object.bytesize] }
        ([objects.size, 4].pack('nC') + ends.pack('N*') + objects.join).b
      end
      # An operator with its operands, integers by themselves and real numbers as they are encoded.
      def entry(operator, *operands) = (operands.map {|n| n.is_a?(Integer) ? [29, n].pack('CN') : n }.join + operator).b
      let(:one) { "\x1E\x1F".b }

      # Ahem's tables with a CFF one of blank glyphs for its outlines, its Top DICT having the entries `top` too, and `repeated`
      # those operators twice.
      def cff_of(top: '', private: '', repeated: [], names: nil, outlines: ["\x0E"] * glyphs)
        names  ||= [0, *1...glyphs].pack('Cn*')
        start    = [1, 0, 4, 4].pack('C4') + index(['Blank'])
        rest     = index([]) * 2
        entries  = ->(at) {
          offsets = {"\x0F" => [at], "\x11" => [at + names.bytesize], "\x12" => [private.bytesize, at + names.bytesize + index(outlines).bytesize]}
          index([top + [*offsets.keys, *repeated].map {|operator| entry(operator, *offsets[operator]) }.join])
        }
        (start + entries.call(start.bytesize + entries.call(0).bytesize + rest.bytesize) + rest + names + index(outlines) + private).b
      end
      def cff_statuses(cffs) = statuses(cffs.transform_values {|cff| sfnt_of(tables.except('glyf', 'loca').merge('CFF ' => cff)) })

      it 'is refused for a real number only where a DICT needs an integer' do
        expect(cff_statuses(
          'whole'         => cff_of,
          'LanguageGroup' => cff_of(private: entry("\x0C\x11", one)),
          'random seed'   => cff_of(private: entry("\x0C\x13", one)),
          'UniqueID'      => cff_of(top: entry("\x0D", one)),
          'PaintType'     => cff_of(top: entry("\x0C\x05", one)),
          'ForceBold'     => cff_of(private: entry("\x0C\x0E", one)),
          'isFixedPitch'  => cff_of(top: entry("\x0C\x01", one)),
          'Weight'        => cff_of(top: entry("\x04", one))
        )).to eq(
          'whole' => 'loaded', 'LanguageGroup' => 'loaded', 'random seed' => 'loaded', 'UniqueID' => 'loaded', 'PaintType' => 'loaded',
          'ForceBold' => 'error', 'isFixedPitch' => 'error', 'Weight' => 'error'
        )
      end

      it 'is refused for a DICT that has a table twice, or one that is not there' do
        expect(cff_statuses(
          'Private twice'     => cff_of(repeated: ["\x12"]),
          'CharStrings twice' => cff_of(repeated: ["\x11"]),
          'charset twice'     => cff_of(repeated: ["\x0F"]),
          'Encoding past it'  => cff_of(top: entry("\x10", 1 << 20)),
          'Type 1 outlines'   => cff_of(top: entry("\x0C\x06", 1)),
          'unknown name'      => cff_of(names: [0, *[391] * (glyphs - 1)].pack('Cn*')),
          'empty outline'     => cff_of(outlines: [*["\x0E"] * (glyphs - 1), ''])
        )).to eq(
          'Private twice' => 'loaded', 'CharStrings twice' => 'error', 'charset twice' => 'error', 'Encoding past it' => 'error',
          'Type 1 outlines' => 'error', 'unknown name' => 'error', 'empty outline' => 'error'
        )
      end

      it 'is refused for them where it has TrueType outlines too' do
        expect(statuses(
          'both'    => sfnt_of(tables.merge('CFF ' => cff_of)),
          'damaged' => sfnt_of(tables.merge('CFF ' => cff_of[0...-8].b))
        )).to eq('both' => 'loaded', 'damaged' => 'error')
      end
    end

    it 'has a face go on to its next source' do
      damaged = sfnt_of(tables.except('name'))
      s = simulated_session(->(env) {
        case env['PATH_INFO']
        when '/damaged.ttf' then [200, {'content-type' => 'font/ttf'}, [damaged]]
        when '/ahem.ttf'    then [200, {'content-type' => 'font/ttf'}, [AHEM]]
        else                     [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><span id="t" style="font: 20px A">abcd</span>']]
        end
      })
      s.visit '/'
      s.execute_script(<<~JS)
        document.head.insertAdjacentHTML('beforeend', '<style>@font-face { font-family: A; src: url(/damaged.ttf), url(/ahem.ttf) }</style>');
      JS
      expect(s.evaluate_async_script(<<~JS)).to eq(['loaded', 80, 'NetworkError'])
        const done = arguments[0];
        (async () => {
          t.offsetWidth;
          await document.fonts.ready;
          const alone = await new FontFace('B', 'url(/damaged.ttf)').load().catch((e) => e.name);
          return [[...document.fonts][0].status, t.offsetWidth, alone];
        })().then(done);
      JS
    end
  end

  # ── metric descriptors reach layout ──
  it 'drives the line box height from the metric override descriptors' do
    s = session
    s.execute_script("var o = document.createElement('div'); o.id = 'o'; o.style.cssText = 'font: 20px Overridden'; o.textContent = 'X'; document.body.appendChild(o);")
    expect(s.evaluate_script("document.getElementById('o').getBoundingClientRect().height")).to eq(60)   # ascent+descent+gap = 3em at 20px
    expect(width(s, 't')).to eq(80)                                          # the same face without overrides measures 1em/glyph
  end

  it 'scales the advances by size-adjust' do
    s = session
    s.execute_script("var d = document.createElement('span'); d.id = 'd'; d.style.cssText = 'font: 20px Doubled'; d.textContent = 'XX'; document.body.appendChild(d); var p = document.createElement('span'); p.id = 'p'; p.style.cssText = 'font: 20px MyAhem'; p.textContent = 'XX'; document.body.appendChild(p);")
    dw = s.evaluate_script("document.getElementById('d').getBoundingClientRect().width")
    pw = s.evaluate_script("document.getElementById('p').getBoundingClientRect().width")
    expect(dw).to eq(2 * pw)                                                  # size-adjust: 200% doubles the run width
  end

  it 'scales a metric override by size-adjust' do
    # The fallback-matching recipe sets size-adjust AND the overrides together, so size-adjust
    # scales the RESOLVED metric: a 100% ascent override under size-adjust: 200% is 2em, not 1em.
    # Chrome (Ahem, 20px): 100% * 200% ascent + intrinsic 0.2 * 200% descent = 40 + 8 = 48px.
    s = session
    s.execute_script("var c = document.createElement('div'); c.id = 'c'; c.style.cssText = 'font: 20px Combined'; c.textContent = 'X'; document.body.appendChild(c);")
    expect(s.evaluate_script("document.getElementById('c').getBoundingClientRect().height")).to eq(48)
  end

  it 'selects a face per character by unicode-range' do
    # The stack is a size-adjust:200% face scoped to U+41-5A (uppercase) over a universal family.
    # In "AbCd" the A and C double (40px each at 20px), the lowercase fall through to `ScopedBase`
    # (20px) — a run split across faces, as Chrome renders the size-adjust reftest.
    s = session
    s.execute_script("var e = document.createElement('div'); e.id = 'sc'; e.style.cssText = 'display: inline-block; font: 20px Scoped, ScopedBase'; e.textContent = 'AbCd'; document.body.appendChild(e);")
    expect(s.evaluate_script("document.getElementById('sc').getBoundingClientRect().width")).to eq(120)   # 40 + 20 + 40 + 20
  end

  it 'sends a character outside every range to the system font, not the restricted face' do
    # `Scoped` alone covers only U+41-5A. Its uppercase glyphs double (size-adjust: 200%), but a
    # lowercase letter no face covers must fall to the system font — NOT be measured through the
    # scoped face's doubled table (a Chrome-faithful last resort, so size-adjust can't leak out).
    s = session
    s.execute_script("var mk = function (t) { var e = document.createElement('span'); e.style.cssText = 'display: inline-block; font: 20px Scoped'; e.textContent = t; document.body.appendChild(e); return e.getBoundingClientRect().width; }; window.__wUp = mk('AB'); window.__wMix = mk('Ab');")
    expect(s.evaluate_script('window.__wUp')).to eq(80)                     # A and B both covered → 40 + 40
    expect(s.evaluate_script('window.__wMix')).to be < 80                   # b uncovered → system font, not the doubled face
  end

  it 'grows the line box to a taller non-primary face' do
    # Stack `Low, Scoped`: the lowercase `a` takes `Low` (the 20px primary), the uppercase `B` the
    # A–Z-scoped size-adjust:200% `Scoped` (40px) — which is NOT the primary. The line box must
    # still grow to the 40px face, as Chrome raises a line for its tallest glyph.
    s = session
    s.execute_script("var e = document.createElement('div'); e.id = 'np'; e.style.cssText = 'display: inline-block; font: 20px Low, Scoped'; e.textContent = 'aB'; document.body.appendChild(e);")
    r = s.evaluate_script("(() => { var b = document.getElementById('np').getBoundingClientRect(); return [b.width, b.height] })()")
    expect(r).to eq([60, 40])                                              # a(20) + B(40) wide; line box 40 tall
  end

  it 'fits both the deepest ascent and the deepest descent when they come from different faces' do
    # Two scoped faces with ASYMMETRIC overrides: `A` is all ascent (2em up, 0 down) for U+41, `B`
    # all descent (0 up, 3em down) for U+42. In "AB" the line must fit A's 40px ascent AND B's 60px
    # descent — 100px — not collapse to one face's box (folding a combined height would clip B).
    doc = <<~HTML
      <!DOCTYPE html><html><head><style>
        body { margin: 0 }
        @font-face { font-family: AscOnly;  src: url(/ahem.ttf); ascent-override: 200%; descent-override: 0%;   unicode-range: U+41 }
        @font-face { font-family: DescOnly; src: url(/ahem.ttf); ascent-override: 0%;   descent-override: 300%; unicode-range: U+42 }
      </style></head><body><div id="ab" style="display: inline-block; font: 20px AscOnly, DescOnly">AB</div></body></html>
    HTML
    a = ->(env) { env['PATH_INFO'] == '/ahem.ttf' ? [200, {'content-type' => 'font/ttf'}, [AHEM]] : [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    expect(s.evaluate_script("document.getElementById('ab').getBoundingClientRect().height")).to eq(100)
  end

  it 'errors a local()-only face whose font is not installed' do
    # A `local(<name>)` source with no `url()` fallback: when nothing is installed under that name
    # the face fails (Chrome rejects `loaded` with NetworkError). The `font-face-reject` WPT test
    # covers the rendering-update trigger; here `document.fonts` is what drives the resolution.
    doc = <<~HTML
      <!DOCTYPE html><html><body>
        <div style="font-family: NoSuchLocal">a</div>
        <script>
          var f = new FontFace('NoSuchLocal', 'local("nonexistent-9a1a9f78-c8d4-11e9-af16")');
          document.fonts.add(f);
          f.loaded.then(function () { window.__r = 'loaded'; }, function (e) { window.__r = 'rejected:' + e.name; });
        </script>
      </body></html>
    HTML
    a = ->(env) { [200, {'content-type' => 'text/html'}, [doc]] }
    s = simulated_session(a)
    s.visit 'http://www.example.com/'
    expect(poll_until { s.evaluate_script("Array.from(document.fonts)[0].status") == 'error' }).to be true
    expect(s.evaluate_script('window.__r')).to eq('rejected:NetworkError')
  end

  # ── descriptors ──
  it 'validates a FontFace override / size-adjust descriptor on set and in the constructor' do
    s = session
    out = s.evaluate_script(<<~JS)
      (function () {
        var r = {};
        var f = new FontFace('D', 'url(/ahem.ttf)', { ascentOverride: '90%', sizeAdjust: '150%' });
        r.round = [f.ascentOverride, f.descentOverride, f.sizeAdjust, f.lineGapOverride];
        r.defaults = (function () { var g = new FontFace('E', 'url(/ahem.ttf)'); return [g.ascentOverride, g.sizeAdjust, g.display]; })();
        r.setThrows = ['10px', '-5%', 'x'].map(function (v) { try { f.ascentOverride = v; return 'ok'; } catch (e) { return e.name; } });
        f.ascentOverride = '25%'; r.setOk = f.ascentOverride;
        return r;
      })()
    JS
    expect(out['round']).to eq(['90%', 'normal', '150%', 'normal'])
    expect(out['defaults']).to eq(['normal', '100%', 'auto'])
    expect(out['setThrows']).to eq(%w[SyntaxError SyntaxError SyntaxError])
    expect(out['setOk']).to eq('25%')
  end

  it 'normalizes a descriptor value and accepts calc()' do
    s = session
    out = s.evaluate_script(<<~JS)
      (function () {
        var f = new FontFace('N', 'url(/ahem.ttf)');
        var norm = ['  90% ', '+50%', '.5%', '-0%', 'NORMAL', '50.0%'].map(function (v) { f.ascentOverride = v; return f.ascentOverride; });
        f.sizeAdjust = 'calc(50%)'; f.display = 'BLOCK';
        return { norm: norm, calc: f.sizeAdjust, display: f.display, keys: Object.keys(f), json: JSON.stringify(f) };
      })()
    JS
    expect(out['norm']).to eq(['90%', '50%', '0.5%', '0%', 'normal', '50%'])
    expect(out['calc']).to eq('calc(50%)')
    expect(out['display']).to eq('block')
    expect(out['keys']).to eq([])                                             # no internal slots leak
    expect(out['json']).to eq('{}')
  end

  # A face errored at construction, added to the set all the same, lays nothing out: the text takes the fallback (Chrome:
  # 60px of `xxxxx` at 20px where Ahem would make it 100).
  it 'lays no text out with an errored face' do
    s = session
    s.execute_script(<<~JS)
      document.body.innerHTML = '<span id=e style="font: 20px Bad, monospace">xxxxx</span><span id=g style="font: 20px Good, monospace">xxxxx</span>';
      document.fonts.add(new FontFace('Bad', 'url(/ahem.ttf)', { ascentOverride: 'bad' }));
      const good = new FontFace('Good', 'url(/ahem.ttf)');
      document.fonts.add(good);
      good.load();
    JS
    Timeout.timeout(5) { sleep 0.05 until s.evaluate_script("document.getElementById('g').getBoundingClientRect().width") == 100 }
    expect(s.evaluate_script("document.getElementById('e').getBoundingClientRect().width")).not_to eq(100)
  end

  it 'errors a face built with an invalid descriptor at construction, rejecting loaded without load()' do
    s = session
    # Errored synchronously: status 'error' at once, the bad value's attribute the empty string — CSS Font Loading's
    # constructor "set font face's corresponding attributes to the empty string" (Chrome keeps the default) — and
    # `loaded` already rejected whether or not `load()` is called.
    s.execute_script("window.__r = []; window.__st = null; window.__av = null; var f = new FontFace('Bad', 'url(/ahem.ttf)', { ascentOverride: '-50%' }); __st = f.status; __av = f.ascentOverride; f.loaded.then(function () { __r.push('ok'); }, function (e) { __r.push(e.name); });")
    expect(s.evaluate_script('window.__st')).to eq('error')
    expect(s.evaluate_script('window.__av')).to eq('')                        # the invalid value is discarded
    Timeout.timeout(5) { sleep 0.05 until s.evaluate_script('window.__r.length >= 1') }
    expect(s.evaluate_script('window.__r')).to eq(['SyntaxError'])            # loaded rejected, no load() call
  end

  # ── the worker scope ──
  it 'exposes self.fonts in a worker and rejects a css-wide keyword as a DOMException' do
    s = session
    # The worker checks `instanceof DOMException` itself and reports a string.
    s.execute_script(<<~JS)
      window.__w = [];
      var blob = new Blob(["self.postMessage(typeof self.fonts); self.fonts.load('inherit').then(function () { self.postMessage('ok'); }, function (e) { self.postMessage((e instanceof DOMException ? 'DOMException:' : typeof e + ':') + (e && e.name)); });"]);
      var w = new Worker(URL.createObjectURL(blob));
      w.onmessage = function (m) { __w.push(m.data); };
    JS
    Timeout.timeout(5) { sleep 0.05 until s.evaluate_script('window.__w.length >= 2') }
    expect(s.evaluate_script('window.__w')).to eq(['object', 'DOMException:SyntaxError'])
  end

  it 'loads a face on demand inside a worker' do
    s = session
    s.execute_script(<<~JS)
      window.__w = null;
      var blob = new Blob(["var f = new FontFace('W', 'url(/ahem.ttf)'); self.fonts.add(f); f.load().then(function (x) { self.postMessage('loaded:' + x.status); }, function (e) { self.postMessage('rej:' + e.name); });"]);
      var w = new Worker(URL.createObjectURL(blob));
      w.onmessage = function (m) { __w = m.data; };
    JS
    Timeout.timeout(5) { sleep 0.05 until s.evaluate_script('window.__w') }
    expect(s.evaluate_script('window.__w')).to eq('loaded:loaded')            # the fetch settles the face
  end

  it 'clones a DOMException a worker posts back as a real DOMException' do
    s = session
    s.execute_script(<<~JS)
      window.__d = null;
      var blob = new Blob(["self.postMessage(new DOMException('boom', 'DataCloneError'));"]);
      var w = new Worker(URL.createObjectURL(blob));
      w.onmessage = function (m) { __d = [m.data instanceof DOMException, m.data.name, m.data.message]; };
    JS
    Timeout.timeout(5) { sleep 0.05 until s.evaluate_script('window.__d') }
    expect(s.evaluate_script('window.__d')).to eq([true, 'DataCloneError', 'boom'])
  end

  it 'clones an Error subtype a worker posts back, by its name, with stack and cause' do
    s = session
    s.execute_script(<<~JS)
      window.__e = null;
      var blob = new Blob(["var e = new TypeError('t'); e.stack = 'SX'; e.cause = {c: 1}; self.postMessage(e); var r = new Error('x'); r.name = 'RangeError'; self.postMessage(r);"]);
      var w = new Worker(URL.createObjectURL(blob));
      window.__all = [];
      w.onmessage = function (m) { __all.push([m.data instanceof TypeError, m.data.constructor.name, m.data.stack, m.data.cause && m.data.cause.c]); };
    JS
    Timeout.timeout(5) { sleep 0.05 until s.evaluate_script('window.__all.length >= 2') }
    all = s.evaluate_script('window.__all')
    expect(all[0]).to eq([true, 'TypeError', 'SX', 1])                        # subtype by name, stack + cause kept
    expect(all[1][1]).to eq('RangeError')                                     # a standard .name selects the subtype
  end

  it 'picks up an @font-face a later stylesheet declares' do
    s = session
    s.execute_script("var st = document.createElement('style'); st.textContent = '@font-face { font-family: Later; src: url(/ahem.ttf); }'; document.head.appendChild(st); var el = document.createElement('span'); el.id = 'later'; el.style.fontFamily = 'Later'; el.textContent = 'ab'; document.body.appendChild(el);")
    expect(width(s, 'later')).to eq(40)
  end

  # css-fonts-4 §4.3.1: "If parsing a component value results in a parsing error or its format or tech are unsupported, do not add
  # it to the list of supported sources." Chrome 159 and Firefox 162 (2026-12-28) both make these requests.
  it 'requests the first source of a format and a technology there is' do
    first = [
      'format(woff2) tech(variations)', 'format("woff2") tech(variations)', 'tech(variations)', 'tech(variations, palettes)', 'tech(color-colrv1)',
      'tech(features-opentype)', 'format("woff2-variations")', 'format("WOFF2")', 'format("truetype-variations")', 'format(opentype)', ''
    ]
    second = [
      'tech(incremental)', 'tech(variations, incremental)', 'format("nothing")', 'format("font/woff2")', 'format("")', 'format("svg-variations")',
      'format("woff2 supports variations")', 'format(svg)', 'format("embedded-opentype")'
    ]
    hints    = first + second
    requests = Queue.new
    faces    = hints.each_with_index.map {|hint, i| "@font-face { font-family: F#{i}; src: url(/a#{i}.woff2) #{hint}, url(/b#{i}.woff2) }" }
    spans    = hints.each_index.map {|i| %(<span id="s#{i}" style="font-family: F#{i}">abcd</span>) }
    page     = "<!DOCTYPE html><style>body { font: 20px monospace } #{faces.join}</style>#{spans.join('<br>')}"
    s        = simulated_session(->(env) {
      next [200, {'content-type' => 'text/html'}, [page]] unless env['PATH_INFO'].end_with?('.woff2')

      requests << env['PATH_INFO']
      [200, {'content-type' => 'font/woff2'}, [AHEM_WOFF2]]
    })
    s.visit '/'
    poll_until { hints.each_index.all? {|i| width(s, "s#{i}") == 80 } }
    # (…a face of the rule's in `document.fonts`, and one a script makes, by the same)
    s.evaluate_async_script('const done = arguments[0]; Promise.all([...document.fonts].map(face => face.load())).then(() => done(1))')
    expect(Array.new(requests.size) { requests.pop }).to match_array(first.each_index.map {|i| "/a#{i}.woff2" } + second.each_index.map {|i| "/b#{first.size + i}.woff2" })
    s.evaluate_async_script(<<~JS)
      const done = arguments[0], face = (hint, i) => new FontFace('X', `url(/x${i}.woff2) ${hint}, url(/y${i}.woff2)`).load();
      Promise.all([face('tech(variations)', 0), face('tech(incremental)', 1)]).then(() => done(1));
    JS
    expect(Array.new(requests.size) { requests.pop }).to contain_exactly('/x0.woff2', '/y1.woff2')
  end
end
