# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# What a page's elements load beside their document — a video's `poster`, the document an SVG `<use>` references, a prefetch, a preload —
# lands as late as its server took, on an event loop that runs meanwhile, with its events and its Resource Timing entry
# then: Chrome 159 and Firefox 162, 2026-12-29, where noted otherwise. The server's time is counted on the page's clock, none of
# it the test's.
RSpec.describe 'subresources loaded beside the page' do
  include PollUntil

  png    = File.binread(File.join(__dir__, 'wpt/images/green-1x1.png'))
  webm   = File.binread(File.join(__dir__, 'wpt/media/2x2-green.webm'))
  font   = File.binread(File.join(__dir__, 'wpt/fonts/CanvasTest.ttf'))
  sprite = '<svg xmlns="http://www.w3.org/2000/svg"><rect id="x" width="30" height="20"/></svg>'

  # (…each thing the page logs with its time on the document's timeline, the virtual clock's, which no script's real time
  # moves)
  define_method(:page_with) do |markup, requests = []|
    app = lambda {|env|
      path = env['PATH_INFO']
      requests << path unless path == '/'
      sleep 0.2 if path.start_with?('/slow')
      type, body =
        case path
        when '/'       then ['text/html', "<!DOCTYPE html><meta charset=utf-8><script>window.log = []; const at = (what) => log.push([what, document.timeline.currentTime]); addEventListener('load', () => at('page'))</script>#{markup}"]
        when '/frame'  then ['text/html', '<!DOCTYPE html><meta charset=utf-8><p>frame']
        when '/sw.js'  then ['text/javascript', 'oninstall = () => skipWaiting(); onactivate = (e) => e.waitUntil(clients.claim()); onfetch = () => {}']
        when /\.png$/  then ['image/png', png]
        when /\.svg$/  then ['image/svg+xml', sprite]
        when /\.txt$/  then ['text/plain', 'x']
        when /\.vtt$/  then ['text/vtt', "WEBVTT\n"]
        when /\.webm$/ then ['video/webm', webm]
        when /\.js$/   then ['text/javascript', "at('ran')"]
        when '/slow-import.css' then ['text/css', "@import '/slow.css';"]
        when /\.css$/  then ['text/css', 'body { color: rgb(1, 2, 3) }']
        when /\.ttf$/  then ['font/ttf', font]
        else return [404, {'content-type' => 'text/plain', 'cache-control' => 'no-store'}, ['']]
        end
      headers = {'content-type' => type, 'cache-control' => 'no-store'}
      headers['set-cookie'] = 'came=1' if path.end_with?('.txt')
      [200, headers, [body]]
    }
    simulated_session(app).tap {|s| s.visit '/' }
  end

  def names(session) = session.evaluate_script('log.map(([what]) => what)')

  # …until `count` things are logged, and `ms` more of the page's clock past them, for one too many.
  def logged(session, count, ms: 300)
    poll_until { session.evaluate_script('log.length') >= count }
    session.evaluate_async_script("setTimeout(arguments[0], #{ms})")
    names(session)
  end

  def entries(session, name)
    session.evaluate_script("performance.getEntriesByType('resource').filter((e) => e.name.endsWith('#{name}')).map((e) => [e.initiatorType, e.duration >= 150, e.responseStatus])")
  end

  svg_use = lambda {|href|
    <<~JS
      const svg = document.body.appendChild(document.createElementNS('http://www.w3.org/2000/svg', 'svg'));
      const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
      use.onload = () => at('load');
      use.onerror = () => at('error');
      use.setAttribute('href', '#{href}');
      svg.append(use);
    JS
  }
  link = lambda {|attributes|
    <<~JS
      const link = document.createElement('link');
      link.onload = () => at('load');
      link.onerror = () => at('error');
      Object.assign(link, #{attributes});
      document.head.append(link);
    JS
  }

  describe 'a poster' do
    it 'comes as the page goes on' do
      s = page_with('<body>')
      s.execute_script(<<~JS)
        window.video = document.createElement('video');
        video.poster = '/slow.png';
        document.body.append(video);
        at('added');
        setTimeout(() => at('timer ' + video.offsetWidth), 100);
        setTimeout(() => at('later ' + video.offsetWidth), 250);
      JS
      expect(logged(s, 4)).to eq(['page', 'added', 'timer 300', 'later 1'])
      # (…its initiator Chrome's, Firefox's `img`)
      expect(entries(s, '/slow.png')).to eq([['video', true, 200]])
    end

    it 'holds the load of the page that has it' do
      s = page_with("<body><video poster='/slow.png'></video><script>setTimeout(() => at('timer'), 100)</script>")
      expect(logged(s, 2)).to eq(%w[timer page])
    end

    it 'is one request with an image of its URL' do
      requests = []
      s = page_with("<body><img src='/slow.png'><video poster='/slow.png'></video>", requests)
      logged s, 1
      expect(requests).to eq(['/slow.png'])
      expect(entries(s, '/slow.png').size).to eq(1)
    end

    it 'is let go of by stop()' do
      s = page_with('<body>')
      s.execute_script "document.body.appendChild(document.createElement('video')).poster = '/slow.png'; setTimeout(() => { stop(); at('stopped'); }, 50)"
      logged s, 2
      expect(entries(s, '/slow.png')).to eq([['video', false, 0]])
    end
  end

  # (…its `load` and `error` Chrome's, and SVG 2's of an external reference; Firefox fires none)
  describe 'the document a <use> references' do
    it 'comes as the page goes on' do
      s = page_with('<body>')
      s.execute_script "#{svg_use.('/slow.svg#x')} at('added'); setTimeout(() => at('timer ' + use.getBBox().width), 100)"
      expect(logged(s, 4)).to eq(['page', 'added', 'timer 0', 'load'])
      expect(s.evaluate_script("document.querySelector('use').getBBox().width")).to eq(30)
      expect(entries(s, '/slow.svg')).to eq([['other', true, 200]])
    end

    it 'holds the load of the page that has it' do
      s = page_with("<body><svg><use href='/slow.svg#x'/></svg><script>setTimeout(() => at('timer'), 100)</script>")
      expect(logged(s, 2)).to eq(%w[timer page])
    end

    it 'is asked for once, each <use> of it told' do
      requests = []
      s = page_with("<body><svg><use href='/slow.svg#x' onload='at(\"one\")'/><use href='/slow.svg#y' onload='at(\"two\")'/></svg>", requests)
      expect(logged(s, 3)).to eq(%w[one two page])
      expect(requests).to eq(['/slow.svg'])
    end

    it 'is an error where it is missing, or no SVG' do
      %w[/slow-missing.svg-none /slow.txt].each do |href|
        s = page_with('<body>')
        s.execute_script svg_use.("#{href}#x")
        expect(logged(s, 2)).to eq(%w[page error])
      end
    end

    it 'fires nothing at one removed since' do
      s = page_with('<body>')
      s.execute_script "#{svg_use.('/slow.svg#x')} setTimeout(() => { use.remove(); at('removed'); }, 50)"
      expect(logged(s, 2)).to eq(%w[page removed])
    end

    it 'is let go of by stop(), and may be asked for again' do
      requests = []
      s = page_with('<body>', requests)
      s.execute_script "#{svg_use.('/slow.svg#x')} setTimeout(() => { stop(); at('stopped'); }, 50); setTimeout(() => svg.append(use.cloneNode()), 400)"
      expect(logged(s, 3, ms: 800)).to eq(%w[page stopped error])
      expect(entries(s, '/slow.svg')).to eq([['other', false, 0], ['other', true, 200]])
      expect(requests).to eq(['/slow.svg', '/slow.svg'])
    end
  end

  describe 'a prefetch' do
    # HTML: "A user agent must not delay the load event for this link type."
    it 'comes as the page goes on, whose load waits for none' do
      s = page_with("<link rel=prefetch href='/slow.txt' onload='at(\"load\")'><script>setTimeout(() => at('timer'), 100)</script><body>")
      expect(logged(s, 3)).to eq(%w[page timer load])
      expect(entries(s, '/slow.txt')).to eq([['link', true, 200]])
    end

    it 'is an error as stop() lets go of it' do
      s = page_with('<body>')
      s.execute_script "#{link.("{rel: 'prefetch', href: '/slow.txt'}")} setTimeout(() => { stop(); at('stopped'); }, 50)"
      expect(logged(s, 3)).to eq(%w[page stopped error])
      expect(entries(s, '/slow.txt')).to eq([['link', false, 0]])
    end

    it "fires for its link's last URL alone, and nothing at one removed" do
      requests = []
      s = page_with('<body>', requests)
      s.execute_script "#{link.("{rel: 'prefetch', href: '/slow.txt'}")} setTimeout(() => { link.href = '/slow-two.txt'; at('changed'); }, 50)"
      expect(logged(s, 3)).to eq(%w[page changed load])
      expect(requests).to eq(['/slow.txt', '/slow-two.txt'])
      expect(entries(s, '/slow.txt')).to eq([['link', false, 0]])

      s = page_with('<body>')
      s.execute_script "#{link.("{rel: 'prefetch', href: '/slow.txt'}")} setTimeout(() => { link.remove(); at('removed'); }, 50)"
      expect(logged(s, 2)).to eq(%w[page removed])
    end
  end

  # …given up, its entry a network error's, as its link prefetches something else or nothing: no event of its own.
  {
    'whose URL is a faster one now'  => ["link.href = '/quick.txt'", %w[page changed load]],
    'whose link has no URL now'      => ["link.removeAttribute('href')", %w[page changed]],
    'whose link is of no type now'   => ["link.rel = 'author'", %w[page changed]],
    'whose link is a preload now'    => ["link.as = 'fetch'; link.crossOrigin = ''; link.rel = 'preload'; link.href = '/quick.txt'", %w[page changed load]]
  }.each do |which, (change, events)|
    it "is given up, a prefetch #{which}" do
      s = page_with('<body>')
      s.execute_script "#{link.("{rel: 'prefetch', href: '/slow.txt'}")} setTimeout(() => { #{change}; at('changed'); }, 50)"
      expect(logged(s, events.size)).to eq(events)
      expect(entries(s, '/slow.txt')).to eq([['link', false, 0]])
    end
  end

  it 'has an entry of its own, a prefetch asked for again' do
    s = page_with('<body>')
    s.execute_script "#{link.("{rel: 'prefetch', href: '/slow.txt'}")} setTimeout(() => { link.remove(); document.head.append(link); at('moved'); }, 50)"
    expect(logged(s, 3)).to eq(%w[page moved load])
    expect(entries(s, '/slow.txt')).to eq([['link', false, 0], ['link', true, 200]])
  end

  describe "a media element's file" do
    video = "window.video = document.body.appendChild(document.createElement('video')); video.src = '/slow.webm';"

    it 'has its entry as it comes' do
      s = page_with('<body>')
      s.execute_script "#{video} setTimeout(() => at(performance.getEntriesByType('resource').length), 100); video.onloadeddata = () => at('data')"
      expect(logged(s, 3)).to eq(['page', 0, 'data'])
      expect(entries(s, '/slow.webm')).to eq([['video', true, 200]])
    end

    it 'has the entry of a network error where it is let go of' do
      ["stop()", "video.src = '/quick.webm'", "video.removeAttribute('src'); video.load()"].each do |change|
        s = page_with('<body>')
        s.execute_script "#{video} setTimeout(() => { #{change}; at('changed'); }, 50)"
        logged s, 2
        expect(entries(s, '/slow.webm')).to eq([['video', false, 0]]), change
      end
    end
  end

  it "is an error, a text track's file stop() lets go of" do
    s = page_with('<body>')
    s.execute_script <<~JS
      const track = document.createElement('track');
      track.default = true;
      track.onload = () => at('load');
      track.onerror = () => at('error');
      track.src = '/slow.vtt';
      document.body.appendChild(document.createElement('video')).append(track);
      setTimeout(() => { stop(); at('stopped'); }, 50);
    JS
    expect(logged(s, 3, ms: 400)).to eq(%w[page stopped error])
    expect(entries(s, '/slow.vtt')).to eq([['track', false, 0]])
  end

  # HTML "consume a preloaded resource": a fetch that matches a preload still on its way takes its response as it is in
  # (`onResponseAvailable`), asking for nothing — both browsers.
  describe 'a preload' do
    fetched  = "{rel: 'preload', as: 'fetch', crossOrigin: '', href: '/slow.txt'}"
    image    = "{rel: 'preload', as: 'image', href: '/slow.png'}"
    script   = "{rel: 'preload', as: 'script', href: '/slow.js'}"
    element  = ->(tag, attributes) { "const e = document.createElement('#{tag}'); e.onload = () => at('used'); e.onerror = () => at('failed'); Object.assign(e, #{attributes}); document.body.append(e);" }
    an_image = element.('img', "{src: '/slow.png'}")

    it 'comes as the page goes on' do
      s = page_with('<body>')
      s.execute_script "#{link.(image)} at('added'); setTimeout(() => at('timer'), 100)"
      expect(logged(s, 4)).to eq(%w[page added timer load])
      expect(entries(s, '/slow.png')).to eq([['link', true, 200]])
    end

    {
      'an image'           => [image, an_image],
      'a script'           => [script, element.('script', "{src: '/slow.js'}"), %w[ran used]],
      'a style sheet'      => ["{rel: 'preload', as: 'style', href: '/slow.css'}", element.('link', "{rel: 'stylesheet', href: '/slow.css'}")],
      'an @import'         => ["{rel: 'preload', as: 'style', href: '/slow.css'}", element.('style', "{textContent: '@import \"/slow.css\";'}")],
      'a fetch()'          => [fetched, "fetch('/slow.txt').then((r) => r.text()).then(() => at('used'))"],
      'an XMLHttpRequest'  => [fetched, "const x = new XMLHttpRequest(); x.onload = () => at('used'); x.open('GET', '/slow.txt'); x.send()"],
      'a font'             => ["{rel: 'preload', as: 'font', crossOrigin: '', href: '/slow.ttf'}", "new FontFace('f', 'url(/slow.ttf)').load().then(() => at('used'))"]
    }.each do |what, (preload, use, used)|
      it "is waited for by #{what} that asks for it meanwhile, one request made" do
        requests = []
        s = page_with('<body>', requests)
        s.execute_script "#{link.(preload)} setTimeout(() => { #{use} }, 50); setTimeout(() => at('timer'), 150)"
        expect(logged(s, 4)).to eq(%w[page timer load] + (used || ['used']))
        expect(requests.size).to eq(1)
        expect(s.evaluate_script("performance.getEntriesByType('resource').map((e) => e.initiatorType)")).to eq(['link'])
        expect(s.evaluate_script('log.at(-1)[1] - log[0][1]')).to be < 390
      end
    end

    it 'is waited for by a synchronous XMLHttpRequest' do
      requests = []
      s = page_with('<body>', requests)
      s.execute_script "#{link.(fetched)} setTimeout(() => { const x = new XMLHttpRequest(); x.open('GET', '/slow.txt', false); x.send(); at(x.responseText) }, 50)"
      expect(logged(s, 3)).to eq(%w[page x load])
      expect(requests.size).to eq(1)
    end

    # (…its cookies stored and its entry filed by the time the script goes on)
    it 'has come in once a synchronous XMLHttpRequest has waited for it' do
      s = page_with('<body>')
      expect(s.evaluate_script("(() => { #{link.(fetched)} const x = new XMLHttpRequest(); x.open('GET', '/slow.txt', false); x.send(); return document.cookie })()")).to eq('came=1')
      expect(entries(s, '/slow.txt')).to eq([['link', true, 200]])
      expect(logged(s, 2)).to eq(%w[page load])
    end

    # (…though its response says `no-store`)
    it 'is one request with the script the parser comes to' do
      requests = []
      s = page_with("<link rel=preload as=script href='/slow.js' onload='at(\"load\")'><body><script src='/slow.js'></script><script>at('after')</script>", requests)
      expect(logged(s, 4)).to contain_exactly('ran', 'after', 'page', 'load').and start_with('ran', 'after')
      expect(requests.size).to eq(1)
    end

    it 'is one request with every sheet that asks for it before it is in' do
      sheet  = "<link rel=stylesheet href='/slow.css'>"
      import = "<style>@import '/slow.css';</style>"
      [sheet + import, import + sheet, import * 2, sheet * 2, sheet + (import * 2)].each do |sheets|
        requests = []
        s = page_with("<link rel=preload as=style href='/slow.css'>#{sheets}<body>", requests)
        sleep 0.5
        expect(requests.size).to eq(1), sheets
        expect(s.evaluate_script('log[0]')).to match(['page', be_between(195, 390)]), sheets
      end
    end

    # (…the preload's the only entry; a disabled link's `load` is Chrome's)
    {
      'removed at once'                => ['e.remove()', %w[page load]],
      'removed'                        => ['setTimeout(() => e.remove(), 50)', %w[page load]],
      'disabled'                       => ['setTimeout(() => e.disabled = true, 50)', %w[page load used]],
      'removed and inserted again'     => ['setTimeout(() => { e.remove(); document.body.append(e) }, 50)', %w[page load used], 'rgb(1, 2, 3)'],
      'disabled and enabled at once'   => ['setTimeout(() => { e.disabled = true; e.disabled = false }, 50)', %w[page load used], 'rgb(1, 2, 3)'],
      'inserted again after some time' => ['e.remove(); setTimeout(() => document.body.append(e), 100)', %w[page load used], 'rgb(1, 2, 3)']
    }.each do |what, (js, events, color)|
      it "is the one request of a style sheet whose link is #{what} as it waits" do
        requests = []
        s        = page_with('<body>', requests)
        s.execute_script "#{link.("{rel: 'preload', as: 'style', href: '/slow.css'}")} #{element.('link', "{rel: 'stylesheet', href: '/slow.css'}")} #{js}"
        expect(logged(s, events.size, ms: 400)).to eq(events)
        expect(requests).to eq(['/slow.css'])
        expect(entries(s, '/slow.css')).to eq([['link', true, 200]])
        expect(s.evaluate_script('log.at(-1)[1] - log[0][1]')).to be < 390
        expect(s.evaluate_script('getComputedStyle(document.body).color')).to eq(color || 'rgb(0, 0, 0)')
      end
    end

    # (…a `no-store` response's; Firefox has the sheet still)
    it 'is no response of a sheet that asks once it is in' do
      requests = []
      s = page_with("<link rel=preload as=style href='/now.css'><link id=sheet rel=stylesheet href='/now.css'><body>", requests)
      s.execute_script 'sheet.replaceWith(sheet.cloneNode())'
      sleep 0.1
      expect(requests).to eq(%w[/now.css /now.css])
    end

    # (…each time: a load task's time may be a rounding short of its import's; the first removed ahead of its response, too)
    it 'is no response of an @import made once it is in' do
      style = "Object.assign(document.createElement('style'), {textContent: '@import \"/slow.css\";'})"
      [50, 300].product([nil] * 6).each do |removed, _|
        requests = []
        s = page_with("<link rel=preload as=style href='/slow.css'><style id=sheet>@import '/slow.css';</style><body>", requests)
        s.execute_script "setTimeout(() => sheet.remove(), #{removed} - performance.now()); setTimeout(() => { const e = #{style}; e.onload = () => at('again'); document.head.append(e) }, 400 - performance.now())"
        sleep 1
        expect(s.evaluate_script("log.some(([what]) => what === 'again')")).to be true
        expect(requests).to eq(%w[/slow.css /slow.css])
      end
    end

    # (…where Chrome gives the first up as its link is removed, and Firefox and HTML go on)
    it 'goes on for its consumer, its link removed, and tells the link nothing' do
      requests = []
      s = page_with('<body>', requests)
      s.execute_script "#{link.(image)} setTimeout(() => link.remove(), 50); setTimeout(() => { #{an_image} }, 80)"
      expect(logged(s, 2)).to eq(%w[page used])
      expect(requests.size).to eq(1)
    end

    it 'is one request of a link inserted again, or of two links' do
      [
        "#{link.(image)} setTimeout(() => { link.remove(); document.head.append(link) }, 50)",
        "#{link.(image)} link.onload = null; document.head.append(Object.assign(document.createElement('link'), #{image}, {onload: () => at('load')}))"
      ].each do |js|
        requests = []
        s = page_with('<body>', requests)
        s.execute_script js
        expect(logged(s, 2)).to eq(%w[page load])
        expect(requests.size).to eq(1)
      end
    end

    # (…the map keeping a network error for the next to ask: HTML's text and Firefox, where Chrome asks again)
    it 'fails with its consumer as stop() lets go of it' do
      s = page_with('<body>')
      s.execute_script "#{link.(script)} #{element.('script', "{src: '/slow.js'}")} setTimeout(() => { stop(); at('stopped') }, 50)"
      expect(logged(s, 4)).to contain_exactly('page', 'stopped', 'error', 'failed').and start_with('page', 'stopped')
      expect(entries(s, '/slow.js')).to eq([['link', false, 0]])
    end
  end

  # …in a page a service worker controls, which lets its requests through.
  describe 'a preload in a controlled page' do
    define_method(:controlled_page) do |requests = []|
      page_with('<body>', requests).tap {|s|
        s.evaluate_async_script <<~JS
          const done = arguments[0];
          navigator.serviceWorker.oncontrollerchange = () => done();
          navigator.serviceWorker.register('/sw.js');
        JS
        requests.clear
        s.execute_script 'log.length = 0'
      }
    end

    it 'is waited for by an @import, whose rules apply as it comes in' do
      ['', 'setTimeout(() => {'].each do |later|
        requests = []
        s        = controlled_page(requests)
        s.execute_script <<~JS
          #{link.("{rel: 'preload', as: 'style', href: '/slow.css'}")}
          const color = () => at(getComputedStyle(document.body).color);
          #{later}
          const e = Object.assign(document.createElement('style'), {textContent: '@import "/slow.css";', onload: () => { at('used'); color() }});
          document.head.append(e);
          #{'}, 50);' unless later.empty?}
          setTimeout(color, 150);
        JS
        expect(logged(s, 4)).to eq(['rgb(0, 0, 0)', 'load', 'used', 'rgb(1, 2, 3)'])
        expect(requests).to eq(['/slow.css'])
      end
    end

    # (…whenever it asks: the page's script time is none of the clock's)
    it 'comes in ahead of its consumer, its cookies and its entry too' do
      [0, 6.37, 20, 31.9, 77.7, 150].each do |after|
        s = controlled_page
        s.execute_script <<~JS
          #{link.("{rel: 'preload', as: 'fetch', crossOrigin: '', href: '/slow.txt'}")}
          setTimeout(() => fetch('/slow.txt').then(() => at(document.cookie + performance.getEntriesByName(new URL('/slow.txt', location).href).length)), #{after});
        JS
        expect(logged(s, 2)).to eq(%w[load came=11])
      end
    end
  end

  # (…a request for each document, as HTML has it, and Chrome, which cancels the first: Firefox goes on with that)
  it 'styles the frame a <link> is moved into as its style sheet loads' do
    [0, 50].each do |after|
      requests = []
      s        = page_with("<body><iframe src='/frame'></iframe>", requests)
      s.execute_script <<~JS
        #{link.("{rel: 'stylesheet', href: '/slow.css'}")}
        const move = () => frames[0].document.head.append(link);
        #{after.zero? ? 'move()' : "setTimeout(move, #{after})"};
      JS
      expect(logged(s, 2)).to eq(%w[page load])
      expect(requests).to eq(%w[/frame /slow.css /slow.css])
      expect(s.evaluate_script('frames[0].getComputedStyle(frames[0].document.body).color')).to eq('rgb(1, 2, 3)')
      expect(entries(s, '/slow.css')).to eq([['link', false, 0]])
      expect(s.evaluate_script("frames[0].performance.getEntriesByType('resource').map((e) => e.responseStatus)")).to eq([200])
    end
  end

  # (…by a script of the page's as by one of the frame's own; one request in both browsers but for another `href`)
  it 'styles the frame a <link> is in whose attribute the page changes as its style sheet loads' do
    ["link.type = 'text/css'", "link.crossOrigin = 'anonymous'", 'link.disabled = true; link.disabled = false', "link.href = '/slow.css?again'"].product([true, false]) do |change, at_once|
      s = page_with("<body><iframe src='/frame'></iframe>")
      s.execute_script <<~JS
        const link = document.createElement('link');
        Object.assign(link, {rel: 'stylesheet', href: '/slow.css', onload: () => at('load')});
        frames[0].document.head.append(link);
        const change = () => { #{change} };
        #{at_once ? 'change()' : 'setTimeout(change, 50)'};
      JS
      expect(logged(s, 2)).to eq(%w[page load]), change
      expect(s.evaluate_script('frames[0].getComputedStyle(frames[0].document.body).color')).to eq('rgb(1, 2, 3)'), change
    end
  end

  it 'styles the document a <link> has come to from another, by what its style sheet imports too' do
    page, frame = 'document', 'frames[0].document'
    [[frame, page], [page, frame], [page, frame, page], [frame, page, frame]].each do |stays|
      s = page_with("<body><iframe src='/frame'></iframe>")
      s.execute_script <<~JS
        const link = Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/slow-import.css'});
        #{stays.first}.head.append(link);
        #{stays.size == 3 ? "setTimeout(() => #{stays[1]}.head.append(link), 50)" : ''};
        setTimeout(() => { link.onload = () => at('load'); #{stays.last}.head.append(link) }, 600);
      JS
      expect(logged(s, 2)).to eq(%w[page load])
      expect(s.evaluate_script("[document, frames[0].document].map((d) => d.defaultView.getComputedStyle(d.body).color === 'rgb(1, 2, 3)')")).to eq([page, frame].map {|where| where == stays.last }), stays.inspect
    end
  end

  # (…Chrome, and HTML, which fetches as the attribute is set: Firefox has the response still)
  it 'asks again for a style sheet that came in as its link named none' do
    ['', link.("{rel: 'preload', as: 'style', href: '/slow.css', onload: null}")].each do |preload|
      requests = []
      s        = page_with('<body>', requests)
      s.execute_script <<~JS
        { #{preload} }
        const sheet = Object.assign(document.createElement('link'), {rel: 'stylesheet', href: '/slow.css', onload: () => at('used')});
        document.head.append(sheet);
        setTimeout(() => sheet.removeAttribute('href'), 50);
        setTimeout(() => sheet.href = '/slow.css', 400);
      JS
      expect(logged(s, 2)).to eq(%w[page used])
      expect(requests).to eq(%w[/slow.css /slow.css])
    end
  end

  # Neither browser tells a link that is no longer there.
  it 'has an entry and no event, a style sheet whose link is removed at once' do
    s = page_with('<body>')
    s.execute_script "#{link.("{rel: 'stylesheet', href: '/slow.css'}")} link.remove()"
    expect(logged(s, 1, ms: 400)).to eq(['page'])
    expect(entries(s, '/slow.css')).to eq([['link', true, 200]])
  end

  # A `<feImage>` is none of the elements SVG 2 §15.4 has a `load` and an `error` fire at ("structurally external"): Chrome's,
  # and its initiator type, where Firefox fires both and has `img` or `feImage`.
  it "fires nothing at a <feImage>, whose entry's initiator is `other`" do
    s = page_with("<body><svg><filter><feImage href='/quick.png' onload='at(\"load\")' onerror='at(\"error\")'/><feImage href='/none' onload='at(\"load\")' onerror='at(\"error\")'/></filter></svg>")
    expect(logged(s, 1)).to eq(['page'])
    expect(entries(s, '/quick.png').map {|initiator, _, status| [initiator, status] }).to eq([['other', 200]])
  end

  it 'is an error, an image given to an <audio>' do
    s = page_with('<body>')
    s.execute_script "const a = new Audio('/quick.png'); a.onloadedmetadata = () => at('metadata'); a.onerror = () => at(a.error.code)"
    expect(logged(s, 2)).to eq(['page', 4])
  end

  # (…whose document's origin is its parent's, and its base URL)
  it 'fetches the document a <use> of an about:srcdoc or an about:blank frame references' do
    svg = "<svg><use href='/quick.svg#x'/></svg>"
    ["<iframe srcdoc=\"#{svg}\"></iframe>", "<iframe></iframe><script>frames[0].document.write(\"#{svg}\"); frames[0].document.close()</script>"].each do |frame|
      requests = []
      s = page_with("<body>#{frame}", requests)
      poll_until { requests.any? }
      expect(requests).to eq(['/quick.svg'])
      expect(s.evaluate_script("frames[0].document.querySelector('use').getBBox().width")).to eq(30)
    end
  end

  # HTML's "process the linked resource" has a network error alone be an `error`; a script's, a style sheet's and a font's is one
  # of a 404 too in both browsers, which part on a fetch's.
  it 'loads a preloaded image of an error status, and fails a script of one' do
    {'image' => 'load', 'script' => 'error'}.each do |as, event|
      s = page_with('<body>')
      s.execute_script link.("{rel: 'preload', as: '#{as}', href: '/missing'}")
      expect(logged(s, 2)).to eq(['page', event])
    end
  end
end
