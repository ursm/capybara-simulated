require 'capybara/simulated'
require_relative 'support/session_teardown'

# Full multi-window: each window/tab is its own Browser + JS VM (own DOM,
# sessionStorage, history; cookies + localStorage shared). On top of the
# window-handle plumbing, JS `window.open` opens a real auxiliary window,
# `window.opener` points back to the opener, and `postMessage` crosses the
# window boundary (routed through the Driver — windows are separate isolates).
RSpec.describe 'multi-window' do
  let(:app) {
    lambda do |env|
      body = case env['PATH_INFO']
      when '/'
        <<~HTML
          <!doctype html><html><head><title>main</title></head><body>
            <h1 id="main">MAIN</h1>
            <button id="open" onclick="window.popup = window.open('/popup', 'pop')">open</button>
            <button id="post" onclick="window.popup && window.popup.postMessage('ping', '*')">post</button>
            <script>
              window.addEventListener('message', e => { document.title = 'MAIN_GOT:' + e.data; });
              window.transferBufferToPopup = function () {
                const buf = new Uint8Array([2, 4, 6, 8]).buffer;   // sum 20
                window.popup.postMessage(buf, '*', [buf]);          // TRANSFER (zero-copy)
                return buf.byteLength;                              // 0 if detached
              };
              window.postCloneToPopup = function () {
                // Structured-clone fidelity: a Map (+ nested Set / Date / BigInt)
                // must arrive as the same live types, not degrade to plain objects.
                window.popup.postMessage(new Map([['a', 1], ['b', 2]]), '*');
              };
            </script>
          </body></html>
        HTML
      when '/popup'
        <<~HTML
          <!doctype html><html><head><title>popup</title></head><body>
            <h1 id="pop">POPUP</h1>
            <iframe id="inner" src="/other"></iframe>
            <button id="back" onclick="window.opener && window.opener.postMessage('pong','*')">reply</button>
            <script>
              if (window.opener) { var d = document.createElement('div'); d.id = d.textContent = 'has-opener'; document.body.appendChild(d); }
              window.addEventListener('message', e => {
                if (e.data instanceof ArrayBuffer) {
                  const b = new Uint8Array(e.data);
                  document.title = 'POPUP_BUF:' + b.reduce((a, x) => a + x, 0) + '/' + b.length;
                } else if (e.data instanceof Map) {
                  document.title = 'POPUP_MAP:' + [...e.data.entries()].map(([k, v]) => k + '=' + v).join(',');
                } else {
                  document.title = 'POPUP_GOT:' + e.data;
                }
              });
            </script>
          </body></html>
        HTML
      else
        '<!doctype html><html><body><div id="other">OTHER</div></body></html>'
      end
      [200, {'content-type' => 'text/html'}, [body]]
    end
  }
  let(:session) { simulated_session(app) }
  before { session.visit('/') }
  # Reset between examples (these are ad-hoc sessions Capybara doesn't auto-reset)
  # so the PROCESS-WIDE transfer registry doesn't carry a parked token from a
  # transfer whose target never imported it into the next example's leak canary.
  after { session.reset_session! }

  it 'open_new_window gives an about:blank window with its own DOM' do
    win = session.open_new_window
    session.within_window(win) do
      expect(session.current_url).to eq('about:blank')
      session.visit('/popup')
      expect(session).to have_css('#pop', text: 'POPUP')
    end
    expect(session).to have_css('#main')
  end

  it 'window_opened_by captures a target=_blank style open via window.open' do
    win = session.window_opened_by { session.find(:css, '#open').click }
    expect(win).to be_a(Capybara::Window)
    session.within_window(win) do
      expect(session).to have_css('#pop')
      expect(session.current_url).to end_with('/popup')
    end
  end

  # (…HTML "window open steps": an empty target is `_blank`, where a link's empty target is its own window)
  it 'opens a new window for an empty target, and navigates this one for `_self`' do
    session.visit '/'
    win = session.window_opened_by { session.execute_script("window.open('/popup', '')") }
    expect(session.within_window(win) { session.current_path }).to eq('/popup')
    session.execute_script("window.open('/other', '_SELF')")
    expect([session.windows.size, session.current_path]).to eq([2, '/other'])
  end

  # CSSOM View's window open features: `width` / `height` (`innerWidth` / `innerHeight` alike) size the new window's
  # content area, clamped to at least 100 — one left out, 0 or no integer, the default (Firefox: `width=500` alone is 500
  # by its default height).
  it "sizes a JS-opened window's content area by its width and height features" do
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      (() => {
        const a = window.open('/popup', 'sized', 'width=320,height=40');
        const b = window.open('/popup', 'wide', 'innerWidth=500');
        const c = window.open('/popup', 'plain', 'noopener=0');
        return [a.innerWidth, a.innerHeight, b.innerWidth, b.innerHeight === innerHeight, c.innerWidth === innerWidth];
      })()
    JS
    expect(got).to eq([320, 100, 500, true, true])
  end

  it 'sets window.opener on a JS-opened window' do
    win = session.window_opened_by { session.find(:css, '#open').click }
    session.within_window(win) do
      expect(session).to have_css('#has-opener')   # added only when window.opener is truthy
    end
  end

  it 'delivers postMessage from opener to the opened window' do
    win = session.window_opened_by { session.find(:css, '#open').click }
    session.find(:css, '#post').click
    session.within_window(win) do
      expect(session).to have_title('POPUP_GOT:ping')
    end
  end

  it 'delivers postMessage from the opened window back to the opener (window.opener.postMessage)' do
    win = session.window_opened_by { session.find(:css, '#open').click }
    session.within_window(win) { session.find(:css, '#back').click }
    expect(session).to have_title('MAIN_GOT:pong')
  end

  # Each message another window posts is a task of its own (HTML "postMessage" queues one): a promise reaction that
  # re-arms between two of them sees the second.
  it "delivers another window's posts one task each" do
    session.execute_script(<<~JS)
      window.seen = [];
      let armed = true;
      window.addEventListener('message', (e) => {
        window.seen.push(e.data + ':' + armed);
        armed = false;
        Promise.resolve().then(() => { armed = true; });
      });
    JS
    win = session.window_opened_by { session.find(:css, '#open').click }
    session.within_window(win) { session.execute_script("opener.postMessage('a', '*'); opener.postMessage('b', '*')") }
    expect(session.evaluate_script('window.seen')).to eq(%w[a:true b:true])
  end

  # A frame's browsing context has no opener (HTML §7.2.2.1) — not its top-level window's: a frame of a popup posting to
  # `opener` as well as to its parent would deliver twice.
  it "gives a popup's frame no opener" do
    win = session.window_opened_by { session.find(:css, '#open').click }
    session.within_window(win) do
      expect(session).to have_css('#has-opener')
      expect(session.evaluate_script('[window.opener !== null, frames[0].opener]')).to eq([true, nil])
    end
  end

  it 'reuses a window by name (second window.open with the same name navigates it)' do
    session.find(:css, '#open').click
    opened = session.windows.size
    # Re-opening the same name must not create a third window.
    session.execute_script("window.open('/other', 'pop')")
    expect(session.windows.size).to eq(opened)
  end

  # postMessage transfer semantics: the listed ArrayBuffer is detached on the
  # sender (observable half of transfer; the bytes are still copied), via
  # `ArrayBuffer.prototype.transfer`.
  it 'detaches a transferred ArrayBuffer on the sender' do
    session.window_opened_by { session.find(:css, '#open').click }
    detached = session.evaluate_script(<<~JS)
      (() => {
        const buf = new Uint8Array([1, 2, 3, 4]).buffer;
        window.popup.postMessage(buf, '*', [buf]);
        return buf.byteLength === 0 && buf.detached === true;
      })()
    JS
    expect(detached).to be(true)
  end

  # Zero-copy transfer across windows: a buffer in the transfer list moves its
  # backing store by token (no copy), detaching the source; the target rebuilds
  # it (the engine's registry of messages between isolates: clone.rs `structuredExport`).
  it 'transfers a buffer zero-copy to another window' do
    win = session.window_opened_by { session.find(:css, '#open').click }
    src_len_after = session.evaluate_script('window.transferBufferToPopup()')
    expect(src_len_after).to eq(0)                       # source detached by the transfer
    session.within_window(win) do
      expect(session).to have_title('POPUP_BUF:20/4')    # bytes arrived intact
    end
    expect(Capybara::Simulated::Native.structured_exports_held(session.driver.browser.session_partition)).to eq(0)   # imported → no parked store
  end

  # Structured-clone fidelity: a Map crosses the window boundary as a live Map
  # (rusty_racer ≥ 0.1.8 gives JS Map a round-trippable Ruby representation;
  # earlier it degraded to a plain object).
  it 'round-trips a Map across postMessage with fidelity' do
    win = session.window_opened_by { session.find(:css, '#open').click }
    session.execute_script('window.postCloneToPopup()')
    session.within_window(win) do
      expect(session).to have_title('POPUP_MAP:a=1,b=2')
    end
  end

  it 'reports window.closed after the window is closed' do
    win = session.window_opened_by { session.find(:css, '#open').click }
    win.close
    expect(session.evaluate_script('!window.popup || window.popup.closed')).to be(true)
  end
