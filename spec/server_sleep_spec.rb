# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/every_host_local'

# The app's `sleep` on the driver's thread, in the middle of a request the driver made of it, as a server takes its time: the
# page's event loop runs on meanwhile (Driver::SleepHook), as a browser's does as a response is awaited. A navigation that begins
# then ends the one under way (HTML "navigate", "this will abort other ongoing navigations"), whose response makes no document;
# no document is made from inside the fetch; and no task runs under a script of the page's, whose run to completion holds.
# Chrome 157 and Firefox 159 where they agree (~/.local/share/csim-bench/rvjs/o1 k48, m40); step 20 of the text where not.
RSpec.describe 'a server that takes its time' do
  include PollUntil

  let(:requests) { [] }
  let(:session) {
    log = requests
    simulated_session(lambda {|env|
      log << env['PATH_INFO']
      sleep(0.3) if env['PATH_INFO'].start_with?('/slow')
      Fiber.new { sleep(0.3) }.resume if env['PATH_INFO'] == '/fiber'
      if env['PATH_INFO'] == '/streamed'
        next [200, {'content-type' => 'text/html'}, Enumerator.new {|y|
          sleep(0.3)
          y << '<!DOCTYPE html><title>/streamed</title>'
        }]
      end
      type = env['PATH_INFO'].match?(/\.m?js\z/) ? 'text/javascript' : 'text/html'
      body = type == 'text/html' ? "<!DOCTYPE html><meta charset=utf-8><title>#{env['PATH_INFO']}</title><script>sessionStorage.L = (sessionStorage.L || '') + '#{env['PATH_INFO']} ';</script><body>#{env['PATH_INFO']}" : ''
      [200, {'content-type' => type}, [body]]
    })
  }
  let(:string_document) { %q(javascript:'<title>J</title><script>sessionStorage.L += "J "</script><body>J') }

  shared_examples 'a top-level navigable' do
    it 'goes to a navigation a timer began as the response was awaited, not the one it ended' do
      go('/a')
      run("location = '/slow'; setTimeout(() => { location = '/other'; }, 30)")
      expect(poll_until { read('location.pathname') == '/other' }).to be(true)
      settle
      expect(read('document.title')).to eq('/other')
      expect(read('sessionStorage.L')).to end_with('/a /other ')
    end

    it "ends the navigation under way with a javascript: URL's, its document made and no other" do
      go('/a')
      run("location = '/slow'; setTimeout(() => { location = #{string_document.inspect}; }, 30)")
      expect(poll_until { read('document.title') == 'J' }).to be(true)
      settle
      expect(read('document.title')).to eq('J')
      expect(read('sessionStorage.L')).to end_with('/a J ')
      expect(read('location.pathname')).to eq('/a')
    end

    # (…"apply the reload history step" sets the ongoing navigation to "traversal": both browsers reload, staying.)
    [0, 30].each do |delay|
      it "reloads where a #{delay} ms timer asked for it as the response was awaited" do
        go('/a')
        run("sessionStorage.removeItem('L'); location = '/slow'; setTimeout(() => { location.reload(); }, #{delay})")
        expect(poll_until { read('sessionStorage.L').to_s.include?('/a') }).to be(true)
        settle
        expect(read('location.pathname')).to eq('/a')
        expect(read('sessionStorage.L')).not_to include('/slow')
      end
    end

    it 'goes where a form a timer submitted goes, as the response was awaited' do
      go('/a')
      run("location = '/slow'; setTimeout(() => { const f = document.createElement('form'); f.action = '/form'; document.body.append(f); f.submit(); }, 30)")
      expect(poll_until { read('location.pathname') == '/form' }).to be(true)
      settle
      expect(read('location.pathname')).to eq('/form')
    end

    # (…a streaming body's, read after the app returned: both browsers `/other`, its own document.)
    it 'goes to a navigation a timer began as the body was read' do
      go('/a')
      run("location = '/streamed'; setTimeout(() => { location = '/other'; }, 30)")
      expect(poll_until { read('location.pathname') == '/other' }).to be(true)
      settle
      expect(read('document.title')).to eq('/other')
    end

    # (…a sleep in a fiber of the app's its own all the same.)
    it 'goes to a navigation a timer began as a fiber of the app slept' do
      go('/a')
      run("location = '/fiber'; setTimeout(() => { location = '/other'; }, 30)")
      expect(poll_until { read('location.pathname') == '/other' }).to be(true)
      settle
      expect(read('document.title')).to eq('/other')
    end

    it 'runs the page meanwhile, a timer due before the response' do
      go('/a')
      run("window.L = []; setTimeout(() => { sessionStorage.fired = '1'; }, 30); location = '/slow'")
      expect(poll_until { read('location.pathname') == '/slow' }).to be(true)
      expect(read('sessionStorage.fired')).to eq('1')
    end
  end

  context 'in the page' do
    def go(path) = session.visit(path)
    def run(script) = session.execute_script(script)
    def read(expression) = session.evaluate_script(expression)
    def settle = session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 400))')

    it_behaves_like 'a top-level navigable'

    # (…its request made as it is begun, not as the response of the one it ended would have been in: the timers the page has left
    # until then are those of both servers' time in Chrome 159 and Firefox 162, 2026-12-29)
    {
      'a location' => "location = '/other'",
      'a link'     => "Object.assign(document.createElement('a'), {href: '/other'}).click()",
      'a form'     => "document.body.append(Object.assign(document.createElement('form'), {id: 'f', action: '/other'})); f.submit()"
    }.each do |name, js|
      it "goes on to #{name} begun as a response was awaited without waiting for it" do
        go('/a')
        run("sessionStorage.n = 0; setInterval(() => sessionStorage.n++, 20); location = '/slow'; setTimeout(() => { #{js} }, 30)")
        expect(poll_until { read('location.pathname') == '/other' }).to be(true)
        # (…a poll of the driver's, 100 ms, the most between)
        expect(read('sessionStorage.n').to_i).to be <= 8
        expect(requests).to eq(%w[/a /slow /other])
      end
    end

    it 'holds a script of the page to completion through a fetch it made' do
      session.visit('/a')
      session.execute_script(<<~JS)
        window.L = [];
        setTimeout(() => { L.push('t0'); }, 0);
        const s = document.createElement('script');
        s.src = '/slow.js';
        document.head.append(s);
        L.push('after');
      JS
      expect(poll_until { session.evaluate_script('L.length') == 2 }).to be(true)
      expect(session.evaluate_script('L')).to eq(%w[after t0])
    end
  end

  context 'in a pop-up of its opener’s isolate' do
    def go(path)
      session.visit('/opener')
      session.execute_script("window.w = window.open(#{path.inspect})")
      expect(poll_until { read('location.pathname') == path && read('document.readyState') == 'complete' }).to be(true)
    end
    def run(script) = session.execute_script("w.eval(#{script.inspect})")
    def read(expression) = session.evaluate_script("w.eval(#{expression.inspect})")
    def settle = session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 400))')

    it_behaves_like 'a top-level navigable'
  end

  # (…"list of scripts that will execute in order as soon as possible": a fetch that runs the event loop runs none after it inside it.)
  it 'runs dynamic scripts of async false in order through a module whose fetch takes its time' do
    session.visit('/a')
    session.execute_script(<<~JS)
      window.L = [];
      for (const [type, src] of [['module', '/slow1.mjs'], ['', '/order2.js'], ['module', '/order3.mjs'], ['', '/order4.js']]) {
        const s = document.createElement('script');
        s.type = type;
        s.src = src;
        s.async = false;
        s.onload = () => L.push(src);
        document.head.append(s);
      }
    JS
    expect(poll_until { session.evaluate_script('L.length') == 4 }).to be(true)
    expect(session.evaluate_script('L')).to eq(['/slow1.mjs', '/order2.js', '/order3.mjs', '/order4.js'])
  end

  # (…a session the fetch is none of: its time passes as any does, and what its timer planned is taken.)
  it "takes what another session's timer planned as this session's server slept" do
    other = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><title>#{env['PATH_INFO']}</title>"]] })
    other.visit('/start')
    other.execute_script("setTimeout(() => { location = '/moved'; }, 100)")
    session.visit('/slow-visit')
    expect(other.current_url).to end_with('/moved')
  end

  it 'still paces a test: its own sleep runs what comes due' do
    session.visit('/a')
    session.execute_script("setTimeout(() => { document.title = 'paced'; }, 100)")
    sleep(0.2)
    expect(session.evaluate_script('document.title')).to eq('paced')
  end
