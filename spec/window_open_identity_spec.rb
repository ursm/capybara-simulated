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
  end

  # HTML's window open steps: "If noopener is false, then set targetNavigable's active browsing context's opener
  # browsing context to sourceDocument's browsing context" — its own where it chose itself, as Firefox 159 has it
  # (Chrome 157 sets a named frame's and another window's, not its own nor its top's: `scen_op` O1-O6).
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

  # HTML's window open steps, step 1: "If the event loop's termination nesting level is nonzero, return null" — while a
  # document is unloaded or asked whether it may be. (Chrome 157 and Firefox 159 both open one from `pagehide`, and
  # split on `beforeunload` and `unload`: the step is explicit.)
  it 'opens no window from a beforeunload, pagehide or unload handler' do
    page = <<~HTML
      <script>
        for (const type of ['beforeunload', 'pagehide', 'unload']) {
          addEventListener(type, () => localStorage.setItem(type, window.open('/popup') === null ? 'null' : 'window'));
        }
      </script>
    HTML
    app = ->(env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{page if env['PATH_INFO'] == '/'}"]] }
    session = simulated_session(app)
    session.visit '/'
    session.visit '/next'
    expect(session.evaluate_script("['beforeunload', 'pagehide', 'unload'].map((type) => localStorage.getItem(type))")).to eq(%w[null null null])
    expect(session.windows.size).to eq(1)
  end
end
