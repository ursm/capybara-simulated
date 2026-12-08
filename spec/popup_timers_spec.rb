# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A window the page opens in its own isolate — `open('', name)`, an about:blank one — is stepped with its opener, so its
# being idle never stops the opener's timers: one the opener set after opening it still fires while Capybara waits.
RSpec.describe 'a timer beside an idle popup' do
  let(:page) {
    <<~HTML
      <!DOCTYPE html><meta charset="utf-8"><body><script>
        onload = () => {
          window.open('', 'w2');
          setTimeout(() => document.body.insertAdjacentHTML('beforeend', '<p id="late">late</p>'), 150);
        };
      </script>
    HTML
  }

  it 'fires the opener’s timer' do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    s.visit '/'
    expect(s).to have_css('#late', wait: 3)
  end
end

# The navigation a new window was opened for is the window's own, the rest of it run in parallel with the opener's event
# loop (HTML "navigate"): what the opener queued as it opened the window comes before the new document's script — a
# script's `open()` and a hyperlink followed alike. Chrome 158 and Firefox 159, rvw `L01`, `L05` (2026-12-09): `t0 t4
# popup-script`.
RSpec.describe "a new window's navigation beside its opener's timers" do
  def log_after_click(body)
    s = simulated_session(lambda {|env|
      doc = env['PATH_INFO'] == '/p' ? %q(<script>opener.L.push('popup-script')</script>) : "<script>const L = window.L = [];</script>#{body}"
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{doc}"]]
    })
    s.visit '/'
    s.find('#go').click
    s.document.synchronize(3) { s.evaluate_script('L.includes("popup-script")') or raise Capybara::ElementNotFound }
    s.evaluate_script('L.join(" ")')
  end

  it "runs the opener's zero timers before the script of a document open() navigated it to" do
    log = log_after_click(<<~HTML)
      <button id="go">go</button>
      <script>document.getElementById('go').onclick = () => { open('/p'); setTimeout(() => L.push('t0'), 0); setTimeout(() => L.push('t4'), 4); };</script>
    HTML
    expect(log).to eq('t0 t4 popup-script')
  end

  it "runs them before the script of a document a followed hyperlink opened" do
    log = log_after_click(<<~HTML)
      <a id="go" href="/p" target="_blank" rel="opener">go</a>
      <script>document.getElementById('go').onclick = () => { setTimeout(() => L.push('t0'), 0); setTimeout(() => L.push('t4'), 4); };</script>
    HTML
    expect(log).to eq('t0 t4 popup-script')
  end
end