end

# Regression: meta/ctrl+Enter on a focused link, where the app's own keymap
# already opens the target (window.open) and preventDefaults the keydown — as
# Discourse's ItsATrap does for topic-list links. send_keys must NOT also fire
# its synthetic link activation, or TWO windows open instead of one. Verified
# in real Chrome: preventDefault on the keydown suppresses the native cmd+Enter
# new-tab, so the app's open is the only one.
RSpec.describe 'meta+Enter on a link the app already handles' do
  let(:app) {
    lambda do |env|
      body =
        if env['PATH_INFO'] == '/'
          <<~HTML
            <!doctype html><html><head><title>main</title></head><body>
              <a id="lnk" href="/topic">open</a>
              <a id="plain" href="/topic">plain</a>
              <script>
                document.getElementById('lnk').addEventListener('keydown', function (e) {
                  if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                    window.open(e.currentTarget.href, '_blank');
                    e.preventDefault();   // app handled it; native must not also open
                  }
                });
              </script>
            </body></html>
          HTML
        else
          '<!doctype html><html><head><title>topic</title></head><body><h1 id="t">T</h1></body></html>'
        end
      [200, {'content-type' => 'text/html'}, [body]]
    end
  }
  let(:session) { simulated_session(app) }
  before { session.visit('/') }
  after  { session.reset_session! }

  it 'opens exactly one window (the app preventDefaulted, so no extra synthetic open)' do
    session.window_opened_by { session.find(:css, '#lnk').send_keys(%i[meta return]) }
    expect(session.windows.size).to eq(2)   # main + the app's one window
  end

  it 'still opens via the synthetic activation when the app does NOT preventDefault' do
    session.window_opened_by { session.find(:css, '#plain').send_keys(%i[meta return]) }
    expect(session.windows.size).to eq(2)   # main + the synthetic cmd+Enter open
  end