end

# …its entry made as its document is (HTML "finalize a cross-document navigation"): `history.length` read as the response is
# awaited the one before it — Chrome 157 and Firefox 159, measured 2026-11-08 (~/.local/share/csim-bench/nc/probe).
RSpec.describe 'a navigation whose server takes its time', :every_host_local do
  include PollUntil

  let(:session) {
    simulated_session(lambda {|env|
      sleep(0.3) if env['PATH_INFO'].start_with?('/slow')
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><title>#{env['PATH_INFO']}</title>"]]
    })
  }

  it 'adds its session history entry only as its document is made' do
    session.visit('http://a.test/a')
    session.execute_script("sessionStorage.n = ''; location = '/slow'; setTimeout(() => { sessionStorage.n = history.length + ' ' + location.pathname; }, 30)")
    expect(poll_until { session.evaluate_script('location.pathname') == '/slow' }).to be(true)
    expect(session.evaluate_script('sessionStorage.n')).to eq('1 /a')
    expect(session.evaluate_script('history.length')).to eq(2)
  end

  # (…a traversal's document made at its own entry, what the document it leaves pushed as it was awaited let go: HTML
  # queues that push's "finalize a same-document navigation" behind the traversal, where it returns, the navigable's active
  # entry no longer its)
  it 'makes a traversal its own entry, a push the left document made as it was awaited let go' do
    session.visit('http://a.test/a')
    session.visit('http://a.test/slow')
    session.go_back
    session.execute_script("setTimeout(() => history.pushState('p', '', '/p'), 30)")
    session.go_forward
    expect(session.evaluate_script('[location.pathname, history.length, history.state]')).to eq(['/slow', 2, nil])
    session.go_back
    expect(session.evaluate_script('[location.pathname, document.title]')).to eq(['/a', '/a'])
  end

  # (…and so whatever same-document update that document made: a push that took no entry away, a replace)
  it 'lets a push or a replace the left document made as a traversal was awaited go' do
    session.visit('http://a.test/slowa')
    session.visit('http://a.test/b')
    session.execute_script("setTimeout(() => history.pushState('p', '', '/p'), 30)")
    session.go_back
    expect(session.evaluate_script('[location.pathname, history.length]')).to eq(['/slowa', 2])
    session.go_forward
    expect(session.evaluate_script('[location.pathname, history.state]')).to eq(['/b', nil])
    session.visit('http://a.test/slowc')
    session.go_back
    session.execute_script("setTimeout(() => history.replaceState('r', '', '/r'), 30)")
    session.go_forward
    session.go_back
    expect(session.evaluate_script('[location.pathname, history.state]')).to eq(['/b', nil])
  end

  # (…and a traversal its document asked for as the response was awaited judged from the step this one goes to: HTML
  # "traverse the history by a delta" appends its steps to the session history traversal queue, behind this one's, and
  # "Let currentStepIndex be the index of traversable's current session history step within allSteps. Let
  # targetStepIndex be currentStepIndex plus delta" as they run. Firefox 159 ends at /slow, its `go(-1)` doing nothing.)
  it 'runs a traversal asked for as one was awaited after it, from the step it went to' do
    session.visit('http://a.test/z')
    session.visit('http://a.test/a')
    session.visit('http://a.test/slow')
    session.go_back
    session.execute_script('setTimeout(() => history.go(-1), 30)')
    session.go_forward
    expect(poll_until { session.evaluate_script('location.pathname') == '/a' }).to be(true)
    expect(session.evaluate_script('history.length')).to eq(3)
    session.go_forward
    expect(session.evaluate_script('location.pathname')).to eq('/slow')
  end

  # (…the first of them alone where it makes the page's document again: that document's later ones let go with it, as
  # for any traversals a document asks for in one task. A recorded divergence from HTML's text, which computes each
  # queued step as it runs — "Let currentStepIndex be … Let targetStepIndex be currentStepIndex plus delta", its only
  # early exits a missing step, an initiator not allowed and a `beforeunload` or `navigate` cancellation — and would run
  # both: the non-tentative WPT traverse_the_history_1 (`go(-2); go(-1)` opening page 2 alone, `[4, 2]`), Chrome and
  # Firefox (measured 2026-10-31) drop the later ones. session_history.rs `take_due`)
  it "runs the first of a document's traversals asked for as one was awaited, from the step it went to" do
    [['history.back(); history.back()', '/b'], ['history.go(-2); history.go(1)', '/a']].each do |script, at|
      session.visit('http://a.test/a')
      session.visit('http://a.test/b')
      session.visit('http://a.test/slowc')
      session.visit('http://a.test/d')
      session.execute_script("setTimeout(() => { #{script} }, 30)")
      session.go_back
      expect(poll_until { session.evaluate_script('location.pathname') == at }).to be(true), script
    end
  end

  # (…and lets go of them as it is ended — a location navigation begun as it was awaited — that page's own traversals
  # going on at once)
  it "lets go of the page's traversals as another navigation ends it" do
    session.visit('http://a.test/a')
    session.visit('http://a.test/slowb')
    session.go_back
    session.execute_script("setTimeout(() => { location = '/c' }, 30)")
    session.go_forward
    expect(poll_until { session.evaluate_script('location.pathname') == '/c' }).to be(true)
    session.execute_script('history.back()')
    expect(poll_until { session.evaluate_script('location.pathname') == '/a' }).to be(true)
  end

  # (…and the driver's URL its document's at once: what the document it left moved through as the response was awaited
  # none of the intermediates a polling `current_url` walks)
  it "reports its document's URL, none the left document moved through as it was awaited" do
    session.visit('http://a.test/a')
    session.execute_script("location = '/slow'; setTimeout(() => history.pushState(null, '', '/p'), 30)")
    expect(poll_until { session.evaluate_script('location.pathname') == '/slow' }).to be(true)
    expect(session.current_url).to eq('http://a.test/slow')
  end
