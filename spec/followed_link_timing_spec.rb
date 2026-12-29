# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A link a user clicks is requested at the time of the click: a task the click queued that is due runs before, a later timer only
# as its server takes its time — and so is a navigation a timer begins (Chrome 159 and Firefox 162, 2026-12-29).
RSpec.describe 'the request of a followed link' do
  def clicked(script)
    requests = []
    app = lambda {|env|
      path = env['PATH_INFO']
      requests << path unless path == '/'
      sleep 0.3 if path == '/slow'
      body = path == '/' ? "<!DOCTYPE html><a id=a href='/slow'>slow</a><a id=b href='/fast'>fast</a><script>#{script}</script>" : '<!DOCTYPE html><p>there'
      [200, {'content-type' => 'text/html'}, [body]]
    }
    session = simulated_session(app)
    session.visit '/'
    yield session
    session.find('p', text: 'there')
    [session, requests]
  end

  it 'is made though a timer navigates elsewhere as its server works' do
    session, requests = clicked("a.onclick = () => { setTimeout(() => location.href = b.href, 100) }") {|s| s.click_link 'slow' }
    expect(requests).to eq(['/slow', '/fast'])
    expect(session.current_path).to eq('/fast')
  end

  it 'is not made where a task due by then navigates elsewhere' do
    _, requests = clicked("a.onclick = () => { setTimeout(() => location.href = b.href, 0) }") {|s| s.click_link 'slow' }
    expect(requests).to eq(['/fast'])
  end

  it 'comes after what the click posted a worker, whose fetch is sent' do
    script = <<~JS
      const worker = new Worker(URL.createObjectURL(new Blob(['onmessage = (e) => fetch(e.data, {method: "POST"})'])));
      a.onclick = () => worker.postMessage(new URL('/log', location).href);
    JS
    _, requests = clicked(script) {|s| s.click_link 'slow' }
    expect(requests).to eq(['/log', '/slow'])
  end

  it 'lets the timers of the page run for as long as its server takes, no longer' do
    count = "onclick = () => { let n = 0; localStorage.n = 0; setInterval(() => localStorage.n = ++n, 10) }"
    session, = clicked(count) {|s| s.click_link 'slow' }
    expect(session.evaluate_script('+localStorage.n')).to be_between(28, 31)
    session, = clicked(count) {|s| s.click_link 'fast' }
    expect(session.evaluate_script('+localStorage.n')).to eq(0)
  end

  {'a location' => 'location.href = b.href', 'a link' => 'b.click()', 'a form' => 'f.action = b.href; f.submit()', 'a reload' => 'location.reload()'}.each do |what, js|
    it "is made at the time #{what} is begun by a timer" do
      {'/slow' => 28..31, '/fast' => 0..0}.each do |path, ticks|
        requests = []
        app = lambda {|env|
          requests << env['PATH_INFO']
          sleep 0.3 if env['PATH_INFO'] == '/slow'
          begins = <<~HTML
            <!DOCTYPE html><a id=b href='#{path}'></a><form id=f></form><script>
              if (localStorage.n === undefined) {
                let n = localStorage.n = 0;
                setInterval(() => localStorage.n = ++n, 10);
                setTimeout(() => { #{js} }, 5);
              } else document.body.append(Object.assign(document.createElement('p'), {textContent: 'there'}));
            </script>
          HTML
          [200, {'content-type' => 'text/html'}, [begins]]
        }
        session = simulated_session(app)
        session.visit(what == 'a reload' ? path : '/')
        session.find('p', text: 'there')
        expect(requests.size).to eq(2)
        expect(session.evaluate_script('+localStorage.n')).to be_between(ticks.min, ticks.max)
      end
    end
  end

  # (…a window of its own page's, whichever window is the current one)
  {
    'a window the test opened'       => ->(s) { s.open_new_window.tap {|w| s.within_window(w) { s.visit '/begins' } } },
    "a link's window"                => ->(s) { s.window_opened_by { s.click_link 'plain' } },
    'a window that keeps its opener' => ->(s) { s.window_opened_by { s.click_link 'opener' } }
  }.each do |what, open|
    it "is made at the time a timer begins it in #{what}, current or not" do
      [true, false].each do |current|
        ticks = []
        app   = lambda {|env|
          ticks << env['HTTP_COOKIE'][/n=(\d+)/, 1].to_i if env['PATH_INFO'] == '/there'
          body = {
            '/'       => '<a target=_blank href=/begins>plain</a><a target=_blank rel=opener href=/begins>opener</a>',
            '/begins' => "<script>let n = 0; setInterval(() => document.cookie = 'n=' + ++n, 10); setTimeout(() => location.href = '/there', 25)</script>"
          }[env['PATH_INFO']]
          [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><title>#{env['PATH_INFO']}</title>#{body}"]]
        }
        session = simulated_session(app)
        session.visit '/'
        first, opened = session.current_window, open.(session)
        session.switch_to_window opened
        session.switch_to_window first unless current
        sleep 0.6
        expect(ticks).to eq([2])
      end
    end
  end

  # (…what is due at the time it was begun run first)
  it 'comes after what is due as a timer begins it' do
    _, requests = clicked("a.onclick = (e) => { e.preventDefault(); setTimeout(() => { setTimeout(() => fetch('/due'), 0); location.href = b.href; setTimeout(() => fetch('/late'), 50) }, 5) }") {|s| s.click_link 'slow' }
    expect(requests).to eq(['/due', '/fast'])
  end

  it 'gives the next page the rest of the time the test sleeps' do
    app = lambda {|env|
      body = env['PATH_INFO'] == '/' ? "<script>setTimeout(() => location.href = '/next', 5)</script>" : "<script>setTimeout(() => document.title = 'late', 500)</script>"
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><body>#{body}"]]
    }
    session = simulated_session(app)
    session.visit '/'
    sleep 0.7
    expect(session.evaluate_script('document.title')).to eq('late')
  end

  it 'gives the next page of a window that is not the current one the rest of the time, too' do
    app = lambda {|env|
      body = {
        '/begins' => "<script>setTimeout(() => location.href = '/next', 5)</script>",
        '/next'   => "<script>setTimeout(() => document.title = 'late', 500)</script>"
      }[env['PATH_INFO']]
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><body>#{body}"]]
    }
    session = simulated_session(app)
    session.visit '/'
    first, opened = session.current_window, session.open_new_window
    session.within_window(opened) { session.visit '/begins' }
    expect(session.current_window).to eq(first)
    sleep 0.7
    session.switch_to_window opened
    expect(session.evaluate_script('document.title')).to eq('late')
  end

  # (…a poll's step too: about 100 ms of the page's clock each)
  it 'leaves a page that stays where it is the rest of the time' do
    app = ->(_) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><script>setInterval(() => location.href = 'mailto:a@b', 4); setTimeout(() => document.title = 'late', 1000)</script>"]] }
    session = simulated_session(app)
    session.visit '/'
    sleep 1.1
    expect(session.evaluate_script('document.title')).to eq('late')

    before = session.evaluate_script('performance.now()')
    3.times { session.driver.browser.tick_real_time }
    expect(session.evaluate_script('performance.now()') - before).to be >= 300
  end

  it 'has an end where the page reloads itself at once, again and again' do
    [false, true].each do |background|
      requests = 0
      app      = lambda {|_|
        requests += 1
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><script>setTimeout(() => location.reload(), 0)</script>']]
      }
      session = simulated_session(app)
      if background
        session.within_window(session.open_new_window) { session.visit '/' }
      else
        session.visit '/'
      end
      sleep 0.5
      expect(requests).to be < 400
    end
  end

  # (…a click's work runs ahead of the submission it asks for, whatever a timer of the page began before)
  it 'is made in place of a submission a click\'s own work supersedes' do
    ['', "timer = setInterval(() => location.href = 'mailto:a@b', 10);"].each do |before|
      requests = []
      app      = lambda {|env|
        requests << env['PATH_INFO']
        page = <<~HTML
          <!DOCTYPE html><form action='/submitted'><button>go</button></form><script>
            let timer; #{before}
            document.querySelector('button').onclick = () => {
              clearInterval(timer);
              fetch('/out').then(() => setTimeout(() => location.href = '/there', 10));
            };
          </script>
        HTML
        [200, {'content-type' => 'text/html'}, [page]]
      }
      session = simulated_session(app)
      session.visit '/'
      button = session.find('button')
      requests.clear
      button.click
      expect(requests).to eq(['/out', '/there'])
    end
  end
end
