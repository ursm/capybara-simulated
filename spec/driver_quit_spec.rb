# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `quit` closes the session's browser, as a real driver's ends its browser's process: Capybara's `Session#quit` asks it
# of a driver that has one and drops the driver, and a suite that keeps the driver (`page.driver.quit`) is answered by
# a browser launched anew. A driver with no `quit` was dropped as it was — its isolate alive beside the next one's.
RSpec.describe 'Driver#quit' do
  let(:app) do
    lambda {|env|
      case env['PATH_INFO']
      when '/set'
        [200, {'content-type' => 'text/html', 'set-cookie' => 'seen=yes; Path=/'}, [<<~HTML]]
          <!doctype html><meta charset="utf-8"><script>localStorage.setItem('kept', 'yes')</script><p>set</p>
        HTML
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!doctype html><meta charset="utf-8">
          <p id="cookie">#{env['HTTP_COOKIE'].to_s.empty? ? 'none' : env['HTTP_COOKIE']}</p>
          <p id="storage"></p>
          <script>document.getElementById('storage').textContent = String(localStorage.getItem('kept'))</script>
        HTML
      end
    }
  end
  let(:session) { simulated_session(app) }

  def runtime_of(browser) = browser.instance_variable_get(:@runtime)

  it "disposes the isolate of the driver Capybara's Session#quit drops" do
    session.visit('/set')
    driver  = session.driver
    runtime = runtime_of(driver.browser)
    expect(runtime.ctx).not_to be_nil

    session.quit

    expect(runtime.ctx).to be_nil
    expect(session.driver).not_to equal(driver)
    session.visit('/show')
    expect(session.find('#cookie').text).to eq('none')
    expect(session.find('#storage').text).to eq('null')
  end

  it 'answers a driver the suite kept from a browser launched anew' do
    session.visit('/set')
    driver  = session.driver
    runtime = runtime_of(driver.browser)
    session.open_new_window

    driver.quit

    expect(runtime.ctx).to be_nil
    expect(driver).to be_disposed
    session.visit('/show')
    expect(driver).not_to be_disposed
    expect(runtime_of(driver.browser)).not_to equal(runtime)
    expect(driver.window_handles.size).to eq(1)
    expect(session.find('#cookie').text).to eq('none')
    expect(session.find('#storage').text).to eq('null')
  end

  it 'opens a window in a browser launched anew' do
    driver = session.driver
    driver.quit

    session.switch_to_window(session.open_new_window)

    expect(driver.window_handles.size).to eq(2)
    expect(session.evaluate_script('1 + 1')).to eq(2)
  end

  it 'addresses a window command to a browser launched anew' do
    session.visit('/set')
    driver = session.driver
    driver.quit

    session.current_window.resize_to(500, 400)

    expect(driver).not_to be_disposed
    expect(session.current_window.size).to eq([500, 400])
    expect(driver.window_handles).to eq([Capybara::Simulated::Driver::PRIMARY_HANDLE])
  end

  it 'names no window of the browser launched anew by a handle of the closed one' do
    driver = session.driver
    closed = session.open_new_window
    driver.quit

    expect(session.open_new_window).not_to eq(closed)
  end

  it 'is stepped from the thread that launches it anew' do
    driver = session.driver
    driver.quit

    thread = Thread.new { driver.browser }.join

    expect(driver.owner_thread).to equal(thread)
  end

  def live_drivers = [].tap {|ds| Capybara::Simulated::Driver.each_live_on_thread(Thread.current) {|d| ds << d } }

  # A closed browser has no window to step, and what only ends something or asks after it launches none: a driver
  # configured with a viewport builds its window's isolate as it launches, and one launched as it quit — or as
  # Capybara reset its session, or a test's end asked whether it was tracing — held that isolate, unused, for as long
  # as the driver lived.
  it 'stays closed, with no isolate, until a command needs a browser' do
    driver = simulated_driver(app, viewport: [400, 300])
    driver.visit('/show')
    expect(live_drivers).to include(driver)
    closed = runtime_of(driver.browser)

    driver.quit
    driver.quit
    driver.reset!
    driver.switch_to_frame(:top)
    expect(driver.tracing?).to be(false)
    expect(driver.trace_screenshot).to be_nil

    expect(driver).to be_disposed
    expect(live_drivers).not_to include(driver)
    expect(runtime_of(driver.instance_variable_get(:@browser))).to equal(closed)
    expect(closed.ctx).to be_nil
    driver.visit('/show')
    expect(live_drivers).to include(driver)
    expect(driver.evaluate_script('innerWidth')).to eq(400)
  end

  it "is not launched by the reset of Capybara's session" do
    session.visit('/set')
    driver = session.driver
    driver.quit

    session.reset!

    expect(driver).to be_disposed
  end
end
