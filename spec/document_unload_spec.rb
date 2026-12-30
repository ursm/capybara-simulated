require 'capybara/simulated'
require_relative 'support/every_host_local'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'
require_relative 'support/engine_global'
require_relative 'support/page_clocks'

# HTML "unload a document and its descendants": a navigation that replaces the page's document fires its `pagehide`
# and `unload` — and its frames' — while its realms still live, so what their handlers do (a beacon, a storage write)
# is done. (The page's own teardown never ran: only a frame's, and a closed window's.)
RSpec.describe 'unloading the page as a navigation replaces it', engine_global: true do
  it "runs the page's and its frames' pagehide and unload handlers" do
    beacons = []
    app = lambda do |env|
      beacons << env['PATH_INFO'] if env['REQUEST_METHOD'] == 'POST'
      body = case env['PATH_INFO']
             when '/a' then <<~HTML
               <iframe src="/frame"></iframe><script>
                 addEventListener('pagehide', (e) => { localStorage.setItem('pagehide', String(e.persisted)) });
                 addEventListener('unload', () => navigator.sendBeacon('/page-unload', 'x'));
               </script>
             HTML
             when '/frame' then "<script>addEventListener('unload', () => navigator.sendBeacon('/frame-unload', 'x'))</script>"
             else '<p>after</p>'
             end
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/a'
    s.execute_script("location = '/after'")
    poll_until { s.evaluate_script('location.pathname') == '/after' && beacons.size == 2 }

    expect(beacons.sort).to eq(%w[/frame-unload /page-unload])
    expect(s.evaluate_script("localStorage.getItem('pagehide')")).to eq('false')
    s.visit '/a'
    beacons.clear
    s.visit '/after'
    poll_until { beacons.size == 2 }

    expect(beacons.sort).to eq(%w[/frame-unload /page-unload])
  end

  # …asked first whether it may be (HTML "navigate": "check if unloading is canceled"), before its next document is
  # fetched — `beforeunload` at it, then at its frames' — a handler's navigation ignored meanwhile; and the navigation
  # goes on whatever a handler says, as one who confirmed the prompt would have it.
  it "asks the page and its frames whether they may be unloaded before the navigation's fetch" do
    events = []
    app = lambda do |env|
      events << "fetch #{env['PATH_INFO']}" unless env['PATH_INFO'] == '/frame'
      body = case env['PATH_INFO']
             when '/a' then <<~HTML
               <iframe src="/frame"></iframe><script>
                 addEventListener('beforeunload', (e) => {
                   navigator.sendBeacon('/beacon-page-beforeunload');
                   location.href = '/evil';
                   e.preventDefault();
                 });
               </script>
             HTML
             when '/frame' then "<script>addEventListener('beforeunload', () => navigator.sendBeacon('/beacon-frame-beforeunload'))</script>"
             else env['PATH_INFO']
             end
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/a'
    events.clear
    s.visit '/b'

    expect(events).to eq(['fetch /beacon-page-beforeunload', 'fetch /beacon-frame-beforeunload', 'fetch /b'])
    expect(s).to have_current_path('/b')
  end

  # …as a traversal applies its step, what a handler does to the session history ignored: the step stands (Chrome and
  # Firefox: back to /a, forward to /b again).
  it "asks the page as a traversal applies its step, which its handlers do not move" do
    app = lambda do |env|
      body = env['PATH_INFO'] == '/b' ? "<script>addEventListener('beforeunload', () => history.pushState(null, '', '/pushed'))</script>b" : 'a'
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/a'
    s.visit '/b'
    s.go_back
    expect(s).to have_current_path('/a')
    s.go_forward
    expect(s).to have_current_path('/b')
  end

  # …and a frame's, as a traversal applies a step that makes its document again, the same way (Chrome and Firefox: back
  # to /f1, forward to /f2 again).
  it "asks a frame as a traversal applies its step, which its handlers do not move" do
    app = lambda do |env|
      body = case env['PATH_INFO']
             when '/top' then '<iframe src="/f1"></iframe>'
             when '/f2' then "<script>addEventListener('beforeunload', () => history.pushState(null, '', '/f2-pushed'))</script>f2"
             else 'f1'
             end
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/top'
    s.execute_script("frames[0].location = '/f2'")
    poll_until { s.evaluate_script('frames[0].location.pathname') == '/f2' }
    s.go_back
    poll_until { s.evaluate_script('frames[0].location.pathname') == '/f1' }
    s.go_forward

    expect(poll_until { s.evaluate_script('frames[0].location.pathname').then {|p| p if p == '/f2' } }).to eq('/f2')
  end

  # …once: a traversal to its about:blank entry, made as a navigation to it is, asks it no second time.
  it "asks a frame once as a traversal goes to its about:blank entry" do
    beacons = []
    app = lambda do |env|
      beacons << env['PATH_INFO'] if env['REQUEST_METHOD'] == 'POST'
      body = env['PATH_INFO'] == '/top' ? '<iframe src="/f1"></iframe>' : "<script>addEventListener('beforeunload', () => navigator.sendBeacon('/bu-f1'))</script>f1"
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/top'
    s.execute_script("frames[0].location = 'about:blank'")
    poll_until { s.evaluate_script('frames[0].location.href') == 'about:blank' }
    s.go_back
    poll_until { s.evaluate_script('frames[0].location.pathname') == '/f1' }
    beacons.clear
    s.go_forward
    poll_until { s.evaluate_script('frames[0].location.href') == 'about:blank' }

    expect(beacons).to eq(%w[/bu-f1])
  end

  # …and a hyperlink or a form a handler navigates it with ignored, as a `location` navigation is — not taken once the
  # navigation asking it ends in no document (a 204), whose page stays (Chrome and Firefox request neither).
  it "ignores a hyperlink or a form a beforeunload handler navigates the page with" do
    seen = []
    app = lambda do |env|
      seen << env['PATH_INFO']
      next [204, {}, []] if env['PATH_INFO'] == '/nc'

      body = <<~HTML
        <a id="l" href="/evil-link">l</a><a id="h" href="#x">h</a><form id="f" action="/evil-form" method="post"></form>
        <script>addEventListener('beforeunload', () => { h.click(); l.click(); f.submit() })</script>
      HTML
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/a'
    s.execute_script("location.href = '/nc'")
    s.execute_script('setTimeout(() => window.settled = true, 50)')
    poll_until { s.evaluate_script('window.settled === true') }

    expect(seen).to eq(%w[/a /nc])
    expect(s.evaluate_script('location.hash')).to eq('')
  end

  # …and the entry a beforeunload handler pushes as a navigation begins is the session history's: "navigate" asks the
  # document on the traversal queue before the fetch, the entry finalized long before the navigation's (HTML "finalize
  # a same-document navigation") — a pop-up's as the page's (Chrome 156: the step kept, back goes to it, measured
  # 2026-11-01).
  {'the page' => '', 'a pop-up' => 'w.'}.each do |which, on|
    it "keeps the entry #{which}'s beforeunload handler pushes as a navigation begins" do
      app = lambda do |env|
        body = env['PATH_INFO'] == '/a' ? "<script>addEventListener('beforeunload', () => history.pushState(null, '', '/pushed'))</script>a" : env['PATH_INFO']
        [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
      end
      s = simulated_session(app)
      s.visit '/a'
      unless on.empty?
        s.execute_script("window.w = open('/a')")
        poll_until { s.evaluate_script('w.document.readyState') == 'complete' }
      end
      s.execute_script("#{on}location = '/b'")
      poll_until { s.evaluate_script("#{on}location.pathname") == '/b' }

      expect(s.evaluate_script("#{on}history.length")).to eq(3)
      s.execute_script("#{on}history.back()")
      poll_until { s.evaluate_script("#{on}location.pathname") != '/b' }
      expect(s.evaluate_script("#{on}location.pathname")).to eq('/pushed')
    end
  end

  # …and a frame's: the entries its beforeunload handler pushes — the frame's own, and its parent's — come before the
  # entry of the navigation that asked it, which its response finalizes after (HTML "navigate"; Chrome 156, Firefox 159
  # and the spec agree, measured 2026-11-01: back goes to both pushed entries, then to the frame's first document).
  {'an http(s) URL' => "'/next'", 'a blob: URL' => "URL.createObjectURL(new Blob(['next'], {type: 'text/html'}))"}.each do |what, to|
    it "keeps the entries a frame's beforeunload handler pushes before its navigation's to #{what}" do
      app = lambda do |env|
        body = case env['PATH_INFO']
               when '/uf' then "<script>addEventListener('beforeunload', () => { history.pushState(null, '', '/uf?bu'); parent.history.pushState(null, '', '/?parent-bu'); });</script>uf"
               when '/next' then 'next'
               else '<iframe id="f" src="/uf"></iframe>'
               end
        [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
      end
      s = simulated_session(app)
      s.visit '/'
      s.execute_script("f.contentWindow.location = #{to}")
      poll_until { s.evaluate_script('f.contentWindow.document.body?.textContent') == 'next' }
      expect(s.evaluate_script('history.length')).to eq(4)
      at = -> { s.evaluate_script('[location.pathname + location.search, f.contentWindow.location.pathname + f.contentWindow.location.search]') }
      steps = Array.new(3) do
        was = at.call
        s.execute_script('history.back()')
        poll_until { at.call != was }
        at.call
      end
      expect(steps).to eq([['/?parent-bu', '/uf?bu'], ['/', '/uf?bu'], ['/', '/uf']])
    end
  end

  # …its unload counter raised as it unloads (HTML): a navigation, a document.write, a dialog of a handler ignored, and
  # what one does to the session history too — its entry, and the URL, the next document's by now — its document hidden
  # after its pagehide (Chrome: pagehide visible, visibilitychange hidden, unload hidden).
  it "ignores what a teardown handler would do to the next document, and hides its own" do
    app = lambda do |env|
      body = case env['PATH_INFO']
             when '/a' then <<~HTML
               <script>
                 const log = [];
                 addEventListener('pagehide', () => { log.push('pagehide ' + document.visibilityState); document.open(); document.write('written'); document.close() });
                 addEventListener('visibilitychange', () => log.push('visibilitychange ' + document.visibilityState));
                 addEventListener('unload', () => {
                   log.push('unload ' + document.visibilityState, 'confirm ' + confirm('c'), 'body ' + document.getElementById('t')?.textContent);
                   history.pushState(null, '', '/pushed');
                   location.hash = 'h';
                   location.href = '/evil';
                   localStorage.setItem('log', JSON.stringify(log));
                 });
               </script><p id="t">a</p>
             HTML
             else env['PATH_INFO']
             end
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/a'
    s.visit '/b'

    expect(s.evaluate_script('[location.href, document.body.textContent, history.length]')).to eq(['http://www.example.com/b', '/b', 2])
    expect(JSON.parse(s.evaluate_script("localStorage.getItem('log')"))).to eq(
      ['pagehide visible', 'visibilitychange hidden', 'unload hidden', 'confirm false', 'body a']
    )
    s.go_back
    expect(s).to have_current_path('/a')
  end

  # …as a frame's document is: its own handler re-navigating it is ignored, the navigation unloading it the one that wins
  # (Chrome).
  it "ignores a frame's teardown handler navigating the frame" do
    app = lambda do |env|
      body = case env['PATH_INFO']
             when '/top' then '<iframe src="/f1"></iframe>'
             when '/f1' then "<script>addEventListener('unload', () => { location.href = '/evil' })</script>f1"
             else env['PATH_INFO']
             end
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/top'
    s.execute_script("document.querySelector('iframe').src = '/f2'")
    poll_until { s.evaluate_script('frames[0].location.pathname') == '/f2' }
    s.execute_script('setTimeout(() => window.settled = true, 50)')
    poll_until { s.evaluate_script('window.settled === true') }

    expect(s.evaluate_script('frames[0].location.pathname')).to eq('/f2')
  end

  # The documents are asked, and then unloaded, each before its frames', which go in the order they were made — wherever
  # their containers are in the tree — as Chrome 159 and Firefox 162 both have it (measured 2026-12-24). HTML asks them in
  # tree order ("checking if unloading is canceled", "descendant navigables") and unloads each after its frames' ("unload a
  # document and its descendants").
  it 'asks and unloads each document before its frames, those in the order they were made' do
    log = <<~JS
      const log = (s) => localStorage.setItem('log', (localStorage.getItem('log') || '') + s + ' ');
      addEventListener('beforeunload', () => log('beforeunload:' + name));
      addEventListener('unload', () => log('unload:' + name));
    JS
    app = lambda do |env|
      body = case env['PATH_INFO']
             when '/top' then <<~HTML
               <div id="first"></div><script>
                 #{log}
                 const b = document.createElement('iframe');
                 b.name = 'b';
                 b.src = '/frame';
                 b.onload = () => {
                   const a = document.createElement('iframe');
                   a.name = 'a';
                   a.src = '/outer';
                   a.onload = () => { window.ready = true };
                   document.getElementById('first').append(a);
                 };
                 document.body.append(b);
               </script>
             HTML
             when '/outer' then %(<iframe name="c" src="/frame"></iframe><script>#{log}</script>)
             when '/frame' then "<script>#{log}</script>"
             else env['PATH_INFO']
             end
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/top'
    s.execute_script("name = 'top'; localStorage.removeItem('log')")
    poll_until { s.evaluate_script('window.ready === true') }
    s.visit '/after'

    expect(s.evaluate_script("localStorage.getItem('log')").split).to eq(
      %w[
        beforeunload:top
        beforeunload:b
        beforeunload:a
        beforeunload:c
        unload:top
        unload:b
        unload:a
        unload:c
      ]
    )
  end

  # A frame the page's own `pagehide` handler removes is unloaded as it goes, one it adds with the rest (Chrome, Firefox).
  it "unloads a frame the page's pagehide handler removes as it does, and one it adds in its turn" do
    log = "const log = (s) => localStorage.log = (localStorage.log || '') + s + ' '; addEventListener('pagehide', () => log(name));"
    app = lambda do |env|
      body = case env['PATH_INFO']
             when '/top' then <<~HTML
               <iframe name="a" src="/f"></iframe><iframe name="b" src="/f"></iframe><script>
                 #{log}
                 addEventListener('pagehide', () => {
                   document.querySelector('[name=a]').remove();
                   const z = document.body.appendChild(document.createElement('iframe'));
                   z.contentWindow.addEventListener('pagehide', () => log('z'));
                   log('done');
                 });
               </script>
             HTML
             when '/f' then "<script>#{log}</script>"
             else env['PATH_INFO']
             end
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/top'
    s.execute_script("name = 'top'")
    s.visit '/after'
    expect(s.evaluate_script('localStorage.log').split).to eq(%w[top a done b z])
  end

  # A frame whose own `beforeunload` handler removes it as the page is asked is destroyed once its handlers are done
  # (HTML "destroy a child navigable"; its realm could not go with its script on the stack): its browsing context is
  # discarded by the time the page is unloaded, and none of its own teardown fires.
  it "destroys a frame its own beforeunload handler removed once the prompt has asked it" do
    app = lambda do |env|
      body = case env['PATH_INFO']
             when '/top' then <<~HTML
               <iframe src="/frame"></iframe><script>
                 addEventListener('load', () => { window.held = frames[0] });
                 addEventListener('unload', () => localStorage.setItem('closed', String(window.held.closed)));
               </script>
             HTML
             when '/frame' then <<~HTML
               <script>
                 addEventListener('beforeunload', () => parent.document.querySelector('iframe').remove());
                 addEventListener('unload', () => localStorage.setItem('frame-unload', 'fired'));
               </script>
             HTML
             else env['PATH_INFO']
             end
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{body}"]]
    end
    s = simulated_session(app)
    s.visit '/top'
    poll_until { s.evaluate_script('window.held !== undefined') }
    s.execute_script("localStorage.clear()")
    s.visit '/after'

    expect(s.evaluate_script("[localStorage.getItem('closed'), localStorage.getItem('frame-unload')]")).to eq(['true', nil])
  end

  # A walk a call left open — its `finally` never run, as a termination skips it — is ended as the call returns: the
  # document it was asking navigates again.
  # A frame whose unloading has begun — its own frames' unloaded first — and whose container a handler of one of those
  # removes is destroyed with the rest of the tree: its removal leaves it to the unload under way, which skips its own
  # teardown events (its document destroyed, not unloaded) but not its destruction.
  it 'destroys a frame whose container a handler of its own frame removed as the tree unloads' do
    pages = {
      '/top'   => '<iframe src="/r"></iframe>',
      '/r'     => '<iframe src="/a"></iframe>',
      '/a'     => '<iframe src="/c"></iframe>',
      '/c'     => "<script>addEventListener('unload', () => parent.frameElement.remove())</script>"
    }
    app = ->(env) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{pages[env['PATH_INFO']] || env['PATH_INFO']}"]] }
    s = simulated_session(app)
    s.visit '/top'
    poll_until { s.evaluate_script("!!(frames[0] && frames[0].frames[0] && frames[0].frames[0].frames[0] && frames[0].frames[0].frames[0].document.readyState === 'complete')") }
    s.execute_script('window.held = frames[0].frames[0]')
    s.execute_script("document.querySelector('iframe').src = '/x'")
    poll_until { s.evaluate_script('frames[0].location.pathname') == '/x' }

    expect(s.evaluate_script('window.held.closed')).to be(true)
  end

  # …but not one under way below it: a frame navigation a timer runs unloads its tree in a loop step, entering V8 with no
  # call of the host's around it, and a host call its handlers reach failing within it ends none of that walk.
  it "ends no walk a failing call did not begin, the frames' unload going on" do
    beacons = []
    log = ->(n) { "<script>addEventListener('unload', () => navigator.sendBeacon('/log/#{n}'))</script>" }
    pages = {
      '/top' => '<iframe src="/a"></iframe>',
      '/a'   => %(<iframe src="/c1"></iframe><iframe src="/c2"></iframe>#{log.('a')}),
      '/c1'  => "#{log.('c1')}<script>addEventListener('unload', () => new BroadcastChannel('fail-inside').postMessage(1))</script>",
      '/c2'  => log.('c2')
    }
    app = lambda do |env|
      beacons << env['PATH_INFO'].delete_prefix('/log/') if env['REQUEST_METHOD'] == 'POST'
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{pages[env['PATH_INFO']] || env['PATH_INFO']}"]]
    end
    s = simulated_session(app)
    s.visit '/top'
    poll_until { s.evaluate_script("!!(frames[0] && frames[0].frames.length === 2 && frames[0].frames[1].document.readyState === 'complete')") }
    browser = s.driver.instance_variable_get(:@browser)
    runtime = browser.instance_variable_get(:@runtime)
    # (…a host call the post reaches making a call of its own that fails)
    failed = 0
    browser.singleton_class.prepend(Module.new {
      define_method(:broadcast_to_workers) do |name, *args|
        if name == 'fail-inside'
          failed += 1
          runtime.call('__csimNoSuchFunction') rescue nil
        end
        super(name, *args)
      end
    })
    s.execute_script("setTimeout(() => { document.querySelector('iframe').srcdoc = '<p>next</p>' }, 50)")
    poll_until { s.evaluate_script("document.querySelector('iframe').contentDocument.body.textContent") == 'next' && beacons.size == 3 }

    expect(failed).to eq(1)
    expect(beacons.sort).to eq(%w[a c1 c2])
  end

  # …nor does an event-loop step: a timer navigating a frame whose teardown handler runs away, terminated by the call
  # timeout, leaves no unload counter of that frame raised — its next navigation goes ahead.
  %w[beforeunload unload].each do |event|
    it "lets a frame navigate again after a loop step terminated in its #{event} handler" do
      stub_const('Capybara::Simulated::V8Runtime::CALL_TIMEOUT_MS', 1000)
      pages = {
        '/top' => '<iframe src="/f"></iframe>',
        '/f'   => "<script>addEventListener('#{event}', () => { if (!top.halt) for (;;) {} })</script>"
      }
      app = ->(env) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{pages[env['PATH_INFO']] || env['PATH_INFO']}"]] }
      s = simulated_session(app)
      s.visit '/top'
      poll_until { s.evaluate_script("!!(frames[0] && frames[0].location.pathname === '/f' && frames[0].document.readyState === 'complete')") }
      s.execute_script("window.f = document.querySelector('iframe'); setTimeout(() => { f.srcdoc = '<p>x</p>' }, 20)")
      expect {
        3.times { s.evaluate_script('1') }
      }.to raise_error(RustyRacer::ScriptTerminatedError)
      s.execute_script("top.halt = true; f.removeAttribute('srcdoc'); f.src = '/h'")
      poll_until { (s.evaluate_script('frames[0].location.pathname') rescue nil) == '/h' }

      expect(s.evaluate_script('frames[0].location.pathname')).to eq('/h')
    end
  end

  # A navigation the page begins as it is hidden goes on from the document that replaces it, once that has loaded: over
  # HTML, whose ongoing navigation is past being replaced by then. Chrome 159 and Firefox 162, 2026-12-25 — left by a
  # link, a location or a visit; a form's submission, a timer's and a frame's own go nowhere, as the text has it, and so
  # does what a page being reloaded begins, which one of the two alone follows.
  describe 'navigating as it is hidden' do
    let(:requests) { [] }

    # The page left for `/next`, `script` run at its `event`.
    def leave(script, event: 'pagehide', target: 'window', by: "location = '/next'", frame: false)
      page = <<~HTML
        <form id=f action="/target"></form>
        <script>#{target}.addEventListener('#{event}', () => { #{script} }, {once: true})</script>
      HTML
      session = simulated_session(lambda {|env|
        requests << env['PATH_INFO']
        body = case env['PATH_INFO']
               when '/page' then "#{page unless frame == true}#{'<iframe name=f src="/leaves"></iframe>' if frame}"
               when '/leaves' then frame == true ? page : 'beside'
               else "<script>addEventListener('load', () => sessionStorage.setItem('loaded', (sessionStorage.getItem('loaded') || '') + location.pathname))</script>"
               end
        [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8>#{body}"]]
      })
      session.visit '/page'
      requests.clear
      block_given? ? yield(session) : session.execute_script(by)
      session.evaluate_async_script('setTimeout(arguments[0], 50)')
      session
    end

    {
      '`location`'          => ["location = '/target'", {}],
      '`location.replace()`' => ["location.replace('/target')", {}],
      "`open()` of '_self'" => ["open('/target', '_self')", {}],
      'its visibility'      => ["location = '/target'", {event: 'visibilitychange', target: 'document'}],
      'the last of two'     => ["location = '/first'; location = '/target'", {}]
    }.each do |name, (script, how)|
      it "goes on to it from the next document, loaded: #{name}" do
        session = leave(script, **how)
        expect([session.current_path, requests]).to eq(['/target', %w[/next /target]])
        expect(session.evaluate_script("sessionStorage.getItem('loaded')")).to eq('/next/target')
      end
    end

    it 'goes on to it where a visit left the page' do
      session = leave("location = '/target'") {|s| s.visit '/next' }
      expect([session.current_path, requests]).to eq(['/target', %w[/next /target]])
    end

    it 'goes nowhere by a form, a timer or a reload' do
      expect(leave("document.getElementById('f').submit()").current_path).to eq('/next')
      expect(leave("setTimeout(() => { location = '/target' })").current_path).to eq('/next')
      expect(leave("location = '/target'", by: 'location.reload()').current_path).to eq('/page')
    end

    it "goes on to a `blob:` URL's document, made as it was" do
      session = leave("location = URL.createObjectURL(new Blob(['<p>blob'], {type: 'text/html'}))")
      expect(session.text).to eq('blob')
    end

    it "goes on to it by a frame's script too, called as the page hides" do
      expect(leave("f.eval('top.location = \"/target\"')", frame: :beside).current_path).to eq('/target')
    end

    # (…to the document it is left for, once)
    it 'makes no second document of the one the page is left for' do
      session = leave("location = '/next'")
      expect([session.current_path, requests]).to eq(['/next', %w[/next]])
    end

    # (…another site's in both; another port's Chrome goes on from, the text and Firefox not)
    it 'goes nowhere from the document of another origin', :app_answers_every_host do
      %w[http://other.test/next http://www.example.com:81/next].each do |url|
        expect(leave("location = 'http://www.example.com/target'", by: "location = '#{url}'").current_url).to eq(url)
      end
    end

    it "goes nowhere in a frame" do
      session = leave("location = '/target'", by: "f.location = '/next'", frame: true)
      expect(session.evaluate_script('f.location.pathname')).to eq('/next')
    end

    # (…and the window it is in is answered, though no navigation is: Chrome, Firefox)
    it "answers `open()` of '_self' with its window" do
      %w[pagehide beforeunload].each do |event|
        session = leave("sessionStorage.setItem('own', open('/target', '_self') === window)", event: event)
        expect(session.evaluate_script("sessionStorage.getItem('own')")).to eq('true')
      end
    end
  end

  # Chrome 159 and Firefox 162: a navigated frame's document has no more of its unload's events once a handler of it removed
  # the frame, or the one that one is in.
  {
    'pagehide'         => ['f.remove()', %w[pagehide]],
    'visibilitychange' => ['f.remove()', %w[pagehide visibilitychange]],
    'its container’s'  => ['o.remove()', %w[pagehide]]
  }.each do |where, (remove, fired)|
    it "ends the unload of a frame removed in it: #{where}" do
      app = ->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset=utf-8><body>']] }
      s = simulated_session(app)
      s.visit '/'
      s.evaluate_async_script(<<~JS)
        window.L = [];
        const o = document.body.appendChild(document.createElement('iframe')), f = o.contentDocument.createElement('iframe');
        f.src = '/one';
        f.onload = () => {
          f.onload = null;
          const w = f.contentWindow, on = #{(where == 'visibilitychange' ? where : 'pagehide').to_json};
          for (const [target, type] of [[w, 'pagehide'], [w.document, 'visibilitychange'], [w, 'unload']]) {
            target.addEventListener(type, () => { L.push(type); if (type === on) #{remove}; });
          }
          w.location = '/two';
          setTimeout(arguments[0], 200);
        };
        o.contentDocument.body.append(f);
      JS
      expect(s.evaluate_script('L')).to eq(fired)
    end
  end

  it 'ends a walk a failed call left open' do
    app = ->(env) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{env['PATH_INFO']}"]] }
    s = simulated_session(app)
    s.visit '/a'
    expect {
      s.execute_script("const walk = __dom.promptWalk(0, false); __dom.walkNext(walk); throw new Error('left open')")
    }.to raise_error(/left open/)
    s.execute_script("location.href = '/b'")
    poll_until { s.evaluate_script('location.pathname') == '/b' }

    expect(s).to have_current_path('/b')
  end

  # …and a synchronous host wait a terminated script was inside — no `finally` of its ran to end it — which kept the
  # agent's script turn open for good: the time between the host's polls counted twice, once on the virtual clock and
  # once as script time.
  it 'ends a host wait a failed call left open' do
    app = ->(env) { [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=utf-8><body>#{env['PATH_INFO']}"]] }
    s = simulated_session(app)
    s.visit '/a'
    expect {
      s.execute_script("__dom.agentWait(true); throw new Error('left open')")
    }.to raise_error(/left open/)
    ran = time_in_scripts(s)
    s.execute_script('window.d0 = Date.now()')
    sleep 0.5

    expect(s.evaluate_script('Date.now() - d0')).to be_between(499, 501 + ran.call)
  end
end
