# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# `window.open(url, target)` whose target chooses an existing navigable returns its WindowProxy (HTML "window open
# steps": the chosen navigable's active WindowProxy) — the same object this realm's `parent`, `top` and `window` are.
# (Another frame a name chose returns the one its container's realm hands out: WindowProxies here are per realm, so
# another realm's view of the same navigable is another object.)
RSpec.describe 'window.open choosing an existing navigable' do
  include PollUntil

  it "returns this realm's WindowProxy of it" do
    session = simulated_session(lambda {|env|
      body = case env['PATH_INFO']
             when '/'   then '<iframe name=f1 src=/one></iframe>'
             when '/one' then '<iframe name=f2 src=/two></iframe>'
             else
               '<p>two</p><script>window.result = [open("", "_parent") === parent, open("", "_top") === top, ' \
                 'open("", "f1") === parent, open("", "f2") === window, open("", "_self") === window]</script>'
             end
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    })
    session.visit '/'
    expect(poll_until { session.evaluate_script('frames[0]?.frames[0]?.result') }).to eq([true, true, true, true, true])
  end

  # HTML's `document.open(url, name, features)`: "If this is not fully active, then throw an "InvalidAccessError"", else the
  # window open steps.
  it 'opens a window by document.open() of three arguments, and none of a document with no window' do
    session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><title>#{env['PATH_INFO']}</title><p>kept</p>"]] })
    session.visit '/'
    opened = session.window_opened_by { session.execute_script("window.opened = document.open('/other', '', '')") }
    session.within_window(opened) { expect(session.title).to eq('/other') }
    expect(session.evaluate_script("[opened.closed, document.querySelector('p').textContent]")).to eq([false, 'kept'])
    threw = "(() => { try { document.implementation.createHTMLDocument('').open('/x', '', ''); } catch (e) { return e.name; } })()"
    expect(session.evaluate_script(threw)).to eq('InvalidAccessError')
  end

  # …the window as the script that asks has it (Chrome 159, Firefox 162), as `window.open` answers.
  it "answers document.open() of three arguments with the caller's WindowProxy" do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><iframe id=fr srcdoc="<p>x</p>"></iframe>']] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      [
        fr.contentDocument.open('', '_self', '') === fr.contentWindow,
        fr.contentDocument.open('', '_top', '') === window,
        Document.prototype.open.call(fr.contentDocument, '', '_self', '') === fr.contentWindow,
        document.open('', '_self', '') === window,
        fr.contentDocument.querySelector('p').textContent
      ]
    JS
    expect(got).to eq([true, true, true, true, 'x'])
  end

  # …and navigates its own window with history handling "auto": a new entry, even as its document loads, where a
  # `location.href` set then replaces it (HTML "Location-object navigate"; Chrome: `open(url, '_self')` pushes).
  %w[_self me].each do |target|
    it "adds a session history entry navigating its own window by #{target}" do
      session = simulated_session(lambda {|env|
        script = env['PATH_INFO'] == '/h1' ? %(<script>window.name = 'me'; open('/h2', '#{target}')</script>) : ''
        [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{env['PATH_INFO']}#{script}"]]
      })
      session.visit '/h0'
      session.visit '/h1'
      expect(poll_until { session.current_path == '/h2' && session.evaluate_script('history.length') }).to eq(3)
    end
  end

  # (…the one WindowProxy of that navigable as the CALLING script's realm has it, whichever window's `open` it called —
  # its incumbent's: Chrome 157 and Firefox 159, measured 2026-12-08, csim-bench win15/p `scen_op` O5)
  it "returns the calling realm's WindowProxy of it through another window's open" do
    app = ->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{'<iframe name=fr src=/f></iframe>' if env['PATH_INFO'] == '/'}"]] }
    session = simulated_session(app)
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq([true, true, true, true])
      (() => {
        const fw = frames[0];
        return [fw.open('', '_self') === fw, fw.open('', '_parent') === window, fw.open('', 'fr') === fw, fw.open('', '_top') === window];
      })()
    JS
    # (…and its own `open` called on another's Window, whose steps they are: rvw `K07`, Chrome 158 and Firefox 159)
    expect(session.evaluate_script(<<~JS)).to eq([true, true, true])
      (() => {
        const fw = frames[0];
        return [open.call(fw, '', '_self') === fw, open.call(fw, '', '_parent') === window, fw.open.call(window, '', '_self') === window];
      })()
    JS
  end

  # HTML's window open steps: "If noopener is false, then set targetNavigable's active browsing context's opener
  # browsing context to sourceDocument's browsing context" — its own where it chose itself. Neither browser does all of
  # that: Chrome 157 / 158 sets a named frame's and another window's, never its own nor its top's (`scen_op` O1-O6, rvw
  # `L10`, `L13`, `K10`); Firefox 159 sets its own at once (`L10`, `L13`), and a frame's stays its own through the
  # navigation the call began (`L16`), but a top-level window's is gone in the document `open(url, '_self')` navigated
  # it to (`L11`, `L12`, `K04`). The step is explicit and the opener browsing context is the browsing context's, which
  # a navigation within its group keeps: the next example.
  it "makes the calling document's browsing context the opener of the navigable it chose, but with noopener" do
    app = ->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{'<iframe name=fr src=/f></iframe><iframe name=other src=/f></iframe>' if env['PATH_INFO'] == '/'}"]] }
    session = simulated_session(app)
    session.visit '/'
    expect(session.evaluate_script(<<~JS)).to eq([true, true, true, true, true, true, true])
      (() => {
        const fw = frames[0], other = frames[1];
        const before = [window.opener === null, fw.opener === null];
        window.open('', 'fr');
        window.open('', 'other', 'noopener');
        const framed = [fw.opener === window, other.opener === null];
        fw.opener = null;
        const disowned = fw.opener === null;
        fw.eval("window.open('', '_top')");
        const top = window.opener === fw;
        window.open('', '_self');
        return [...before, ...framed, disowned, top, window.opener === window];
      })()
    JS
    # (…step 18: `noopener` returns none but for `_self`, `_parent` and `_top` — Chrome and Firefox alike)
    expect(session.evaluate_script("[window.open('', '_self', 'noopener') === window, frames[0].open('', '_parent', 'noopener') === window, window.open('', 'fr', 'noopener')]")).to eq([true, true, nil])
    session.execute_script("window.name = 'main'; window.popup = window.open('/popup')")
    poll_until { session.evaluate_script("popup.location.pathname === '/popup'") }
    expect(session.evaluate_script("popup.open('', 'main') === window && window.opener === popup")).to be(true)
  end

  # (…both browsers' over the steps' text, which keep the opener they set, the browsing context's: Chrome 159 sets none,
  # Firefox 162 loses it across the navigation. A window a script opened has another opener, and there they part — Chrome
  # answers that one, Firefox the window itself — so the text's stands)
  it "is its own opener no more in the document open(url, '_self') navigated it to, but for a window a script opened" do
    app = ->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{env['PATH_INFO']}"]] }
    session = simulated_session(app)
    session.visit '/first'
    session.execute_script("window.open('/second', '_self')")
    poll_until { session.current_path == '/second' }
    expect(session.evaluate_script('[window.opener === window, window.opener === null]')).to eq([false, true])
    session.execute_script("window.p = window.open('/first')")
    poll_until { session.evaluate_script("p.location.pathname === '/first'") }
    session.execute_script(%q{p.eval("open('/third', '_self')")})
    poll_until { session.evaluate_script("p.location.pathname === '/third'") }
    expect(session.evaluate_script('p.opener === p')).to be(true)
  end

  # HTML's window open steps, step 1: "If the event loop's termination nesting level is nonzero, return null" — while a
  # document is unloaded or asked whether it may be. Chrome 159 and Firefox 162 both open one from `pagehide` all the same,
  # where the top-level document navigates away; they split on `beforeunload` and `unload`, and the step stands there.
  it 'opens a window from a pagehide handler of a page navigating away, none from its beforeunload or unload' do
    page = <<~HTML
      <script>
        for (const type of ['beforeunload', 'pagehide', 'unload']) {
          addEventListener(type, () => localStorage.setItem(type, window.open('/popup?' + type) === null ? 'null' : 'window'));
        }
      </script>
    HTML
    app = ->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{page if env['PATH_INFO'] == '/'}"]] }
    session = simulated_session(app)
    session.visit '/'
    session.visit '/next'
    expect(session.evaluate_script("['beforeunload', 'pagehide', 'unload'].map((type) => localStorage.getItem(type))")).to eq(%w[null window null])
    expect(session.windows.size).to eq(2)
    session.within_window(session.windows.last) do
      expect(poll_until { session.current_url.end_with?('/popup?pagehide') }).to be(true)
    end
  end

  # (…where they part, Chrome opening none and Firefox one: the document replaced in its own entry, reloaded or traversed from)
  {
    'location.assign'     => ["location.assign('/next')", 'window'],
    'location.replace'    => ["location.replace('/next')", 'null'],
    'a reload'            => ['location.reload()', 'null'],
    'a traversal'         => ['history.back()', 'null'],
    'a string\'s document' => [%q(location = 'javascript:"s"'), 'null']
  }.each do |name, (script, opened)|
    it "answers #{opened} to a window.open() in the pagehide of a page left by #{name}" do
      page = "<script>addEventListener('pagehide', () => { localStorage.opened ??= window.open('/popup') === null ? 'null' : 'window'; })</script>"
      session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{page if env['PATH_INFO'] == '/'}"]] })
      session.visit '/first'
      session.visit '/'
      session.execute_script(script)
      expect(poll_until { session.evaluate_script('localStorage.opened') }).to eq(opened)
    end
  end

  it 'opens one from a pagehide handler that had a frame unloaded first' do
    page = <<~HTML
      <iframe id=f srcdoc="<script>addEventListener('pagehide', () => {})</script>"></iframe>
      <script>addEventListener('pagehide', () => { f.contentDocument.open(); f.remove(); localStorage.opened = window.open('/popup') === null ? 'null' : 'window'; });</script>
    HTML
    session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{page if env['PATH_INFO'] == '/'}"]] })
    session.visit '/'
    session.visit '/next'
    expect(session.evaluate_script('localStorage.opened')).to eq('window')
  end

  # (…a frame's as the page goes, but not as the frame alone navigates, nor a window's as it closes: Chrome none, Firefox one)
  it 'opens a window from the pagehide of a frame the page takes with it, none as the frame alone goes' do
    app = ->(env) {
      body = env['PATH_INFO'] == '/' ? '<iframe id=f src=/f></iframe>' : ''
      body = "<script>addEventListener('pagehide', () => { localStorage.opened = (localStorage.opened || '') + (window.open('/popup') === null ? 'null ' : 'window ') })</script>" if env['PATH_INFO'] == '/f'
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    }
    session = simulated_session(app)
    session.visit '/'
    session.execute_script("f.src = '/f?2'")
    poll_until { session.evaluate_script("f.contentWindow.location.search === '?2' && f.contentDocument.readyState === 'complete'") }
    session.visit '/next'
    expect(session.evaluate_script('localStorage.opened')).to eq('null window ')
    expect(session.windows.size).to eq(2)
  end

  # …and the rules for choosing a navigable, which `open()`, a hyperlink and a form share, choose no new one then either:
  # the spec says so of `open()` alone, and Chrome 158 and Firefox 159 open none for a link clicked in an `unload`
  # handler (rvw `W02`; in `pagehide` they part: `W01`, `W03`).
  %w[pagehide unload].each do |type|
    it "opens no window for a hyperlink followed or a form submitted in a #{type} handler" do
      page = <<~HTML
        <a id="a" href="/popup?link" target="named">a</a><form id="f" action="/popup" target="_blank" rel="opener"></form>
        <script>
          addEventListener('#{type}', () => {
            document.getElementById('a').click();
            document.getElementById('f').submit();
            localStorage.setItem('ran', '#{type}');
          });
        </script>
      HTML
      app = ->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{page if env['PATH_INFO'] == '/'}"]] }
      session = simulated_session(app)
      session.visit '/'
      session.visit '/next'
      expect(session.evaluate_script("localStorage.getItem('ran')")).to eq(type)
      expect(session.windows.size).to eq(1)
    end
  end
end
