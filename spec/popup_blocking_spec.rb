# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

Capybara.register_driver(:simulated_popups_blocked) {|app| Capybara::Simulated::Driver.new(app, popup_blocking: true) }

# HTML "the rules for choosing a navigable": a new top-level traversable is chosen only where the choosing window has
# transient activation, with a pop-up blocker on — the engine's (navigables.rs `popup_allowed`), as Chrome 157 and
# Firefox 159 ship it (measured 2026-12-08, csim-bench win15/p `scen.mjs`: every example below but the last two is one
# of its scenarios, the two browsers agreeing on each) — and choosing one consumes that activation. On where the driver
# says `popup_blocking: true`; off by default, as a WebDriver's browser has it.
RSpec.describe 'the pop-up blocker' do
  page = <<~HTML
    <!doctype html><meta charset="utf-8">
    <button id="b">b</button>
    <a id="blank" href="/popup" target="_blank">blank</a>
    <a id="named" href="/popup" target="named">named</a>
    <form id="f" action="/popup" target="_blank"></form>
    <select id="s" onchange="log.push(said(window.open('/popup')))"><option>one</option><option>two</option></select>
    <iframe src="/frame"></iframe>
    <script>
      var log = [];
      const said = (w) => (w === null ? 'null' : 'window');
      function on(handler) { document.getElementById('b').onclick = handler; }
    </script>
  HTML
  app = ->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/' ? page : "<!doctype html><meta charset=\"utf-8\"><title>#{env['PATH_INFO']}</title>"]] }

  let(:session) {
    s = simulated_session(app, mode: :simulated_popups_blocked)
    s.visit('/')
    s
  }
  let(:log) { session.evaluate_script('log') }

  def windows = session.windows.size

  it "opens no window for a script's window.open with no user activation, which returns null and says why" do
    browser = session.driver.browser
    allow(browser).to receive(:log_console).and_call_original
    session.execute_script("log.push(said(window.open('/popup')), said(window.open()), said(window.open('/popup', '_blank', 'noopener')), said(window.open('javascript:1')))")
    expect(log).to eq(%w[null null null null])
    expect(windows).to eq(1)
    expect(browser).to have_received(:log_console).with(anything, a_string_matching(%r{Blocked opening 'http://[^']+/popup' in a new window.*no transient user activation})).twice
  end

  it 'opens the window a click asks for, which consumes its activation: a second in the same handler is blocked' do
    session.execute_script("on(() => { log.push(said(window.open('/popup')), navigator.userActivation.isActive, said(window.open('/popup')), navigator.userActivation.hasBeenActive); })")
    session.find('#b').click
    expect(log).to eq(['window', false, 'null', true])
    expect(windows).to eq(2)
  end

  it 'opens one from a timer within the transient activation duration of a click, and none past it' do
    session.execute_script("on(() => { setTimeout(() => log.push('1s:' + said(window.open('/popup'))), 1000); })")
    session.find('#b').click
    poll_until { session.evaluate_script('log.length') == 1 }
    session.execute_script("on(() => { setTimeout(() => log.push('6s:' + said(window.open('/popup'))), 6000); })")
    session.find('#b').click
    poll_until(timeout: 20) { session.evaluate_script('log.length') == 2 }
    expect(log).to eq(%w[1s:window 6s:null])
    expect(windows).to eq(2)
  end

  it 'navigates a navigable there is already with no activation: its own, and a window of the name' do
    session.execute_script("on(() => { window.named = window.open('/popup', 'named'); })")
    session.find('#b').click
    session.execute_script("log.push(window.open('/again', 'named') === window.named, window.open('#here', '_self') === window)")
    expect(log).to eq([true, true])
    expect(windows).to eq(2)
    expect(session.current_url).to end_with('/#here')
  end

  it 'opens a `noopener` window in a click, which returns null all the same and consumes the activation' do
    session.execute_script("on(() => { log.push(said(window.open('/popup', '_blank', 'noopener')), navigator.userActivation.isActive, said(window.open('/popup'))); })")
    session.find('#b').click
    expect(log).to eq(['null', false, 'null'])
    expect(windows).to eq(2)
  end

  it "opens no window for a script's click of a `target=_blank` link, nor of one naming no window, with no activation" do
    session.execute_script("document.getElementById('blank').click(); document.getElementById('named').click()")
    expect(windows).to eq(1)
    expect(session.current_url).to end_with('/')
  end

  it "opens one window for a script's clicks of a `target=_blank` link in a user's click, the first's" do
    session.execute_script("on(() => { document.getElementById('blank').click(); document.getElementById('named').click(); })")
    session.find('#b').click
    expect(windows).to eq(2)
    session.within_window(session.windows.last) { expect(session.evaluate_script('window.name')).to eq('') }
  end

  # (…the form's new window chosen as it is submitted, HTML "submit": its activation consumed there, before the
  # navigation it plans is taken — Chrome 157; Firefox 159 consumes it as the window opens, and reads false a task on)
  it "opens no window for a script's submit of a `target=_blank` form with no activation, and one in a click, which consumes it" do
    session.execute_script("document.getElementById('f').submit()")
    expect(windows).to eq(1)
    session.execute_script(<<~JS)
      on(() => {
        const f = document.getElementById('f');
        f.submit();
        log.push(navigator.userActivation.isActive);
        f.submit();
        setTimeout(() => log.push(said(window.open('/popup'))), 0);
      });
    JS
    session.find('#b').click
    poll_until { session.evaluate_script('log.length') == 2 }
    expect(log).to eq([false, 'null'])
    expect(windows).to eq(2)
  end

  it "opens a window from the change handler of a select the driver picked an option of, a user's press" do
    session.select('two', from: 's')
    expect(log).to eq(%w[window])
    expect(windows).to eq(2)
  end

  it "opens a frame's window.open in a click on its page, by the activation the click gave the frame's window" do
    session.execute_script("on(() => { log.push(said(document.querySelector('iframe').contentWindow.open('/popup'))); })")
    session.find('#b').click
    expect(log).to eq(%w[window])
    expect(windows).to eq(2)
  end

  it "opens the window a user's click of a link asks for, as Capybara's `window_opened_by` has it" do
    opened = session.window_opened_by { session.click_link('blank') }
    session.within_window(opened) { expect(session.title).to eq('/popup') }
    expect(session.evaluate_script('navigator.userActivation.isActive')).to be(false)
  end

  it 'opens a window for any script by default, the blocker off' do
    s = simulated_session(app)
    s.visit('/')
    s.execute_script("log.push(said(window.open('/popup')), said(window.open('/popup')))")
    expect(s.evaluate_script('log')).to eq(%w[window window])
    expect(s.windows.size).to eq(3)
  end

  # HTML "follow the hyperlink" parses the link's URL before it chooses a navigable (steps 4-5, then 7): a `_blank` link
  # whose href is no URL chooses none, so neither blocks a pop-up nor says it did. (Chrome 158, measured 2026-12-10,
  # chooses first and logs a sandbox's refusal of `https://a:99999/` all the same; Firefox 159 logs neither case.)
  it 'blocks nothing for a link whose href is no URL, and says nothing' do
    browser = session.driver.browser
    allow(browser).to receive(:log_console).and_call_original
    session.execute_script("const a = document.body.appendChild(document.createElement('a')); a.target = '_blank'; a.href = 'https://a:99999/'; a.click(); document.getElementById('blank').click()")
    expect(windows).to eq(1)
    expect(browser).to have_received(:log_console).with(anything, a_string_matching(/Blocked opening/)).once
  end
end
