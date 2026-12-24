# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

RSpec.describe 'driver settings and teardown' do
  # Every boolean CSIM_* switch reads one way: `CSIM_CLOCK_WALL=0` turned the wall clock ON while it was read as "set".
  describe 'Capybara::Simulated.env_flag?' do
    def flag(value, **opts)
      saved = ENV['CSIM_SPEC_FLAG']
      ENV['CSIM_SPEC_FLAG'] = value
      Capybara::Simulated.env_flag?('CSIM_SPEC_FLAG', **opts)
    ensure
      ENV['CSIM_SPEC_FLAG'] = saved
    end

    it 'is on for 1 / true / on / yes, off for anything else, its default where unset or empty' do
      expect(%w[1 true TRUE on yes].map {|v| flag(v) }).to all(be(true))
      expect(%w[0 false off no nope].map {|v| flag(v, default: true) }).to all(be(false))
      expect([flag(nil), flag(''), flag(nil, default: true), flag(' ', default: true)]).to eq([false, false, true, true])
    end
  end

  # The device the next `:simulated` driver is made with goes to that driver alone.
  it "hands the next driver's shape over once" do
    Capybara::Simulated.next_driver_viewport   = [390, 844]
    Capybara::Simulated.next_driver_user_agent = 'Mobile'
    expect(Capybara::Simulated.take_next_driver_shape).to eq([[390, 844], 'Mobile'])
    expect(Capybara::Simulated.take_next_driver_shape).to eq([nil, nil])
  end

  # A user agent set for the session is let go of again: its live page's navigator answers the driver's own, as the
  # requests that follow send it, and so does the next one's after a reset.
  it 'goes back to its own user agent' do
    driver = Capybara::Simulated::Driver.new(->(_) { [200, {'content-type' => 'text/html'}, ['<p>x</p>']] })
    asked  = -> { driver.evaluate_script('navigator.userAgent') }
    driver.visit('/')
    driver.browser.default_user_agent = 'Foo/1'
    expect(asked.call).to eq('Foo/1')
    driver.browser.default_user_agent = nil
    expect(asked.call).to eq(Capybara::Simulated::Browser::USER_AGENT)
    driver.browser.default_user_agent = 'Foo/1'
    driver.reset!
    driver.browser.default_user_agent = nil
    driver.visit('/')
    expect(asked.call).to eq(Capybara::Simulated::Browser::USER_AGENT)
  ensure
    driver&.quit
  end

  # A window's teardown is steps that each let go of what no other does: one that raises is warned of, and the rest —
  # its isolate's disposal among them — still run.
  it 'runs every teardown step of a window whatever one of them raises' do
    driver = Capybara::Simulated::Driver.new(->(_) { [200, {'content-type' => 'text/html'}, ['<p>x</p>']] })
    driver.visit('/')
    browser = driver.browser
    runtime = browser.instance_variable_get(:@runtime)
    allow(browser).to receive(:reset_websockets).and_raise(IOError, 'half-closed')
    expect(runtime).to receive(:dispose).and_call_original
    expect { driver.dispose }.to output(/teardown step failed: IOError: half-closed/).to_stderr
  end
end
