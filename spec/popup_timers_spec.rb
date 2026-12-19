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
# script's `open()` and a hyperlink followed alike — and the new document no later than a response takes, here none:
# a task of the window's at the event loop's navigation turn, ahead of what falls due later. Chrome 158 and Firefox 159,
# rvw `L01`, `L05`, `R13` (2026-12-09): the zero timer first, then the pop-up's script before a 30 ms one (a 4 ms one
# before or after it, as their network has it).
RSpec.describe "a new window's navigation beside its opener's timers" do
  def log_after_click(body)
    s = simulated_session(lambda {|env|
      doc = env['PATH_INFO'] == '/p' ? %q(<script>opener.L.push('popup-script')</script>) : "<script>const L = window.L = [];</script>#{body}"
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{doc}"]]
    })
    s.visit '/'
    s.find('#go').click
    s.document.synchronize(3) { s.evaluate_script('L.includes("popup-script") && L.includes("t30")') or raise Capybara::ElementNotFound }
    s.evaluate_script('L.join(" ")')
  end

  it "runs the opener's zero timers before the script of a document open() navigated it to" do
    log = log_after_click(<<~HTML)
      <button id="go">go</button>
      <script>document.getElementById('go').onclick = () => { open('/p'); setTimeout(() => L.push('t0'), 0); setTimeout(() => L.push('t30'), 30); };</script>
    HTML
    expect(log).to eq('t0 popup-script t30')
  end

  it "runs them before the script of a document a followed hyperlink opened" do
    log = log_after_click(<<~HTML)
      <a id="go" href="/p" target="_blank" rel="opener">go</a>
      <script>document.getElementById('go').onclick = () => { setTimeout(() => L.push('t0'), 0); setTimeout(() => L.push('t30'), 30); };</script>
    HTML
    expect(log).to eq('t0 popup-script t30')
  end

  it 'runs them before the script of a document a submitted form opened' do
    log = log_after_click(<<~HTML)
      <button id="go">go</button><form id="f" action="/p" target="_blank" rel="opener"></form>
      <script>document.getElementById('go').onclick = () => { document.getElementById('f').submit(); setTimeout(() => L.push('t0'), 0); setTimeout(() => L.push('t30'), 30); };</script>
    HTML
    expect(log).to eq('t0 popup-script t30')
  end
end

# Each hyperlink followed makes its window as it is followed (HTML "follow the hyperlink": the navigable chosen, a new one
# made, before it is navigated) — three clicked in one task three windows, and one clicked before an `open()` navigated
# before that one's. Chrome 158 and Firefox 159, rvw `R11`, `R13`.
RSpec.describe 'the windows hyperlinks followed in one task open' do
  it 'opens one each, navigated in the order they were followed' do
    s = simulated_session(lambda {|env|
      doc = if env['PATH_INFO'] == '/p'
        %q(<script>opener.L.push(location.search)</script>)
      else
        <<~HTML
          <script>const L = window.L = [];</script>
          <a id="a" href="/p?1" target="_blank" rel="opener">a</a><a id="c" href="/p?2" target="_blank" rel="opener">c</a><button id="go">go</button>
          <script>document.getElementById('go').onclick = () => { document.getElementById('a').click(); document.getElementById('c').click(); open('/p?3'); };</script>
        HTML
      end
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{doc}"]]
    })
    s.visit '/'
    opened = s.windows.size
    s.find('#go').click
    s.document.synchronize(3) { s.evaluate_script('L.length') == 3 or raise Capybara::ElementNotFound }
    expect(s.evaluate_script('L.join(" ")')).to eq('?1 ?2 ?3')
    expect(s.windows.size - opened).to eq(3)
  end
end

# …and each form submitted, as it is submitted (HTML "submit": the navigable chosen before the navigation is planned) —
# one form submitted twice and another once in one task three windows, a GET's and a POST's alike, with or without their
# opener. Chrome 158 and Firefox 159, rvw `V11`.
RSpec.describe 'the windows forms submitted in one task open' do
  def app(forms)
    lambda {|env|
      request = Rack::Request.new(env)
      doc = if request.path == '/p'
        %(<script>localStorage.sent = (localStorage.sent || '') + ' #{request.request_method.downcase}:#{request.params['q']}';</script>)
      else
        <<~HTML
          #{forms}<button id="go">go</button>
          <script>document.getElementById('go').onclick = () => { for (const id of ['f', 'g', 'f']) document.getElementById(id).submit(); };</script>
        HTML
      end
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\"><body>#{doc}"]]
    }
  end

  def sent_after_click(session)
    session.visit '/'
    opened = session.windows.size
    session.find('#go').click
    expect(session.windows.size - opened).to eq(3)
    session.document.synchronize(3) { session.evaluate_script('(localStorage.sent || "").trim().split(" ").length') == 3 or raise Capybara::ElementNotFound }
    session.evaluate_script('localStorage.sent.trim().split(" ")')
  end

  it 'opens one each for the opener to reach, navigated in the order they were submitted' do
    session = simulated_session(app(<<~HTML))
      <form id="f" action="/p" target="_blank" rel="opener"><input name="q" value="1"></form>
      <form id="g" action="/p" target="_blank" rel="opener" method="post"><input name="q" value="2"></form>
    HTML
    expect(sent_after_click(session)).to eq(%w[get:1 post:2 get:1])
  end

  it 'opens one each without their opener' do
    session = simulated_session(app(<<~HTML))
      <form id="f" action="/p" target="_blank"><input name="q" value="1"></form>
      <form id="g" action="/p" target="_blank" method="post"><input name="q" value="2"></form>
    HTML
    expect(sent_after_click(session)).to match_array(%w[get:1 get:1 post:2])
  end
end
