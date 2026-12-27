# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What comes of a navigation, a reload or a traversal another follows at once. Chrome 159 and Firefox 162 (2026-12-27).
RSpec.describe 'a navigation another follows' do
  let(:requests) { [] }
  let(:pages) { {} }
  let(:session) {
    simulated_session(lambda {|env|
      requests << env['PATH_INFO']
      next [204, {}, []] if env['PATH_INFO'] == '/none'

      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\"><title>#{env['PATH_INFO']}</title><body>#{pages.fetch(env['PATH_INFO'], '')}"]]
    })
  }

  def settled(script) = session.evaluate_async_script("setTimeout(() => arguments[0](#{script}), 200)")

  # A reload goes to the URL its document had as it was asked for, whatever its history has done since. Both engines request
  # that URL; the entry it is at is that URL's in Firefox, where Chrome gives the URL to the entry the history has come to.
  describe 'a reload' do
    {
      "history.pushState(1, '', '/p'); history.back(); location.reload()"        => ['/p', 1, %w[/b /p]],
      "history.pushState(1, '', '/p'); history.back(); history.go(0)"            => ['/p', 1, %w[/b /p]],
      "history.pushState(1, '', '/p'); location.reload(); history.back()"        => ['/p', 1, %w[/b /p]],
      "location.reload(); history.pushState(1, '', '/q')"                        => ['/b', 0, %w[/b /q]],
      "navigation.reload(); history.pushState(1, '', '/q')"                      => ['/b', 0, %w[/b /q]],
      "location.reload(); history.replaceState(1, '', '/q')"                     => ['/b', 0, %w[/b]],
      # …a listener of the traversal's reloads where it has come to
      "history.pushState(1, '', '/p'); onpopstate = () => location.reload(); history.back()" => ['/b', 0, %w[/b /p]]
    }.each do |run, (path, index, entries)|
      it "is of the URL it was asked at: #{run}" do
        session.visit '/a'
        session.visit '/b'
        requests.clear
        session.execute_script("setTimeout(() => { #{run} }, 0)")
        settled('0')
        expect(requests).to eq([path])
        expect(session).to have_current_path(path)
        expect(session.evaluate_script('navigation.currentEntry.index')).to eq(index + 1)
        expect(session.evaluate_script('navigation.entries().map((e) => new URL(e.url).pathname)')).to eq(['/a', *entries])
      end
    end

    it "is of a pop-up's too" do
      session.visit '/a'
      session.execute_script("window.w = open('/b'); setTimeout(() => { w.history.pushState(1, '', '/p'); w.history.back(); w.location.reload() }, 100)")
      settled('0')
      expect(settled('w.location.pathname')).to eq('/p')
      expect(requests).to eq(%w[/a /b /p])
    end
  end

  # …and a frame's, of its own history.
  describe "a frame's reload" do
    before do
      pages['/'] = '<iframe src="/f"></iframe>'
      session.visit '/'
      requests.clear
    end

    {
      "w.history.pushState(1, '', '/p'); w.history.back(); w.location.reload()" => '/p',
      "w.history.pushState(1, '', '/p'); w.history.back(); w.history.go(0)"     => '/p',
      "w.location.reload(); w.history.pushState(1, '', '/p')"                   => '/f',
      "w.location.reload(); w.history.replaceState(1, '', '/p')"                => '/f',
      "w.location.reload(); w.location.hash = 'h'"                              => '/f'
    }.each do |run, path|
      it "is of the URL it was asked at: #{run}" do
        session.execute_script("setTimeout(() => { const w = frames[0]; #{run} }, 0)")
        expect(settled('frames[0].location.pathname + frames[0].location.hash')).to eq(path)
        expect(requests).to eq([path])
      end
    end
  end

  # A traversal to another document, and a navigation begun as it is under way: the traversal's.
  it 'gives way to a traversal to another document' do
    session.visit '/a'
    session.visit '/b'
    ["location.href = '/x'", 'location.reload()'].each do |run|
      session.execute_script("setTimeout(() => { history.back(); #{run} }, 0)")
      expect(session).to have_title('/a')
      expect(settled('location.pathname')).to eq('/a')
      session.go_forward
      expect(session).to have_title('/b')
    end
  end

  # A frame's `src`, then its document navigated in the same task: a script's navigation or reload leaves the first with no
  # request, in both. A form's submission or a link's, whose navigations are tasks to come (HTML "plan to navigate"), finds it
  # under way: Firefox requests both (14 times of 16), Chrome one or both, the text both.
  describe "a frame's src" do
    before do
      pages['/']  = '<iframe src="/f"></iframe>'
      pages['/f'] = '<form action="/z"></form><a href="/z">z</a>'
      session.visit '/'
      requests.clear
    end

    {
      'w.location.reload()'              => ['/f', %w[/f]],
      "w.location.href = '/z'"           => ['/z', %w[/z]],
      'w.document.forms[0].submit()'     => ['/z', %w[/x /z]],
      'w.document.links[0].click()'      => ['/z', %w[/x /z]]
    }.each do |run, (path, sent)|
      it "followed by #{run}" do
        session.execute_script("const f = document.querySelector('iframe'), w = f.contentWindow; f.src = '/x'; #{run}")
        expect(settled('frames[0].location.pathname')).to eq(path)
        expect(requests).to eq(sent)
      end
    end

    # …and the `srcdoc` its `beforeunload` handler sets is none of the navigation it asks about.
    it "is the one it was as it began, a beforeunload handler setting its srcdoc" do
      session.execute_script("const f = document.querySelector('iframe'); f.contentWindow.onbeforeunload = () => { f.srcdoc = 'd' }; f.src = '/x'")
      expect(settled('frames[0].location.pathname')).to eq('/x')
      expect(requests).to eq(%w[/x])
    end
  end

  it "fires its container's load once where a reload ends the wait for the first's response" do
    pages['/']  = '<iframe src="/f" onload="n = (window.n || 0) + 1"></iframe>'
    session.visit '/'
    slow = lambda {|env|
      sleep 0.2 if env['PATH_INFO'] == '/slow'
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\">#{pages.fetch(env['PATH_INFO'], '')}"]]
    }
    waiting = simulated_session(slow)
    waiting.visit '/'
    loads = waiting.evaluate_async_script(<<~JS)
      const done = arguments[0], f = document.querySelector('iframe');
      n = 0;
      f.src = '/slow';
      setTimeout(() => f.contentWindow.location.reload(), 50);
      setTimeout(() => done([n, f.contentWindow.location.pathname]), 500);
    JS
    expect(loads).to eq([1, '/f'])
  end

  # A form of a frame in a frame that navigates the one between, submitted as its document loads: that one loads, and its page,
  # before it goes on to the next.
  it 'comes after the load of the document a nested frame navigates by a form' do
    pages['/'] = "<script>log = []; onload = () => log.push('page')</script><iframe src=\"/m\" onload=\"log.push('mc')\"></iframe>"
    pages['/m'] = "<script>onload = () => top.log.push('m'); onpagehide = () => top.log.push('left')</script><iframe src=\"/g\" onload=\"top.log.push('gc')\"></iframe>"
    pages['/g'] = '<form action="/x" target="_parent"></form><script>onload = () => { document.forms[0].submit(); top.log.push("g") }</script>'
    session.visit '/'
    expect(settled('log')).to eq(%w[g gc m mc page left mc])
    expect(settled('frames[0].location.pathname')).to eq('/x')
  end
end