end

# A node is of the document it was found in: a scoped find through a node of the page, inside another window's block,
# searches the page's document under it — not that window's by the node's handle — and so do the nodes it finds.
RSpec.describe 'a node of another window' do
  let(:app) {
    lambda do |env|
      body = env['PATH_INFO'] == '/o' ? '<div id=d><p>X</p><p>Y</p></div>' : '<div id=d><p id=a>one</p><p>two</p></div>'
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{body}"]]
    end
  }
  let(:session) { simulated_session(app) }

  it "finds in its own document, not the other window's" do
    session.visit '/'
    w = session.window_opened_by { session.execute_script('window.open("/o")') }
    d = session.find('#d')
    session.within_window(w) do
      expect(d.all('p').map(&:text)).to eq(%w[one two])
      expect(d.find(:xpath, './/p', match: :first).all(:xpath, '..').first[:id]).to eq('d')
      expect(session.all('p').map(&:text)).to eq(%w[X Y])
    end
  end
end

# What a pop-up's newly loaded document plans of its opener is taken in the same pass of the host's drain as the
# pop-up's navigation that loaded it: the windows' navigations come before the page's takes, whatever the page had
# planned before (browser.rb `drain_pending_navigation`).
RSpec.describe 'a pop-up planning its opener' do
  let(:hits) { [] }
  let(:app) {
    hits = self.hits
    pages = {'/' => '<script>window.w = window.open("/p", "pw")</script>', '/r' => '<script>opener.location.reload()</script>'}
    lambda do |env|
      hits << "#{env['REQUEST_METHOD']} #{env['PATH_INFO']}"
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{pages.fetch(env['PATH_INFO'], 'p')}"]]
    end
  }
  let(:session) { simulated_session(app) }

  it 'reloads the opener its newly loaded document asked to, within the script that navigated it' do
    session.visit '/'
    session.evaluate_script('w.location.pathname')
    hits.clear
    session.execute_script("w.location = '/r'")
    expect(hits).to eq(['GET /r', 'GET /', 'GET /p'])
  end
end
