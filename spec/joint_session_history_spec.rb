# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The page's session history is ONE joint history of it and its frames (HTML §7.4.1, session_history.rs): a frame's
# navigation is a step of the page's — its `history.length` one more — and a traversal by a step, whichever navigable's
# `history` asks for it, moves whichever navigable's entry the step is. Chrome, measured 2026-10-24 (a page at /top
# with a frame at /f1, after the page's load):
#   frame to /f2         → length 2
#   page's back          → the frame at /f1, the page staying
#   page's forward       → the frame at /f2
#   frame's back         → the frame at /f1
#   frame's pushState    → length 2 (the forward step dropped)
#   page's pushState     → length 3
#   back                 → the page's popstate, at /top again, the frame staying
#   back                 → the frame back to /f1, same-document
RSpec.describe 'the joint session history' do
  let(:app) do
    lambda {|env|
      next [204, {}, []] if env['PATH_INFO'].start_with?('/204')

      body = case env['PATH_INFO']
             when '/top' then '<iframe src="/f1"></iframe><script>addEventListener("popstate", () => document.title += "P")</script>'
             when '/f1' then 'F1<script>addEventListener("popstate", () => parent.document.title += "F")</script>'
             when '/f2' then 'F2'
             when '/fb' then 'FB<script>if (!top.backed) { top.backed = 1; history.back() }</script>'
             when '/b' then 'B'
             else 'START'
             end
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    }
  end
  let(:session) { simulated_session(app) }

  def frame_path = session.evaluate_script('frames[0].location.pathname')
  def length = session.evaluate_script('history.length')

  # The traversals the tasks of a page being left ask for — run before the navigation that leaves it, the first moving its
  # frame planned for the host, the second waiting for it — applied in order where the page stays after all: the
  # navigation makes none (a 204), nor the one the same tasks planned after it.
  it 'applies the traversals a page asked for as it was left, past two navigations that made no document' do
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(frame_path).to eq('/f2')
    session.execute_script('frames[0].location = "/b"')
    expect(frame_path).to eq('/b')
    session.execute_script(<<~JS)
      setTimeout(() => {
        setTimeout(() => { history.back(); history.back(); }, 0);
        location.href = '/204b';
      }, 0);
      location.href = '/204a';
    JS
    session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 200))')
    expect(session.evaluate_script('location.pathname')).to eq('/top')
    expect(frame_path).to eq('/f1')
  end

  # …and the one a `javascript:` URL's script asked for, its document — which it waits for — not made after all, a
  # location the tasks due before it planned going first and making none (a 204).
  it 'applies a traversal its javascript: URL asked for where a location went first' do
    session.visit '/top'
    session.execute_script("history.pushState(null, '', '/top2'); setInterval(() => {}, 5)")
    session.execute_script(%q(location.href = "javascript:setTimeout(() => { location.href = '/204' }, 0); history.back(); '<title>K</title>'"))
    session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 200))')
    expect(session.evaluate_script('location.pathname')).to eq('/top')
  end

  # A frame's `history.back()` is a traversal of the traversable's, its task the top-level document's (HTML "append the
  # following session history traversal steps to traversable"): the frame removed before it runs, it is applied all the
  # same, the page's popstate to /a2. Chrome and Firefox, measured 2026-11-08 (csim-bench
  # rvtr-probe).
  [['at once', '', ''], ['a task later', 'setTimeout(() => ', ', 0)']].each do |(when_, open, close)|
    it "applies a frame's traversal the frame was removed #{when_} after asking" do
      session.visit '/top'
      session.execute_script("history.pushState(null, '', '/a1'); history.pushState(null, '', '/a2'); history.pushState(null, '', '/a3')")
      session.execute_script("frames[0].history.back(); #{open}document.querySelector('iframe').remove()#{close}")
      session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 200))')
      expect(session.evaluate_script('location.pathname')).to eq('/a2')
      session.go_back
      expect(session.evaluate_script('location.pathname')).to eq('/a1')
    end
  end

  # A navigation of a frame a traversal planned makes the document of again is ignored, its ongoing navigation
  # "traversal" (HTML "navigate"): its `src` set, or its `location`, in a task due as the traversal's ran — which the
  # traversal waits for, handed over at the event loop's navigation turn as a frame's navigations are. Chrome and Firefox,
  # measured 2026-11-08 (csim-bench rvtr-probe): the frame at /f2, /z never requested (at 30 ms both load /z).
  {'src' => "document.querySelector('iframe').src = '/z'", 'location' => "frames[0].location = '/z'"}.each do |what, navigate|
    it "ignores a frame's #{what} set while a traversal of it is planned" do
      paths = []
      logged = simulated_session(->(env) { paths << env['PATH_INFO']; app.call(env) })
      logged.visit '/top'
      logged.execute_script('frames[0].location = "/f2"')
      expect(logged.evaluate_script('frames[0].location.pathname')).to eq('/f2')
      logged.execute_script('frames[0].location = "/b"')
      expect(logged.evaluate_script('frames[0].location.pathname')).to eq('/b')
      logged.execute_script("history.back(); setTimeout(() => { #{navigate}; }, 0)")
      logged.evaluate_script('new Promise((resolve) => setTimeout(resolve, 200))')
      expect(logged.evaluate_script('frames[0].location.pathname')).to eq('/f2')
      expect(paths).not_to include('/z')
    end
  end

  # …and a hyperlink of the page's followed while a traversal of it is planned — the tasks of a page being left (a 204,
  # which leaves it where it was) running both — ignored as well: the page goes back.
  it 'ignores a link followed while a traversal of the page is planned' do
    links = simulated_session(lambda {|env|
      next [204, {}, []] if env['PATH_INFO'] == '/204'

      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><title>#{env['PATH_INFO']}</title><body><a id=a href=/c>c</a>"]]
    })
    links.visit '/top'
    links.visit '/b'
    links.execute_script("setTimeout(() => { history.back(); setTimeout(() => document.getElementById('a').click(), 0); }, 0); location.href = '/204'")
    links.evaluate_script('new Promise((resolve) => setTimeout(resolve, 200))')
    expect(links.evaluate_script('location.pathname')).to eq('/top')
  end

  it "counts a frame's navigation a step of the page's" do
    session.visit '/top'
    expect(length).to eq(1)
    session.execute_script('frames[0].location = "/f2"')
    expect(frame_path).to eq('/f2')
    expect(length).to eq(2)
  end

  it "takes the frame back on the page's back and forth on its forward" do
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(frame_path).to eq('/f2')
    session.execute_script('history.back()')
    expect(frame_path).to eq('/f1')
    expect(session.current_path).to eq('/top')
    session.execute_script('history.forward()')
    expect(frame_path).to eq('/f2')
    session.execute_script('frames[0].history.back()')
    expect(frame_path).to eq('/f1')
    expect(length).to eq(2)
  end

  it 'takes the frame back on the session going back' do
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(frame_path).to eq('/f2')
    session.go_back
    expect(frame_path).to eq('/f1')
    expect(session.current_path).to eq('/top')
    session.go_forward
    expect(frame_path).to eq('/f2')
  end

  it "steps through the page's pushState and the frame's in the order they were made" do
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(frame_path).to eq('/f2')
    session.execute_script('history.back()')
    expect(frame_path).to eq('/f1')
    session.execute_script('frames[0].history.pushState(null, "", "/f1x")')
    expect(length).to eq(2)
    session.execute_script('history.pushState(null, "", "/topx")')
    expect(length).to eq(3)
    session.execute_script('history.back()')
    expect(session.current_path).to eq('/top')
    expect(frame_path).to eq('/f1x')
    session.execute_script('history.back()')
    expect(frame_path).to eq('/f1')
    expect(session.evaluate_script('document.title')).to eq('PF')
  end

  # A frame's fragment navigation is an entry of its own, the one it left the URL it was at (a back gives it, a popstate
  # — /f1's listener writes the F — and a hashchange), as the navigation itself fires a popstate and a hashchange (HTML
  # "navigate to a fragment"; Chrome 157 and Firefox 159 both).
  it "goes back over a frame's fragment navigation" do
    session.visit '/top'
    session.execute_script('frames[0].addEventListener("hashchange", () => document.title += "H"); frames[0].location.hash = "x"')
    expect(session.evaluate_script('frames[0].location.hash')).to eq('#x')
    expect(length).to eq(2)
    session.execute_script('history.back()')
    expect(session.evaluate_script('frames[0].location.href')).to end_with('/f1')
    expect(session.evaluate_script('document.title')).to eq('FHFH')
  end

  # A frame's document made again by a traversal starts with its entry's classic history API state (HTML "update
  # document for history step application"), as the page's does.
  it "restores a frame entry's history state" do
    session.visit '/top'
    session.execute_script('frames[0].history.pushState({a: 1}, "", "/f1x")')
    session.execute_script('frames[0].location = "/f2"')
    expect(frame_path).to eq('/f2')
    session.go_back
    expect(frame_path).to eq('/f1x')
    expect(session.evaluate_script('frames[0].history.state')).to eq({'a' => 1})
  end

  # …that frame's, not one a handler of the document it leaves makes on the way.
  it "restores the state to the traversed frame alone" do
    session.visit '/top'
    session.execute_script('frames[0].history.pushState({a: 1}, "", "/f1x")')
    session.execute_script('frames[0].location = "/f2"')
    expect(frame_path).to eq('/f2')
    session.execute_script('frames[0].addEventListener("pagehide", () => document.body.append(document.createElement("iframe")))')
    session.go_back
    expect(frame_path).to eq('/f1x')
    expect(session.evaluate_script('frames[0].history.state')).to eq({'a' => 1})
    expect(session.evaluate_script('frames[1] && frames[1].history.state')).to be_nil
  end

  # A frame's container removed: its navigable destroyed, its steps none of the page's (HTML "destroy a child
  # navigable"; Chrome keeps them, the spec says otherwise).
  it "drops a removed frame's steps" do
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(frame_path).to eq('/f2')
    expect(length).to eq(2)
    session.execute_script('const f = document.querySelector("iframe"); f.remove(); document.body.append(f)')
    expect(length).to eq(1)
  end

  # A timer of the page due as the session goes forward runs first — its pushState dropping the forward step the
  # traversal was to go to, which then goes to the pushed entry.
  it 'plans a traversal after the outgoing page has run what was due' do
    session.visit '/top'
    session.visit '/b'
    session.go_back
    session.execute_script('setTimeout(() => history.pushState(null, "", "/top2"), 0)')
    session.go_forward
    expect(session.current_path).to eq('/top2')
    expect(length).to eq(2)
  end

  # …and, the page staying after all (the traversal now a same-document one), what those timers planned still stands.
  it "keeps what the outgoing page's timers planned when it stays" do
    session.visit '/top'
    session.visit '/b'
    session.execute_script('setTimeout(() => { history.pushState(null, "", "/b2"); location.href = "/f2" }, 0)')
    session.go_back
    expect(session).to have_current_path('/f2')
  end

  # The application's error in a traversal's request is the test's, as a visit's is: a 500, and raised at the session's next
  # `visit` (Capybara::Session#raise_server_error!; `go_forward` itself raises nothing there).
  it "raises the application's error of a traversal" do
    gets = 0
    session = simulated_session(lambda {|env|
      gets += 1 if env['PATH_INFO'] == '/b'
      raise 'boom' if gets == 2

      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body>x']]
    })
    session.visit '/a'
    session.visit '/b'
    session.go_back
    session.go_forward
    expect { session.visit('/a') }.to raise_error(RuntimeError, 'boom')
  end

  # A window `window.open` made is a traversable of its own: its `history` is its initial about:blank's, not the
  # opener's.
  it "keeps a new window's history its own" do
    session.visit '/top'
    session.visit '/b'
    session.execute_script('window.w = window.open(); w.history.back()')
    expect(session.evaluate_script('w.history.length')).to eq(1)
    expect(session.current_path).to eq('/b')
  end

  # HTML's History `length` getter: a SecurityError for a document that is not fully active — a frame's whose own frame
  # was removed, or one its frame navigated away from — not the page's length, which the frame's own container, live in
  # a document no longer active, made it look part of.
  it "refuses the history length of a document that is not fully active" do
    nested_app = lambda {|env|
      body = case env['PATH_INFO']
             when '/top' then '<iframe src="/f1"></iframe>'
             when '/f1' then '<iframe src="/g"></iframe>'
             else 'G'
             end
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    }
    s = simulated_session(nested_app)
    s.visit '/top'
    s.execute_script("window.inner = frames[0].frames[0].history; window.mid = frames[0].history; history.pushState(1, '')")
    expect(s.evaluate_script('[inner.length, mid.length, history.length]')).to eq([2, 2, 2])
    s.execute_script("document.querySelector('iframe').remove()")

    read = '(h => { try { return h.length } catch (e) { return e.name } })'
    expect(s.evaluate_script("[#{read}(inner), #{read}(mid), history.length]")).to eq(%w[SecurityError SecurityError] + [2])
    # (…every member of it: HTML)
    expect(s.evaluate_script(<<~JS)).to eq(Array.new(8, 'SecurityError'))
      [h => h.state, h => h.scrollRestoration, h => { h.scrollRestoration = 'manual' }, h => h.go(-1), h => h.back(),
       h => h.forward(), h => h.pushState(1, ''), h => h.replaceState(1, '')]
        .map((f) => { try { f(mid); return 'ran' } catch (e) { return e.name } })
    JS
    expect(s.evaluate_script('[history.length, location.pathname]')).to eq([2, '/top'])
  end

  # A traversal is a task of its own (the session history traversal queue, which answers in parallel): a same-document
  # one's popstate after the script that asked, its microtasks and the tasks due as it ends — timers set before it and
  # after (Chrome and Firefox, measured 2026-10-24 in real time).
  %w[execute_script click].each do |how|
    it "fires a traversal's popstate after what is due (#{how})" do
      session.visit '/top'
      session.execute_script(<<~JS)
        window.o = [];
        addEventListener('popstate', () => o.push('pop'));
        window.go = () => {
          setTimeout(() => o.push('t0'), 0);
          history.pushState(null, '', '/top2');
          history.back();
          setTimeout(() => o.push('t1'), 0);
          Promise.resolve().then(() => o.push('micro'));
          o.push('after');
        };
        const b = document.createElement('button'); b.textContent = 'Go'; b.onclick = go; document.body.append(b);
      JS
      how == 'click' ? session.click_button('Go') : session.execute_script('go()')
      expect(session).to have_current_path('/top')
      expect(session.evaluate_script('o')).to eq(%w[after micro t0 t1 pop])
    end
  end

  # …which the driver applies as it takes what the page planned: a visit after the script is a navigation from the
  # entry the traversal went to (Chrome runs the task as the script ends).
  it 'applies a traversal the script asked for before the next visit' do
    session.visit '/top'
    session.execute_script("history.pushState(null, '', '/top2'); history.back()")
    session.visit '/b'
    expect(length).to eq(2)
    session.go_back
    expect(session.current_path).to eq('/top')
  end

  # A traversal making a navigable's document again cancels the navigation planned for it, whichever came first (HTML
  # "apply the history step"; Chrome and Firefox, measured 2026-10-24: /x never requested).
  {'after' => 'history.back(); location.href = "/x"', 'before' => 'location.href = "/x"; history.back()'}.each do |order, js|
    it "goes back rather than to a location set #{order} it" do
      hits = []
      session = simulated_session(lambda {|env|
        hits << env['PATH_INFO']
        [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{env['PATH_INFO']}"]]
      })
      session.visit '/a'
      session.visit '/b'
      session.execute_script(js)
      expect(session).to have_current_path('/a')
      expect(hits).not_to include('/x')
      expect(session.evaluate_script('history.length')).to eq(2)
    end
  end

  # …and a navigation of the page planned with a traversal that moves it within its document and its frame across
  # them goes on after it (Chrome and Firefox: at /x, length 2).
  it 'navigates after a traversal that keeps the page in its document' do
    hits = []
    session = simulated_session(lambda {|env|
      hits << env['PATH_INFO']
      body = env['PATH_INFO'] == '/top' ? '<iframe src="/f1"></iframe>' : env['PATH_INFO']
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/f2')
    session.execute_script('history.pushState(null, "", "/top2")')
    session.execute_script('history.go(-2); location.href = "/x"')
    expect(session).to have_current_path('/x')
    expect(session.evaluate_script('history.length')).to eq(2)
  end

  # A form of the page's planning a navigation of a frame a traversal makes the document of again plans none (HTML
  # "apply the history step"; Chrome and Firefox: the frame at /f1, /x never requested — its request sent as the
  # planned navigation runs, after the traversal cancelled it).
  it "cancels a form's navigation of a frame the traversal takes back" do
    hits = []
    session = simulated_session(lambda {|env|
      hits << env['PATH_INFO']
      body = env['PATH_INFO'] == '/top' ? '<iframe name=n src="/f1"></iframe><form id=f method=post target=n action="/x"></form>' : env['PATH_INFO']
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/f2')
    session.execute_script('history.back(); f.submit()')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/f1')
    session.evaluate_script('1')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/f1')
    expect(session.evaluate_script('history.length')).to eq(2)
    expect(hits).not_to include('/x')
  end

  it "goes back rather than to a frame's src set after it" do
    hits = []
    session = simulated_session(lambda {|env|
      hits << env['PATH_INFO']
      body = env['PATH_INFO'] == '/top' ? '<iframe src="/f1"></iframe>' : env['PATH_INFO']
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/f2')
    session.execute_script('const f = document.querySelector("iframe"); f.contentWindow.history.back(); f.src = "/x"')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/f1')
    expect(hits).not_to include('/x')
    expect(session.evaluate_script('history.length')).to eq(2)
  end

  # …a traversal asked for after another judged from where that one goes: two backs, the second the frame's, ahead
  # of its `src` set after them.
  it "goes back twice rather than to a frame's src set after both" do
    hits = []
    session = simulated_session(lambda {|env|
      hits << env['PATH_INFO']
      body = env['PATH_INFO'] == '/top' ? '<iframe src="/f1"></iframe>' : env['PATH_INFO']
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/f2')
    session.execute_script('history.pushState(null, "", "/top2")')
    session.execute_script('history.back(); history.back(); document.querySelector("iframe").src = "/x"')
    expect(session.evaluate_script('frames[0].location.pathname')).to eq('/f1')
    expect(hits).not_to include('/x')
  end

  # …and two that each move a frame alone, asked in one task, both applied — each judged from where the one before it
  # went (HTML "traverse the history by a delta"; Chrome and Firefox, measured 2026-11-01: a page whose frame went
  # /f1 → /f2 → /f3, `history.back(); history.back()`, the frame at /f1) — and so forward again.
  it 'applies two traversals of a task that each move a frame alone' do
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(frame_path).to eq('/f2')
    session.execute_script('frames[0].location = "/b"')
    expect(frame_path).to eq('/b')
    session.execute_script('history.back(); history.back()')
    expect(frame_path).to eq('/f1')
    session.execute_script('history.forward(); history.forward()')
    expect(frame_path).to eq('/b')
  end

  # The page navigated on: its frames' steps stay steps of the document it left (Chrome: 3 after /b), and a traversal
  # back to it makes it again, its frames with it.
  it "keeps a frame's steps once the page has navigated on" do
    session.visit '/top'
    session.execute_script('frames[0].location = "/f2"')
    expect(frame_path).to eq('/f2')
    session.visit '/b'
    expect(length).to eq(3)
    session.go_back
    expect(session.current_path).to eq('/top')
  end

  # A pop-up still at its initial about:blank has no entry for its frame's to be nested in: its frame's navigations make
  # no step, and a traversal finds none to go back to (session_history.rs `commit_frame_navigation`). Chrome 159 and
  # Firefox 162, measured 2026-12-20 (a window `open('')` made, a frame appended to it and navigated twice): its
  # `history.length` 1 throughout, its `history.back()` leaving the frame where it is.
  it "makes no step of a frame's navigation in a pop-up at its initial about:blank" do
    session.visit '/b'
    probe = '[w.history.length, w.frames[0].location.pathname]'
    expect {
      session.execute_script("window.w = open(); w.document.body.appendChild(w.document.createElement('iframe')); w.frames[0].location = '/f1'")
      expect(session.evaluate_script(probe)).to eq([1, '/f1'])
      session.execute_script('w.frames[0].location = "/f2"')
      expect(session.evaluate_script(probe)).to eq([1, '/f2'])
      session.execute_script('w.history.back()')
      session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 200))')
      expect(session.evaluate_script(probe)).to eq([1, '/f2'])
    }.not_to output(/could not be made/).to_stderr_from_any_process
  end

  # A pop-up — a window `window.open` made in its opener's isolate — has a joint history of its own, of it and its
  # frames, which its opener's is not (WPT joint_session_history/001.html, discard_iframe_history_3/_4.html).
  context 'of a pop-up' do
    before do
      session.visit '/b'
      session.execute_script('window.w = open(); w.location = "/top"')
      expect(session.evaluate_script('w.frames[0]?.location.pathname')).to eq('/f1')
    end

    def popup_frame_path = session.evaluate_script('w.frames[0].location.pathname')
    def popup_length = session.evaluate_script('w.history.length')

    # …its frame navigated in a task due as its traversal's ran ignored, as the page's is: the traversal waits for the
    # navigation turn.
    {'src' => "document.querySelector('iframe').src = '/z'", 'location' => "frames[0].location = '/z'"}.each do |what, navigate|
      it "ignores its frame's #{what} set while a traversal of it is planned" do
        session.execute_script('w.frames[0].location = "/f2"')
        expect(popup_frame_path).to eq('/f2')
        session.execute_script('w.frames[0].location = "/b"')
        expect(popup_frame_path).to eq('/b')
        session.execute_script("w.eval(#{"history.back(); setTimeout(() => { #{navigate}; }, 0)".inspect})")
        session.evaluate_script('new Promise((resolve) => setTimeout(resolve, 200))')
        expect(popup_frame_path).to eq('/f2')
      end
    end

    it "counts its frame's navigation a step of its own" do
      session.execute_script('w.frames[0].location = "/f2"')
      expect(popup_frame_path).to eq('/f2')
      expect([popup_length, length]).to eq([2, 1])
    end

    it "takes its frame back on its back, and forth on its frame's forward" do
      session.execute_script('w.frames[0].location = "/f2"')
      expect(popup_frame_path).to eq('/f2')
      session.execute_script('w.history.back()')
      expect(popup_frame_path).to eq('/f1')
      expect(session.evaluate_script('w.location.pathname')).to eq('/top')
      session.execute_script('w.frames[0].history.forward()')
      expect(popup_frame_path).to eq('/f2')
    end

    it "moves its frame within its document on a traversal of a pushState's step" do
      session.execute_script('w.frames[0].history.pushState(null, "", "/f1b")')
      expect(popup_length).to eq(2)
      session.execute_script('w.history.back()')
      expect(popup_frame_path).to eq('/f1')
      expect(session.evaluate_script('w.document.title')).to eq('F')
    end

    it "drops a removed frame's steps" do
      session.execute_script('w.frames[0].location = "/f2"')
      expect(popup_frame_path).to eq('/f2')
      expect(popup_length).to eq(2)
      session.execute_script('w.document.querySelector("iframe").remove()')
      expect(popup_length).to eq(1)
    end

    # …each of two traversals asked in one task applied, the second from the step the first went to.
    it 'goes back twice over its frame' do
      session.execute_script('w.frames[0].location = "/f2"')
      expect(popup_frame_path).to eq('/f2')
      session.execute_script('w.frames[0].location = "/b"')
      expect(popup_frame_path).to eq('/b')
      session.execute_script('w.history.back(); w.history.back()')
      expect(popup_frame_path).to eq('/f1')
      expect(popup_length).to eq(3)
      # (…and two asked by tasks of its own that run before the host applies the first)
      session.execute_script('w.eval("setTimeout(() => history.forward()); setTimeout(() => history.forward())")')
      expect(popup_frame_path).to eq('/b')
    end

    # …one its frame's document asks for as it parses applied as that document loads, the frame's container, its
    # WindowProxy and its document all the entry's it goes back to.
    it 'takes its frame back from a document that asks to as it parses' do
      session.execute_script('w.frames[0].location = "/f2"')
      expect(popup_frame_path).to eq('/f2')
      session.execute_script('w.frames[0].location = "/fb"')
      probe = '[w.frames[0].location.pathname, w.document.querySelector("iframe").contentDocument.body.textContent, w.backed]'
      expect(session.evaluate_script(probe)).to eq(['/f2', 'F2', 1])
    end

    # …a traversal moving its frame alone being no ongoing navigation of its own: a location set after it goes on (HTML
    # "apply the history step" sets the ongoing navigation of the navigables whose documents it changes).
    it 'goes on to a location set after its frame was taken back' do
      session.execute_script('w.frames[0].location = "/f2"')
      expect(popup_frame_path).to eq('/f2')
      session.execute_script('w.history.back(); w.location = "/b"')
      expect(session.evaluate_script('w.location.pathname')).to eq('/b')
    end
  end

  # A History's members act on its own document whichever realm's they are, and throw the exceptions of the realm they
  # are of (Web IDL: a DOMException is created in the current realm; Chrome 159 and Firefox 162, measured 2026-12-24).
  it "acts on the document of the History a member of another realm's is called on" do
    session.visit '/top'
    expect(session.evaluate_script(<<~JS)).to eq([true, '/pushed', 2, '/top', *['caller'] * 3])
      (() => {
        const frame = frames[0], own = frame.history, h = History.prototype;
        const thrower = (f) => { try { f(); return 'none' } catch (e) { return e instanceof DOMException ? 'caller' : e instanceof frame.DOMException ? 'frame' : String(e) } };
        h.pushState.call(own, {a: 1}, '', 'pushed');
        const made = [own.state instanceof frame.Object, frame.location.pathname, history.length, location.pathname];
        const thrown = [thrower(() => h.pushState.call(own, () => 1, '')), thrower(() => h.replaceState.call(own, 1, '', 'http://other.test/'))];
        document.querySelector('iframe').remove();
        return [...made, ...thrown, thrower(() => h.go.call(own, 0))];
      })()
    JS
  end

  # The initial about:blank's entry is replaced by its pushes, but the document its `javascript:` `src` came to is another
  # one, whose pushes are steps (Chrome and Firefox, measured 2026-12-24 — but that Firefox throws on the push of a frame
  # whose `javascript:` `src` came to nothing).
  it "steps by the push of the document a frame's javascript: src made, not by its initial about:blank's" do
    session.visit '/b'
    # (…its window read before the `src` is navigated to, or not)
    cases   = ['', 'about:blank', 'about:blank#a', 'javascript:void 0', 'javascript:"<p>made"'].product([false, true])
    lengths = cases.map {|src, read|
      session.evaluate_async_script(<<~JS, src, read)
        const [src, read, done] = arguments, frame = document.createElement('iframe');
        if (src) frame.src = src;
        document.body.append(frame);
        if (read) frame.contentWindow.document;
        setTimeout(() => {
          const before = history.length;
          frame.contentWindow.history.pushState(1, '');
          done(history.length - before);
        }, 50);
      JS
    }
    expect(lengths).to eq([0, 0, 0, 0, 0, 0, 0, 0, 1, 1])
  end

  # …nor is about:blank navigated to after it, whether a script looked into the frame before or not, or the document a script
  # of its own opened its initial one as (HTML document open steps) — Chrome and Firefox, measured 2026-12-24.
  it 'steps by the push of a frame navigated to about:blank again, or whose own script opened its document' do
    session.visit '/b'
    lengths = ['src', 'read', 'open'].map {|how|
      session.evaluate_async_script(<<~JS, how)
        const [how, done] = arguments, frame = document.createElement('iframe');
        document.body.append(frame);
        setTimeout(() => {
          if (how === 'read') frame.contentDocument;
          if (how === 'open') frame.contentWindow.setTimeout('document.write("x"); document.close()', 0);
          else frame.src = 'about:blank';
          setTimeout(() => {
            const before = history.length;
            frame.contentWindow.history.pushState(1, '');
            done(history.length - before);
          }, 50);
        }, 50);
      JS
    }
    expect(lengths).to eq([1, 1, 1])
  end
end
