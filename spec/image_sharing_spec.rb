# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# One image of a document's, whoever asks for it: an image CSS names and an image element's of one URL are one request and one
# Resource Timing entry, whatever the response's caching says; a CORS one is another than a no-cors one, whose response a
# cacheable one takes; and a document of the same origin has a fresh image another has loaded at once. Chrome 159 and Firefox
# 162 alike, but where noted (2026-12-28).
RSpec.describe 'an image several ask for' do
  png = File.binread(File.join(__dir__, 'wpt/images/green-1x1.png'))

  let(:requests) { [] }
  let(:caching) { 'no-store' }
  let(:body) { '' }
  let(:framed) { '<!doctype html><meta charset=utf-8><body><img src=/a.png>' }
  let(:session) {
    simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/a.png'
        requests << '/a.png'
        sleep 0.05
        [200, {'content-type' => 'image/png', 'cache-control' => caching}, [png]]
      when '/late.png'
        requests << '/late.png'
        sleep 0.3
        [200, {'content-type' => 'image/png', 'cache-control' => caching}, [png]]
      when '/' then [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
      when '/sw.js'
        js = "onfetch = (e) => { if (e.request.url.endsWith('a.png')) e.respondWith(fetch('/big.png')) }"
        [200, {'content-type' => 'text/javascript', 'service-worker-allowed' => '/'}, [js]]
      when '/big.png'     then [200, {'content-type' => 'image/svg+xml'}, ["<svg xmlns='http://www.w3.org/2000/svg' width='7' height='7'/>"]]
      when '/blank'       then [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8>']]
      when '/refused'     then [200, {'content-type' => 'text/html', 'content-security-policy' => "img-src 'none'"}, [framed]]
      else [200, {'content-type' => 'text/html'}, [framed]]
      end
    })
  }

  def step = session.evaluate_async_script('setTimeout(arguments[0], 300)')
  def entries = session.evaluate_script("performance.getEntriesByType('resource').filter((e) => e.name.endsWith('.png')).map((e) => e.initiatorType)")

  {'no-store' => 'no-store', 'cacheable' => 'max-age=600'}.each do |name, value|
    context "that is #{name}" do
      let(:caching) { value }

      box = '<div style="width: 9px; height: 9px; background: url(/a.png)"></div>'
      {'before' => "#{box}<img src=/a.png>", 'after' => "<img src=/a.png>#{box}"}.each do |place, html|
        context "of a background #{place} an <img>" do
          let(:body) { html }

          it 'is one request' do
            session.visit '/'
            step
            expect(requests.size).to eq(1)
            expect(entries).to eq(%w[img])
          end
        end
      end

      context 'of a background' do
        let(:body) { box }

        it 'is there at once for an image made later' do
          session.visit '/'
          step
          state = session.evaluate_script("(() => { window.i = new Image(); i.src = '/a.png'; return [i.complete, i.naturalWidth] })()")
          expect(state).to eq([true, 1])
          expect(requests.size).to eq(1)
          expect(entries).to eq(%w[css])
        end
      end

      it 'is there for a background given later' do
        session.visit '/'
        session.execute_script("window.i = new Image(); i.src = '/a.png'")
        step
        session.execute_script("document.body.style.background = 'url(/a.png)'")
        step
        expect(requests.size).to eq(1)
        expect(entries).to eq(%w[img])
      end

      it 'goes on for a background whose <img> lost its source, the entry the <img>\'s' do
        session.visit '/'
        session.execute_script("window.i = new Image(); i.src = '/a.png'; document.body.style.background = 'url(/a.png)'; requestAnimationFrame(() => setTimeout(() => i.removeAttribute('src')))")
        step
        expect(entries).to eq(%w[img])
        expect(requests.size).to eq(1)
      end

      it 'has an entry for its CORS request and one for the other' do
        session.visit '/'
        session.execute_script("window.i = new Image(); i.src = '/a.png'; window.j = new Image(); j.crossOrigin = ''; j.src = '/a.png'")
        step
        expect(entries).to eq(%w[img img])
        expect(requests.size).to eq(name == 'cacheable' ? 1 : 2)
      end
    end
  end

  context 'in a page and its frame' do
    let(:caching) { 'max-age=600' }
    let(:body) { '<img src=/a.png><iframe src=/frame></iframe>' }

    it 'is one request where it is cacheable' do
      session.visit '/'
      step
      expect(requests.size).to eq(1)
      expect(session.evaluate_script('frames[0].document.images[0].naturalWidth')).to eq(1)
    end
  end

  made = "(() => { const i = frames[0].document.createElement('img'); i.src = '/a.png'; return [i.complete, i.naturalWidth] })()"
  {'max-age=600' => [true, 1], 'no-store' => [false, 0]}.each do |value, state|
    context "loaded by the page, #{value}" do
      let(:caching) { value }
      let(:body) { '<img src=/a.png><iframe></iframe>' }

      it "is #{state} in its frame at once" do
        session.visit '/'
        step
        expect(session.evaluate_script(made)).to eq(state)
      end
    end
  end

  # …and in the next page of its origin while it is fresh, a pop-up's or a frame's too — in no page after a session's `reset!`.
  describe 'loaded by a page since gone' do
    let(:body) { '<img src=/a.png>' }
    asked = ->(window) { "(() => { const i = new #{window}.Image(); i.src = '/a.png'; return [i.complete, i.naturalWidth] })()" }

    before do
      session.visit '/'
      step
      session.visit '/blank'
    end

    context 'cacheable' do
      let(:caching) { 'max-age=600' }

      it 'is there at once in the next' do
        expect(session.evaluate_script(asked.call('window'))).to eq([true, 1])
        session.execute_script("window.w = open('about:blank')")
        expect(session.evaluate_script(asked.call('w'))).to eq([true, 1])
        expect(requests.size).to eq(1)
      end

      it 'is asked for anew with CORS, and after a reset' do
        cors = "(() => { const i = new Image(); i.crossOrigin = ''; i.src = '/a.png'; return i.complete })()"
        expect(session.evaluate_script(cors)).to be(false)
        session.reset!
        session.visit '/blank'
        expect(session.evaluate_script(asked.call('window'))).to eq([false, 0])
      end
    end

    it 'is asked for anew where it may not be kept' do
      expect(session.evaluate_script(asked.call('window'))).to eq([false, 0])
    end

    context 'fresh for a second' do
      let(:caching) { 'max-age=1' }

      it 'is asked for anew once it is stale' do
        sleep 1.1
        expect(session.evaluate_script(asked.call('window'))).to eq([false, 0])
      end
    end
  end

  # …but none a document's Content Security Policy refuses, whoever has it, nor one whose service worker is to be asked.
  describe 'refused by a policy' do
    let(:body) { '<img src=/a.png>' }
    let(:caching) { 'max-age=600' }
    policy = "document.head.append(Object.assign(document.createElement('meta'), {httpEquiv: 'Content-Security-Policy', content: \"img-src 'none'\"}));"

    it 'is broken in a frame, though the page has it' do
      session.visit '/'
      session.execute_script("document.body.append(Object.assign(document.createElement('iframe'), {src: '/refused'}))")
      step
      expect(session.evaluate_script('[frames[0].document.images[0].complete, frames[0].document.images[0].naturalWidth]')).to eq([true, 0])
    end

    {
      'a background'       => "document.body.style.background = 'url(/a.png)'",
      'another <img>'      => "window.i = new Image(); i.src = '/a.png'",
      'a background first' => "window.i = new Image(); i.src = '/a.png'"
    }.each do |name, js|
      context name do
        let(:body) { name == 'a background first' ? '<body style="background: url(/a.png)">' : '<img src=/a.png>' }

        it 'is a violation' do
          session.visit '/'
          session.execute_script("window.seen = []; document.addEventListener('securitypolicyviolation', (e) => seen.push(e.effectiveDirective)); #{policy} #{js}")
          step
          expect(session.evaluate_script('seen')).to eq(%w[img-src])
        end
      end
    end
  end

  # …a report-only one's violation told, and the image shown.
  {
    'an <img>, for a background' => ['<img src=/a.png>', "document.body.style.background = 'url(/a.png)'"],
    'a background, for an <img>' => ['<body style="background: url(/a.png)">', "window.i = new Image(); i.src = '/a.png'"]
  }.each do |name, (html, js)|
    it "is reported of #{name}" do
      reporting = simulated_session(lambda {|env|
        if env['PATH_INFO'] == '/a.png'
          requests << '/a.png'
          next [200, {'content-type' => 'image/png'}, [png]]
        end

        listener = "<script>window.seen = 0; document.addEventListener('securitypolicyviolation', () => seen++)</script>"
        [200, {'content-type' => 'text/html', 'content-security-policy-report-only' => "img-src 'none'"}, ["<!doctype html><meta charset=utf-8>#{listener}#{html}"]]
      })
      reporting.visit '/'
      wait = 'setTimeout(arguments[0], 300)'
      reporting.evaluate_async_script(wait)
      before = reporting.evaluate_script('seen')
      reporting.execute_script(js)
      reporting.evaluate_async_script(wait)
      expect([before, reporting.evaluate_script('seen'), requests.size]).to eq([1, 2, 1])
    end
  end

  context "in a service worker's frame" do
    let(:body) { '<img src=/a.png>' }
    let(:caching) { 'max-age=600' }

    it "is its worker's" do
      session.visit '/'
      session.evaluate_async_script(<<~JS)
        const done = arguments[0];
        navigator.serviceWorker.register('/sw.js', {scope: '/in/'}).then((r) => {
          const w = r.installing || r.waiting || r.active;
          const framed = () => { document.body.append(Object.assign(document.createElement('iframe'), {src: '/in/f', onload: done})) };
          w.state === 'activated' ? framed() : w.addEventListener('statechange', () => { if (w.state === 'activated') framed() });
        });
      JS
      step
      expect(session.evaluate_script('frames[0].document.images[0].naturalWidth')).to eq(7)
    end
  end

  it "is asked for again by another document once it isn't fresh" do
    stale = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body><img src=/a.png><iframe></iframe>']] unless env['PATH_INFO'] == '/a.png'

      requests << '/a.png'
      [200, {'content-type' => 'image/png', 'cache-control' => 'max-age=1'}, [png]]
    })
    stale.visit '/'
    sleep 1.1
    expect(stale.evaluate_script(made)).to eq([false, 0])
    stale.evaluate_async_script('setTimeout(arguments[0], 300)')
    expect(requests.size).to eq(2)
  end

  # A request behind another of the URL waits for it, and then its own server — but behind none given up. (…counted in half
  # seconds: the clock runs by the time the server really takes, a loaded machine's scripts and threads in it)
  describe 'under two CORS modes' do
    later = <<~JS
      const t0 = performance.now(), at = (name) => () => { window.landed = {...window.landed, [name]: Math.round((performance.now() - t0) / 500)} };
      const ask = (name, cors) => { const i = new Image(); if (cors) i.crossOrigin = ''; i.onload = at(name); i.src = '/a.png'; return i };
    JS
    let(:session) {
      simulated_session(lambda {|env|
        next [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>']] unless env['PATH_INFO'] == '/a.png'

        requests << '/a.png'
        sleep(requests.size == 1 ? first : 0.5)
        [200, {'content-type' => 'image/png', 'cache-control' => 'no-store'}, [png]]
      })
    }
    let(:first) { 0.5 }

    # (…in waits shorter than a script may take)
    def land = 2.times { session.evaluate_async_script('setTimeout(arguments[0], 750)') }

    it 'comes for one after the other' do
      session.visit '/'
      session.execute_script("#{later} ask('plain'); ask('cors', true)")
      land
      expect(session.evaluate_script('landed')).to eq('plain' => 1, 'cors' => 2)
    end

    context 'the first given up' do
      let(:first) { 2 }

      it 'comes at once' do
        session.visit '/'
        session.execute_script("#{later} const i = ask('plain'); setTimeout(() => { i.removeAttribute('src'); ask('cors', true) }, 100)")
        land
        expect(session.evaluate_script('landed')).to eq('cors' => 1)
      end

      # (…given up as the other waits for it: over then)
      it 'comes at once where it was asked for before that' do
        session.visit '/'
        session.execute_script("#{later} const i = ask('plain'); ask('cors', true); setTimeout(() => i.removeAttribute('src'), 100)")
        land
        expect(session.evaluate_script('landed')).to eq('cors' => 1)
      end

      it 'keeps no wait polling' do
        session.visit '/'
        session.execute_script("#{later} const i = ask('plain'); setTimeout(() => i.removeAttribute('src'), 0)")
        session.evaluate_async_script('setTimeout(arguments[0], 50)')
        began = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        session.has_css?('#never', wait: 3)
        expect(Process.clock_gettime(Process::CLOCK_MONOTONIC) - began).to be < 1
      end
    end
  end

  describe "of a background alone, its <img>'s gone on to another" do
    let(:caching) { 'no-store' }

    # (…of the parse: the page's load waits for it all the same)
    it "holds the page's load" do
      slow = simulated_session(lambda {|env|
        if env['PATH_INFO'] == '/a.png'
          sleep 0.5
          next [200, {'content-type' => 'image/png'}, [png]]
        end

        script = "window.i = new Image(); i.src = '/a.png'; document.body.style.background = 'url(/a.png)'; const t = performance.now();" \
                 "setTimeout(() => i.removeAttribute('src'), 100); onload = () => { window.at = performance.now() - t }"
        [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body><script>#{script}</script>"]]
      })
      slow.visit '/'
      expect(slow.evaluate_script('at')).to be_between(450, 800)
    end

    it "lands where the <img> went into a frame's document, which is gone since" do
      session.visit '/'
      session.execute_script("const i = new Image(); i.src = '/a.png'; document.body.style.background = 'url(/a.png)'; const f = document.createElement('iframe'); document.body.append(f);" \
                             'setTimeout(() => { f.contentDocument.body.append(i); f.remove() }, 40)')
      step
      expect(entries).to eq(%w[img])
    end

    it 'has the entry of the request it was made with' do
      session.visit '/'
      session.execute_script("window.i = new Image(); i.src = '/a.png'; document.body.style.background = 'url(/a.png)'; requestAnimationFrame(() => setTimeout(() => { i.crossOrigin = '' }))")
      step
      expect(entries).to eq(%w[img img])
    end
  end

  context 'lazy' do
    let(:body) { '<div style="height: 9000px"></div><img id=z loading=lazy src=/a.png>' }

    it 'is there for one put off as CSS has loaded it' do
      session.visit '/'
      session.execute_script("document.body.style.background = 'url(/a.png)'")
      step
      expect(session.evaluate_script("(() => { z.loading = 'eager'; return z.complete })()")).to be(true)
      step
      expect(requests.size).to eq(1)
    end
  end

  context 'copied' do
    let(:body) { '<img src=/a.png>' }

    it 'has no data in a document that loads none' do
      session.visit '/'
      step
      states = session.evaluate_script(<<~JS)
        (() => {
          const image = document.images[0], inert = document.implementation.createHTMLDocument('');
          const template = document.createElement('template');
          template.innerHTML = '<img src=/a.png>';
          const of = (i) => [i.complete, i.naturalWidth];
          return [of(inert.importNode(image)), of(template.content.ownerDocument.importNode(image)), of(template.content.firstChild), of(image.cloneNode()), of(document.importNode(image))];
        })()
      JS
      expect(states).to eq([[true, 0], [true, 0], [true, 0], [true, 1], [true, 1]])
    end
  end

  # …one the document has, refused by a policy it was given since: complete at once, with no data, and its `error` later; one it has
  # not, once its update has asked (Chrome 159 and Firefox 162, 2026-12-29).
  it 'is complete, with no data, where a policy refuses one the document has' do
    session.visit '/'
    session.execute_script("window.had = new Image(); had.src = '/a.png'")
    step
    states = session.evaluate_async_script(<<~JS)
      const done = arguments[0], got = [];
      document.head.insertAdjacentHTML('beforeend', '<meta http-equiv=Content-Security-Policy content="img-src &#39;none&#39;">');
      const one = new Image(), other = new Image(), say = (what) => got.push([what, one.complete, one.naturalWidth, other.complete].join());
      one.onerror = () => say('error');
      one.src = '/a.png';
      other.src = '/b.png';
      say('at once');
      queueMicrotask(() => say('microtask'));
      setTimeout(() => done(got), 200);
    JS
    expect(states).to eq(['at once,true,0,false', 'microtask,true,0,true', 'error,true,0,true'])
  end

  # …a background's, asked for while the page's own tasks go on, and an image element that comes to it as it is under way.
  it "holds no timer of the page's as it is on its way for a background" do
    session.visit '/'
    got = session.evaluate_async_script(<<~JS)
      const done = arguments[0], got = [];
      document.body.style.backgroundImage = 'url(/late.png)';
      setTimeout(() => {
        got.push('timer:' + performance.getEntriesByType('resource').length);
        const i = new Image();
        i.onload = () => { got.push('load'); done([got, performance.getEntriesByType('resource').map((e) => e.initiatorType)]); };
        i.src = '/late.png';
      }, 100);
    JS
    expect(got).to eq([%w[timer:0 load], %w[css]])
    expect(requests).to eq(%w[/late.png])
  end

  # …its fetch gone with the document.
  it 'is complete, with no data, in a frame removed as it came' do
    session.visit '/'
    session.execute_script(<<~JS)
      const frame = document.body.appendChild(document.createElement('iframe'));
      window.i = frame.contentDocument.createElement('img');
      i.src = '/a.png';
      frame.contentDocument.body.append(i);
      setTimeout(() => frame.remove(), 10);
    JS
    step
    expect(session.evaluate_script('[i.complete, i.naturalWidth]')).to eq([true, 0])
  end
end
