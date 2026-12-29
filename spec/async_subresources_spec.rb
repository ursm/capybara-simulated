# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# What a page's elements load beside their document — a video's `poster`, the document an SVG `<use>` references, a prefetch —
# lands as late as its server took, on an event loop that runs meanwhile, with its events and its Resource Timing entry
# then: Chrome 159 and Firefox 162, 2026-12-29, where noted otherwise. The server's time is counted on the page's clock, none of
# it the test's.
RSpec.describe 'subresources loaded beside the page' do
  include PollUntil

  png    = File.binread(File.join(__dir__, 'wpt/images/green-1x1.png'))
  webm   = File.binread(File.join(__dir__, 'wpt/media/2x2-green.webm'))
  sprite = '<svg xmlns="http://www.w3.org/2000/svg"><rect id="x" width="30" height="20"/></svg>'

  define_method(:page_with) do |markup, requests = []|
    app = lambda {|env|
      path = env['PATH_INFO']
      requests << path unless path == '/'
      sleep 0.2 if path.start_with?('/slow')
      type, body =
        case path
        when '/'       then ['text/html', "<!DOCTYPE html><meta charset=utf-8><script>window.log = []; const at = (what) => log.push([what, performance.now()]); addEventListener('load', () => at('page'))</script>#{markup}"]
        when /\.png$/  then ['image/png', png]
        when /\.svg$/  then ['image/svg+xml', sprite]
        when /\.txt$/  then ['text/plain', 'x']
        when /\.vtt$/  then ['text/vtt', "WEBVTT\n"]
        when /\.webm$/ then ['video/webm', webm]
        else return [404, {'content-type' => 'text/plain', 'cache-control' => 'no-store'}, ['']]
        end
      [200, {'content-type' => type, 'cache-control' => 'no-store'}, [body]]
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
    session.evaluate_script("performance.getEntriesByType('resource').filter((e) => e.name.endsWith('#{name}')).map((e) => [e.initiatorType, e.duration >= 190, e.responseStatus])")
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
