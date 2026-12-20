# frozen_string_literal: true

require 'capybara'
require 'capybara/simulated/version'
require 'capybara/simulated/driver'

module Capybara
  module Simulated
    # The device the NEXT `:simulated` driver Capybara builds is made with — its viewport (`[width, height]`) and its user
    # agent — for a harness that registers no driver of its own but runs a host's `driven_by :simulated` (an app's own
    # system test case), and wants a shape the host asked of its real browser: Discourse's `mobile: true` describes, which
    # read both viewport breakpoints and the user agent, so both are set together. Set just before the session is built;
    # read and cleared, both at once and under a lock, as the `:simulated` driver is (`take_next_driver_shape`), so the
    # shape lands on one driver and no other. A suite that builds its drivers itself passes `Driver.new(app, viewport:,
    # user_agent:)` instead.
    NEXT_DRIVER_LOCK = Mutex.new

    class << self
      attr_reader :next_driver_viewport, :next_driver_user_agent

      def next_driver_viewport=(size)
        NEXT_DRIVER_LOCK.synchronize { @next_driver_viewport = size }
      end

      def next_driver_user_agent=(user_agent)
        NEXT_DRIVER_LOCK.synchronize { @next_driver_user_agent = user_agent }
      end

      # `[viewport, user_agent]` for the driver being built, cleared for the one after it.
      def take_next_driver_shape
        NEXT_DRIVER_LOCK.synchronize do
          shape = [@next_driver_viewport, @next_driver_user_agent]
          @next_driver_viewport = @next_driver_user_agent = nil
          shape
        end
      end

      # Empty every live session's HTTP cache (see `Driver#clear_http_cache`) — the
      # module-level form for a hook that holds no session.
      def clear_http_cache = Driver.clear_http_caches
    end
  end
end

Capybara.register_driver :simulated do |app|
  viewport, user_agent = Capybara::Simulated.take_next_driver_shape
  Capybara::Simulated::Driver.new(app, viewport: viewport, user_agent: user_agent)
end

# Capybara raises what the app raised at `visit`, `refresh`, `reset!` and a failed `synchronize`, all by
# `Session#raise_server_error!`, which asks its server — none here: `needs_server?` is false — so the driver, which stands in
# for that server (`Driver#app_raised`), is asked too. As Capybara has it: `server_errors` and `raise_server_errors` the
# session's to say, the errors let go of either way, and its cause Capybara's own words.
Capybara::Session.prepend(Module.new {
  def raise_server_error!
    super
    return unless @driver.respond_to?(:take_app_errors) && (errors = @driver.take_app_errors) && config.raise_server_errors

    error = errors.each_value.find {|e| config.server_errors.any? {|kind| e.is_a?(kind) } } or return
    begin
      raise Capybara::CapybaraError, 'Your application server raised an error - It has been raised in your test code because Capybara.raise_server_errors == true'
    rescue Capybara::CapybaraError => capy_error # rubocop:disable Naming/RescuedExceptionsVariableName
      raise error, cause: capy_error
    end
  end
})
