# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What a command costs the page. A browser's page lives through the round trip of every command a driver sends it, and
# through every `sleep` of its test, so a test that only looks, again and again, still sees its page move. The driver
# gives the page that time by the command — a find's round trip before it looks (`Browser#query_round_trip`), a read's
# owed to the next step of known length (`#read_round_trip`), a test's sleep whole (`SleepHook`) — and never by the wall
# clock: what a test reads does not depend on how fast its own Ruby ran between two commands.
RSpec.describe "a command's round trip as its page's time" do
  # A page whose event loop always has work (an interval), as an app's does: a clock stands still on an idle one.
  def page_app(body = '')
    html = "<!doctype html><html><head><meta charset=utf-8></head><body><p id=\"st\">pending</p>#{body}" \
           '<script>setInterval(() => {}, 1000)</script></body></html>'
    ->(_env) { [200, {'content-type' => 'text/html'}, [html]] }
  end

  # (…the page's clock, read without a command of the driver's: no round trip, no step)
  # (…its event loop's clock, as its steps moved it: `performance.now()` reads the time the page's own scripts took
  # on top of it)
  def page_time(session) = session.driver.browser.instance_variable_get(:@runtime).clock.round

  # The test's own time between two commands, which no clock of the page's follows: not `Kernel#sleep` on the test's
  # thread, which is the page's time too (below).
  def stall = Thread.new { sleep 0.07 }.join

  find_ms = Capybara::Simulated::Browser::FIND_ROUND_TRIP_MS
  read_ms = Capybara::Simulated::Browser::READ_ROUND_TRIP_MS

  it 'costs a find the same time whatever the test took between two' do
    s = simulated_session(page_app)
    s.visit '/'

    began = page_time(s)
    5.times { s.driver.find_css('#st') }
    expect(page_time(s) - began).to eq(5 * find_ms)

    began = page_time(s)
    5.times do
      stall
      s.driver.find_css('#st')
    end
    expect(page_time(s) - began).to eq(5 * find_ms)
  end

  # A state a timer ends is read for as many commands as the timer is round trips away — the same number every run.
  # (Under the wall clock a find stepped the page a whole poll step once 50 ms of the test's time had passed: the
  # stalled run read `done` at its first look.)
  it 'reads a transient state through the same number of finds, stalled or not' do
    looks = lambda do |stalled|
      s = simulated_session(page_app)
      s.visit '/'
      s.execute_script("setTimeout(() => { document.getElementById('st').textContent = 'done'; }, 50)")
      Array.new(25) {
        stall if stalled
        s.driver.find_css('#st')
        s.driver.browser.peek_script("document.getElementById('st').textContent")
      }
    end

    unstalled = looks.call(false)
    expect(looks.call(true)).to eq(unstalled)
    expect(unstalled.index('done')).to eq((50.0 / find_ms).ceil - 1)
  end

  # The reads of one query's results are of one moment of the page; the time they took passes with the next query.
  it "owes a read's time to the next query" do
    s = simulated_session(page_app('<input id="in" value="v">'))
    s.visit '/'
    input = s.driver.find_css('#in').first

    began = page_time(s)
    expect([input.visible?, input['id'], input.value, input.disabled?]).to eq([true, 'in', 'v', false])
    expect(page_time(s) - began).to eq(0)

    s.driver.find_css('#in')
    expect(page_time(s) - began).to eq(find_ms + (4 * read_ms))
  end

  # …and to no command after them but that: the reads of an idle page before an action are no time of what the action
  # starts.
  it "passes no read's time after an action that came between" do
    html = <<~HTML
      <!doctype html><html><head><meta charset=utf-8></head><body><p id="st">pending</p>
      <button id="b" onclick="setTimeout(() => { document.getElementById('st').textContent = 'done'; }, 400)">go</button></body></html>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    button = s.driver.find_css('#b').first
    300.times { button.visible? }

    button.click
    s.driver.find_css('#st')
    expect(s.driver.browser.peek_script("document.getElementById('st').textContent")).to eq('pending')
  end

  # …unless the test polls one: the same read of the same element again takes what is owed itself, so a loop with no
  # query and no sleep in it still sees its page move — a round trip a read.
  it 'passes the time of a read repeated on one element as it is read' do
    s = simulated_session(page_app)
    s.visit '/'
    s.execute_script("setTimeout(() => { document.getElementById('st').className = 'done'; }, 50)")
    st = s.driver.find_css('#st').first

    began = page_time(s)
    reads = 1
    reads += 1 until st['class'] == 'done' || reads > 1000
    expect(reads).to eq((50.0 / read_ms).ceil - 1)
    expect(page_time(s) - began).to eq(reads * read_ms)
  end

  it "leaves an idle page's clock where it is" do
    html = '<!doctype html><html><head><meta charset=utf-8></head><body><p id="st">idle</p></body></html>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'

    began = page_time(s)
    5.times { s.driver.find_css('#st').first.visible? }
    expect(page_time(s) - began).to eq(0)
  end

  # A test's sleep is its page's time whatever its length — a helper's `sleep(0.05)` between two looks as its
  # `sleep(0.3)` — and with it what the reads before it took.
  it "passes a test's sleep for its page, however short" do
    s = simulated_session(page_app)
    s.visit '/'
    s.execute_script(<<~JS)
      setTimeout(() => { document.getElementById('st').textContent = 'soon'; }, 40);
      setTimeout(() => { document.getElementById('st').textContent = 'later'; }, 80);
    JS

    began = page_time(s)
    sleep 0.05
    expect(page_time(s) - began).to eq(50)
    expect(s.driver.browser.peek_script("document.getElementById('st').textContent")).to eq('soon')

    s.driver.find_css('#st').first.visible?
    sleep 0.02
    expect(page_time(s) - began).to eq(50 + find_ms + read_ms + 20)
  end

  # …but not a matcher's own sleep between two tries, which is the step its failed try owed the page
  # (matcher_retry_spec.rb) — nor one that follows a matcher's last question once the page was asked something else.
  it "takes a sleep after a matcher's question for the test's once the page was asked something else" do
    s = simulated_session(page_app)
    s.visit '/'

    # (Capybara asks `wait?` before the first find of an XPath query with `text:`, and sleeps after none)
    expect(s.has_selector?(:xpath, '//p', text: 'pending')).to be(true)
    began = page_time(s)
    sleep 0.03
    expect(page_time(s) - began).to eq(30 + read_ms)
  end

  # …nor one of another length than a retry interval's, whatever a matcher asked last: its last question, as its wait
  # ran out, has no sleep of its own to follow.
  it "takes a sleep longer than a retry interval for the test's right after a matcher gave up" do
    spent = lambda do |slept|
      s = simulated_session(page_app)
      s.visit '/'
      began = page_time(s)
      expect(s.has_css?('#missing', wait: 0)).to be(false)
      sleep slept if slept
      page_time(s) - began
    end

    expect(spent.call(0.05) - spent.call(nil)).to eq(50)
  end

  # …nor one of a window closed since its matcher asked, which has no page left to owe: the sleep is the test's.
  ['', 'noopener'].each do |features|
    it "takes a sleep for the test's once the window a matcher asked in is closed (window.open features #{features.inspect})" do
      s = simulated_session(page_app('<div id="menu" style="display: none">menu</div>'))
      s.visit '/'
      popup = s.window_opened_by { s.execute_script("window.open('/', '_blank', '#{features}')") }
      s.within_window(popup) do
        expect(s.has_css?('#menu', wait: 0)).to be(false)
        popup.close
      end

      began = page_time(s)
      sleep s.config.default_retry_interval
      # (…with what the matcher's own read in a pop-up of this event loop's still owed)
      interval_ms = (s.config.default_retry_interval * 1000).round
      expect(page_time(s) - began).to eq(interval_ms + (features.empty? ? read_ms : 0))
    end
  end
end
