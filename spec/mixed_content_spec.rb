# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# What an https page asks of an http host (Mixed Content §4): an image, an audio or a video over https in its place, and
# nothing else at all — an image a `srcset` or a `<picture>` selects among that — as Chrome 159 and Firefox 162 have it
# (2026-12-29). A top-level navigation is none, nor a loopback host's resource, nor what an http loopback page asks for,
# where the text has that page's context prohibit it as an https one's does. (…the two part on how a WebSocket fails: an
# `error`, the text's and Firefox's, where Chrome throws.)
RSpec.describe 'mixed content', :every_host_local do
  gif = ['47494638396101000100800000ffffff00000021f90401000000002c00000000010001000002024401003b'].pack('H*')

  let(:requests) { [] }
  let(:app) {
    lambda {|env|
      requests << "#{env['rack.url_scheme']} #{env['PATH_INFO']}" unless env['PATH_INFO'] == '/'
      headers = {'access-control-allow-origin' => '*', 'cache-control' => 'no-store', **policy(env['PATH_INFO'])}
      case env['PATH_INFO']
      when '/i.gif'   then [200, headers.merge('content-type' => 'image/gif'), [gif]]
      when '/x.js'    then [200, headers.merge('content-type' => 'text/javascript'), ['']]
      when '/x.css'   then [200, headers.merge('content-type' => 'text/css'), ['']]
      when '/sw.js'   then [200, headers.merge('content-type' => 'text/javascript'), [<<~JS]]
        onfetch = (e) => {
          if (e.request.url.endsWith('/x')) e.respondWith(new Response('worker'));
          if (e.request.url === 'https://b.test/by-worker.gif') e.respondWith(fetch('/i.gif'));
          if (e.request.url.endsWith('/to-http.gif')) e.respondWith(Response.redirect('http://b.test/by-worker.gif'));
          if (e.request.url.endsWith('/to-http')) e.respondWith(Response.redirect('http://b.test/x'));
        };
      JS
      when '/to.gif'  then [302, headers.merge('location' => 'http://a.test/i.gif'), []]
      when '/to.html' then [302, headers.merge('location' => 'http://a.test/x.html'), []]
      else [200, headers.merge('content-type' => 'text/html'), ['<!doctype html><meta charset=utf-8><body>x']]
      end
    }
  }
  let(:session) { simulated_session(app) }

  def policy(_path) = {}

  # What `js` tells (`say`) in 300ms of a page at `origin`.
  def told(js, origin = 'https://a.test')
    session.visit "#{origin}/"
    session.evaluate_async_script(<<~JS)
      const done = arguments[0], log = [], say = (what) => log.push(what);
      const heard = (el) => { el.onload = el.onloadedmetadata = () => say('load'); el.onerror = () => say('error'); return el; };
      const make = (name, members) => document.body.appendChild(heard(Object.assign(document.createElement(name), members)));
      #{js};
      setTimeout(() => done(log), 300);
    JS
  end

  {
    'an image'                 => "make('img', {src: 'http://a.test/i.gif'})",
    'a CORS image'             => "make('img', {crossOrigin: '', src: 'http://a.test/i.gif'})",
    'an image button'          => "make('input', {type: 'image', src: 'http://a.test/i.gif'})",
    'a preloaded image'        => "make('link', {rel: 'preload', as: 'image', href: 'http://a.test/i.gif'})",
    'an image redirected to'   => "make('img', {src: 'https://a.test/to.gif'})"
  }.each do |what, js|
    it "asks for #{what} over https" do
      expect(told(js)).to eq(%w[load])
      expect(requests - ['https /to.gif']).to eq(['https /i.gif'])
    end
  end

  it "asks for a background's image and a video over https" do
    told("document.body.style.background = 'url(http://a.test/i.gif)'; make('video', {src: 'http://a.test/v.mp4'})")
    expect(requests).to contain_exactly('https /i.gif', 'https /v.mp4')
  end

  {
    'a srcset image'         => ["make('img', {srcset: 'http://a.test/i.gif'})", %w[error]],
    "a picture's image"      => ["const p = document.createElement('picture'); p.append(heard(Object.assign(new Image(), {src: 'http://a.test/i.gif'}))); document.body.append(p)", %w[error]],
    'a script'               => ["make('script', {src: 'http://a.test/x.js'})", %w[error]],
    'a style sheet'          => ["make('link', {rel: 'stylesheet', href: 'http://a.test/x.css'})", %w[error]],
    'an imported sheet'      => ["make('style', {textContent: '@import \"http://a.test/x.css\";'})", %w[error]],
    'an object'              => ["make('object', {data: 'http://a.test/x.html'})", %w[error]],
    'a fetch'                => ["fetch('http://a.test/x').then(() => say('ok'), (e) => say(e.name))", %w[TypeError]],
    'a no-cors fetch'        => ["fetch('http://a.test/x', {mode: 'no-cors'}).then(() => say('ok'), (e) => say(e.name))", %w[TypeError]],
    'an XMLHttpRequest'      => ["const x = heard(new XMLHttpRequest()); x.open('GET', 'http://a.test/x'); x.send()", %w[error]],
    'an EventSource'         => ["const e = new EventSource('http://a.test/x'); e.onerror = () => say('error' + e.readyState)", %w[error2]],
    'a beacon'               => ["say(navigator.sendBeacon('http://a.test/x', 'b'))", [false]],
    'a frame'                => ["say(make('iframe', {src: 'http://a.test/x.html'}).contentDocument.URL)", %w[about:blank]]
  }.each do |what, (js, log)|
    it "refuses #{what}" do
      expect(told(js)).to eq(log)
      expect(requests).to eq([])
    end
  end

  it "fetches nothing a redirect leads to, nor in a frame of the page's" do
    expect(told("fetch('/to.html').then(() => say('ok'), (e) => say(e.name))")).to eq(%w[TypeError])
    expect(told("const f = make('iframe', {srcdoc: '<p>x</p>'}); f.onload = () => f.contentWindow.fetch('http://a.test/x').then(() => say('ok'), (e) => say(e.name))")).to eq(%w[TypeError])
    expect(requests).to eq(['https /to.html'])
  end

  # (…whoever navigates it, the frame stays at the document it is at)
  {
    'its container, as it is redirected' => ["make('iframe', {src: '/to.html'})", ['https /to.html'], []],
    "the page's script"                  => ["f.onload = () => { say('load'); f.onload = () => say('again'); f.contentWindow.location = 'http://a.test/x.html'; }", ['https /in.html'], %w[load]],
    'a link in it'                       => ["f.onload = () => { say('load'); f.onload = () => say('again'); const a = f.contentDocument.createElement('a'); a.href = 'http://a.test/x.html'; f.contentDocument.body.append(a); a.click(); }", ['https /in.html'], %w[load]],
    "the page's form"                    => ["f.onload = () => { say('load'); f.onload = () => say('again'); document.body.insertAdjacentHTML('beforeend', '<form target=f action=\"http://a.test/x.html\"></form>'); document.forms[0].submit(); }", ['https /in.html'], %w[load]]
  }.each do |by, (js, asked, log)|
    it "refuses a frame navigated by #{by}" do
      js = "const f = make('iframe', {name: 'f', src: '/in.html'}); #{js}" if js.start_with?('f.')
      expect(told(js)).to eq(log)
      expect(requests).to eq(asked)
    end
  end

  # (…and shows an image of an IP address, which §4.1 has none upgraded of: Firefox over https, Chrome as it is)
  it "refuses what a data: worker fetches, and shows an IP address's image" do
    expect(told(<<~JS)).to contain_exactly('TypeError', 'load')
      const w = new Worker("data:text/javascript,fetch('http://a.test/x').then(() => postMessage('ok'), (e) => postMessage(e.name))");
      w.onmessage = (e) => say(e.data);
      make('img', {src: 'http://192.168.7.7/i.gif'});
    JS
    expect(requests).to eq(['https /i.gif'])
  end

  # A page at `origin` its service worker controls from the next on.
  def register(origin)
    session.visit "#{origin}/"
    session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      navigator.serviceWorker.register('/sw.js');
      navigator.serviceWorker.ready.then(() => done(1));
    JS
  end

  it 'asks no service worker for it' do
    register 'https://a.test'
    expect(told("for (const url of ['/x', 'http://a.test/x']) fetch(url).then((r) => r.text()).then(say, (e) => say(e.name))")).to contain_exactly('worker', 'TypeError')
  end

  # (…judged before a service worker is offered it: Fetch's "main fetch", Chrome 159 and Firefox 162)
  it 'asks a service worker for the https image it makes of an http one, and of a redirect to one' do
    register 'https://a.test'
    expect(told("make('img', {src: 'http://b.test/by-worker.gif'})")).to eq(%w[load])
    expect(told("make('img', {src: '/to-http.gif'})")).to eq(%w[load])
    expect(told("fetch('/to-http').then(() => say('ok'), (e) => say(e.name))")).to eq(%w[TypeError])
  end

  # Upgrade Insecure Requests, of an https page's: everything it asks for, its frames' documents too.
  describe 'under upgrade-insecure-requests' do
    let(:upgrading) { %w[/] }

    def policy(path) = upgrading.include?(path) ? {'content-security-policy' => 'upgrade-insecure-requests'} : {}

    it 'asks for all of it over https' do
      expect(told(<<~JS)).to contain_exactly('load', 'load', 'ok')
        make('script', {src: 'http://a.test/x.js'});
        make('iframe', {src: 'http://a.test/x.html'});
        fetch('http://a.test/x').then(() => say('ok'), (e) => say(e.name));
      JS
      expect(requests).to contain_exactly('https /x.js', 'https /x.html', 'https /x')
    end

    # (…whose own document came without the policy)
    it "asks for a frame's over https too" do
      expect(told(<<~JS)).to eq(%w[load load ok])
        const f = make('iframe', {src: '/in.html'});
        f.onload = () => {
          say('load');
          const s = heard(f.contentDocument.createElement('script'));
          s.addEventListener('load', () => f.contentWindow.fetch('http://a.test/x').then(() => say('ok'), (e) => say(e.name)));
          s.src = 'http://a.test/x.js';
          f.contentDocument.body.append(s);
        };
      JS
      expect(requests).to eq(['https /in.html', 'https /x.js', 'https /x'])
    end

    # …and an http page's: but what a loopback host answers, and a link to another origin's page (Chrome 159 and Firefox 162,
    # 2026-12-29).
    it 'asks for all of an http page over https, but of a loopback host' do
      expect(told(<<~JS, 'http://a.test')).to contain_exactly('load', 'load', 'load', 'ok', 'ok')
        make('script', {src: '/x.js'});
        make('img', {src: 'http://b.test/i.gif'});
        make('iframe', {src: '/x.html'});
        fetch('/x').then(() => say('ok'), (e) => say(e.name));
        fetch('http://localhost/loopback').then(() => say('ok'), (e) => say(e.name));
      JS
      expect(requests).to contain_exactly('https /x.js', 'https /i.gif', 'https /x.html', 'https /x', 'http /loopback')
    end

    {
      'a link to its own origin' => ["Object.assign(document.createElement('a'), {href: '/x.html'}).click()", 'https://a.test/x.html'],
      'its location'             => ["location.href = '/x.html'", 'https://a.test/x.html'],
      'a link to another origin' => ["location.href = 'http://b.test/x.html'", 'http://b.test/x.html'],
      'a form to another origin' => ["document.body.append(Object.assign(document.createElement('form'), {id: 'f', action: 'http://b.test/x.html'})); f.submit()", 'https://b.test/x.html?']
    }.each do |what, (js, url)|
      it "navigates an http page by #{what} to #{url}" do
        session.visit 'http://a.test/'
        session.execute_script(js)
        expect(session).to have_current_path(url, url: true)
      end
    end

    it "navigates an https page to its own host's http URL over https" do
      session.visit 'https://a.test/'
      session.execute_script("location.href = 'http://a.test/x.html'")
      expect(session).to have_current_path('https://a.test/x.html', url: true)
    end

    it 'has the entry it makes at the https URL, which a reload and a traversal ask for' do
      session.visit 'http://a.test/'
      session.execute_script("document.body.append(Object.assign(document.createElement('form'), {id: 'f', method: 'post', action: '/x.html'})); f.submit()")
      expect(session).to have_current_path('https://a.test/x.html', url: true)
      session.refresh
      expect(session.current_url).to eq('https://a.test/x.html')
      session.visit 'http://b.test/y.html'
      session.go_back
      expect(session).to have_current_path('https://a.test/x.html', url: true)
      expect(requests.uniq).to eq(['https /x.html', 'http /y.html'])
    end

    it "has a frame's document at the https URL, whose entry keeps its state as it is loaded again" do
      session.visit 'http://a.test/'
      session.execute_script("document.body.insertAdjacentHTML('beforeend', '<iframe name=fr src=\"http://a.test/x.html\"></iframe>')")
      session.within_frame('fr') do
        expect(session.evaluate_script('location.href')).to eq('https://a.test/x.html')
        session.execute_script("history.replaceState('kept', ''); location.reload()")
      end
      session.has_no_css?('absent')
      session.within_frame('fr') { expect(session.evaluate_script('[location.href, history.state]')).to eq(['https://a.test/x.html', 'kept']) }
    end

    # (…where HTML compares the URL as it was written, and pushes: Chrome 159 and Firefox 162, which tell `navigation` of a `push`)
    {
      'the page by a link'             => ['', "make('a', {href: at}).click()"],
      'the page by its location'       => ['', 'location.href = at'],
      'a frame by a link'              => ['f', "make('a', {href: at, target: 'f'}).click()"],
      'a frame by its location'        => ['f', 'frames[0].location.href = at'],
      'a frame by its src'             => ['f', "document.querySelector('iframe').src = at"]
    }.each do |what, (target, js)|
      ['', '#x'].each do |fragment|
        it "replaces the entry of #{what} at https:, gone to over http: again#{' at its fragment' unless fragment.empty?}" do
          at = "http://a.test/x.html#{fragment}"
          if target.empty?
            upgrading << '/x.html'
            session.visit at.sub('http:', 'https:')
          else
            session.visit 'https://a.test/'
            session.execute_script("document.body.insertAdjacentHTML('beforeend', `<iframe name=f src='${arguments[0]}'></iframe>`)", at)
          end
          session.has_no_css?('absent')
          requests.clear
          before = session.evaluate_script('history.length')
          session.execute_script(<<~JS, target, at)
            const [target, at] = arguments;
            const make = (name, members) => document.body.appendChild(Object.assign(document.createElement(name), members));
            (target ? frames[0] : window).navigation.onnavigate = (e) => { sessionStorage.kind = e.navigationType; };
            #{js};
          JS
          session.has_no_css?('absent')
          expect(session.evaluate_script('[history.length, sessionStorage.kind]')).to eq([before, 'push'])
          expect(requests).to eq(['https /x.html'])
        end
      end
    end

    it "gives a service worker's own answer the URL it was offered" do
      register 'http://localhost'
      expect(told("fetch('http://b.test/x').then((r) => say(r.url), (e) => say(e.name))", 'http://localhost')).to eq(['https://b.test/x'])
    end

    it 'offers a service worker what it makes of it' do
      register 'http://localhost'
      expect(told(<<~JS, 'http://localhost')).to contain_exactly('load', 'load')
        make('img', {src: 'http://b.test/by-worker.gif'});
        fetch('http://b.test/by-worker.gif', {mode: 'no-cors'}).then(() => say('load'), (e) => say(e.name));
      JS
      expect(requests).to all(start_with('http '))
    end

    context 'at the default host, which stands for a loopback one' do
      let(:session) { EveryHostLocal.within(nil) { simulated_session(app) } }

      it 'leaves its requests as they are' do
        expect(told("make('script', {src: '/x.js'}); make('img', {src: '/i.gif'})", 'http://www.example.com')).to eq(%w[load load])
        expect(requests).to contain_exactly('http /x.js', 'http /i.gif')
        session.execute_script("location.href = '/x.html'")
        expect(session).to have_current_path('http://www.example.com/x.html', url: true)
      end
    end
  end

  it 'navigates the page, asks a loopback host, and asks as an http page does' do
    expect(told("fetch('http://localhost/x').then(() => say('ok'), (e) => say(e.name))")).to eq(%w[ok])
    expect(told("make('script', {src: 'http://a.test/x.js'})", 'http://127.0.0.1')).to eq(%w[load])
    expect(told("make('iframe', {src: 'http://a.test/x.html'})", 'http://127.0.0.1')).to eq(%w[load])
    session.visit 'https://a.test/'
    session.execute_script("location.href = 'http://a.test/x.html'")
    expect(session).to have_current_path('http://a.test/x.html', url: true)
  end
end