end

RSpec.describe 'an app that sleeps as it answers a frame' do
  # The page's clock runs on as the frame's server takes its time, whatever planned the navigation: a timer's as a script's.
  # Chrome 159, Firefox 162 (2026-12-28): the frame at 400 ms, the timer beside it at 200. (…given what a loaded machine's
  # scripts and threads add to a clock that runs by the time the server really takes)
  it "takes its time where a timer of the page's navigated the frame" do
    page    = <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><iframe id="frame" name="target" src="/form"></iframe><a id="link" href="/slow" target="target">go</a>
    HTML
    app     = lambda {|env|
      sleep 0.3 if env['PATH_INFO'] == '/slow'
      [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/' ? page : '<!DOCTYPE html><meta charset="utf-8"><form action="/slow"></form>']]
    }
    session = simulated_session(app)
    times   = ['frame.contentWindow.location = "/slow"', 'frame.contentDocument.forms[0].submit()', 'link.click()', 'frame.src = "/slow"'].map {|navigate|
      session.visit '/'
      session.evaluate_async_script(<<~JS)
        const done = arguments[0], start = performance.now(), times = [];
        const at = () => times.push(performance.now() - start);
        frame.onload = () => { at(); done(times); };
        setTimeout(at, 200);
        setTimeout(() => { #{navigate} }, 100);
      JS
    }
    expect(times).to all(match([be_within(90).of(200), be_between(390, 550)]))
  end

  # (…and another frame's navigation beside it is no later for that)
  {
    "a timer's after it" => ["setTimeout(() => { two.contentWindow.location = '/fast'; }, 150)", ['two', 200]],
    'the same task'      => ["setTimeout(() => { two.contentWindow.location = '/fast'; }, 100)", ['two', 100]]
  }.each do |name, (navigate, two)|
    it "takes its time where another frame is navigated meanwhile: #{name}" do
      page    = '<!DOCTYPE html><meta charset="utf-8"><iframe id="one"></iframe><iframe id="two"></iframe>'
      session = simulated_session(lambda {|env|
        sleep 0.3 if env['PATH_INFO'] == '/slow'
        [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/' ? page : '']]
      })
      session.visit '/'
      times = session.evaluate_async_script(<<~JS).to_h {|frame, at| [frame, at] }
        const done = arguments[0], start = performance.now(), times = [];
        const at = (name) => times.push([name, performance.now() - start]);
        for (const frame of [one, two]) frame.onload = () => at(frame.id);
        setTimeout(at, 200, 'timer');
        setTimeout(() => { one.contentWindow.location = '/slow'; }, 100);
        #{navigate};
        setTimeout(() => done(times), 800);
      JS
      expect(times['timer']).to be_within(90).of(200)
      expect(times['one']).to be_between(390, 550)
      expect(times[two[0]]).to be_between(two[1] - 50, 380)
    end
  end

  # Any number of them side by side, each landing as its own server answers; one a later navigation of the frame, a `stop()` or
  # its removal ended asked for all the same, and landing nowhere. Chrome 159 and Firefox 162, 2026-12-29: `/s300` a server that
  # takes 300 ms, `name: ms` a frame's load, within 20 ms of these in both.
  {
    'of three frames'                  => [
      "at(100, () => go(one, '/s400')); at(150, () => go(two, '/s200')); at(200, () => go(three, '/s200'))",
      %w[/s400 /s200 /s200],
      {two: 350, three: 400, one: 500}
    ],
    'of three navigated in one task'   => [
      "at(100, () => { go(one, '/s400'); go(two, '/s300'); go(three, '/s100'); })",
      %w[/s400 /s300 /s100],
      {three: 200, two: 400, one: 500}
    ],
    'of one navigated twice more'      => [
      "at(100, () => { go(one, '/s400'); go(two, '/s400'); }); at(200, () => go(one, '/s300')); at(300, () => go(one, '/s250'))",
      %w[/s400 /s400 /s300 /s250],
      {two: 500, one: 550}
    ],
    'of one reloaded beside another'   => [
      "at(100, () => go(two, '/s200')); at(400, () => { two.contentWindow.location.reload(); go(three, '/s100'); })",
      %w[/s200 /s200 /s100],
      [[:two, 300], [:three, 500], [:two, 600]]
    ],
    "of a frame's own form"            => [
      "at(100, () => { one.contentDocument.body.innerHTML = '<form action=\"/s300\"></form>'; one.contentDocument.forms[0].submit(); go(two, '/s200'); })",
      %w[/s300 /s200],
      {two: 300, one: 400}
    ],
    'of one stopped'                   => [
      "at(100, () => { go(one, '/s300'); go(two, '/s300'); }); at(200, () => one.contentWindow.stop())",
      %w[/s300 /s300],
      {two: 400}
    ],
    'of one removed'                   => [
      "at(100, () => { go(one, '/s300'); go(two, '/s300'); }); at(200, () => one.remove())",
      %w[/s300 /s300],
      {two: 400}
    ]
  }.each do |name, (script, requests, loads)|
    it "takes its time beside others: #{name}" do
      asked   = []
      page    = '<!DOCTYPE html><meta charset="utf-8"><iframe id="one"></iframe><iframe id="two"></iframe><iframe id="three"></iframe>'
      session = simulated_session(lambda {|env|
        asked << env['PATH_INFO'] unless env['PATH_INFO'] == '/'
        sleep Regexp.last_match(1).to_i / 1000.0 if env['PATH_INFO'] =~ %r{\A/s(\d+)}
        [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/' ? page : '']]
      })
      session.visit '/'
      times = session.evaluate_async_script(<<~JS)
        const done = arguments[0], start = performance.now(), times = [];
        for (const frame of [one, two, three]) frame.onload = () => times.push([frame.id, performance.now() - start]);
        const at = (ms, run) => setTimeout(run, ms), go = (frame, url) => { frame.contentWindow.location = url; };
        #{script};
        setTimeout(() => done(times), 800);
      JS
      expect(asked).to eq(requests)
      # (…the driver's own time over the navigations its clock's too)
      expect(times.map(&:first)).to eq(loads.map {|frame, _| frame.to_s })
      expect(times.map(&:last)).to match(loads.map {|_, ms| be_between(ms - 5, ms + 90) })
    end
  end

  # (…and the page navigates on at once, its own timers running until its next document is there and the frame loading no more)
  ["location = '/next'", 'document.forms[0].submit()'].each do |leave|
    it "holds no navigation of the page's: #{leave}" do
      heard   = []
      session = simulated_session(lambda {|env|
        heard << (env['QUERY_STRING'].empty? ? env['PATH_INFO'] : env['QUERY_STRING']) unless env['PATH_INFO'] == '/'
        sleep({'/frame' => 0.5, '/next' => 0.1}.fetch(env['PATH_INFO'], 0))
        [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/' ? '<!DOCTYPE html><meta charset="utf-8"><iframe id="one"></iframe><form action="/next"></form>' : '']]
      })
      session.visit '/'
      session.execute_script(<<~JS)
        const say = (what) => navigator.sendBeacon('/say?' + what);
        one.onload = () => say('load');
        setTimeout(() => { one.contentWindow.location = '/frame'; }, 100);
        setTimeout(() => { #{leave}; }, 200);
        setTimeout(say, 250, 'timer');
        setTimeout(say, 400, 'late');
      JS
      expect(poll_until { session.evaluate_script('location.pathname') == '/next' }).to be(true)
      expect(heard).to eq(%w[/frame /next timer])
    end
  end

  # (…nor does a page that navigates a frame again and again, faster than its server answers, nest each in the last)
  it 'ends where a timer navigates the frame before each answer' do
    session = simulated_session(lambda {|env|
      sleep 0.1 if env['PATH_INFO'] == '/slow'
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><iframe id="one"></iframe>']]
    })
    session.visit '/'
    loads = session.evaluate_async_script(<<~JS)
      const done = arguments[0];
      let begun = 0, loads = 0;
      one.onload = () => { loads++; };
      const timer = setInterval(() => { if (++begun === 6) clearInterval(timer); one.contentWindow.location = '/slow'; }, 50);
      setTimeout(() => done(loads), 800);
    JS
    expect(loads).to eq(1)
  end

  # (…a command waits for the frames navigated by its end, and for no more: not for those a frame that reloads itself begins
  # after, nor for a response that will make nothing)
  it 'waits for no frame that is never done' do
    session = simulated_session(lambda {|env|
      sleep 0.1 if env['PATH_INFO'] == '/slow'
      page = env['PATH_INFO'] == '/slow' ? '<script>setTimeout(() => location.reload(), 20)</script>' : '<iframe id="one"></iframe><button>go</button>'
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8">', page]]
    })
    session.visit '/'
    session.execute_script("one.contentWindow.location = '/slow'")
    before = session.evaluate_script('performance.now()')
    session.click_button 'go'
    expect(session.evaluate_script('performance.now()') - before).to be < 1000
  end

  it 'waits for no frames navigated again and again side by side' do
    session = simulated_session(lambda {|env|
      sleep 0.1 if env['PATH_INFO'] == '/slow'
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><iframe id="one"></iframe><iframe id="two"></iframe><button>go</button>']]
    })
    session.visit '/'
    session.execute_script(<<~JS)
      const go = (frame) => { frame.contentWindow.location = '/slow'; };
      setInterval(go, 150, one);
      setTimeout(() => setInterval(go, 150, two), 75);
    JS
    before = session.evaluate_script('performance.now()')
    session.click_button 'go'
    session.has_css?('#none', wait: 0.2)
    expect(session.evaluate_script('performance.now()') - before).to be < 2000
  end

  {
    'navigated on' => "one.contentWindow.location = '/next'",
    'removed'      => 'one.remove()'
  }.each do |what, script|
    it "waits for no response of a frame #{what}" do
      session = simulated_session(lambda {|env|
        sleep 1.5 if env['PATH_INFO'] == '/slow'
        [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><iframe id="one"></iframe>']]
      })
      session.visit '/'
      session.execute_script("one.contentWindow.location = '/slow'; setTimeout(() => { #{script} }, 50)")
      expect(session.evaluate_script('performance.now()')).to be < 1000
    end
  end

  it "navigates the page though the body of a frame's response raises as it is closed" do
    body = Class.new {
      def each = yield('')
      def close = raise('close!')
    }
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'text/html'}, [env['PATH_INFO'], '<iframe id="one"></iframe>']] unless env['PATH_INFO'] == '/slow'

      sleep 0.3
      [200, {'content-type' => 'text/html'}, body.new]
    })
    session.visit '/'
    session.execute_script("one.contentWindow.location = '/slow'; setTimeout(() => { location = '/next' }, 100)")
    expect(session).to have_text('/next')
  end
end
