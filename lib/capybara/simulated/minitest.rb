# frozen_string_literal: true

require 'minitest'
require_relative 'trace_persistence'

# Minitest integration for trace file output. Require it from your
# `test_helper` / `application_system_test_case.rb`:
#
#   require 'capybara/simulated/minitest'
#
# With `CSIM_TRACE_DIR=/path/to/dir` set, each test that recorded a trace
# is persisted to `<dir>/<Class_test_name>-<digest>.json` after it runs. Inert
# when the env var is unset. Whether a trace is recorded at all is
# governed separately by `CSIM_TRACE` (off / on-failure / full) — see
# Browser. Render a saved trace into an HTML viewer with
# `capybara-simulated trace <file>.json`.
module Capybara
  module Simulated
    module MinitestTrace
      module_function

      # Paint each live trace's final state, while the page is still the one the test ended on, and read its console
      # messages (`Trace#resolve!`) while what reading one fetches is still that page's. The paint is stored on the trace so
      # `TracePersistence` finds it already taken; a passing test pays for none (`real_failures` is what decides), and
      # nothing here may raise into a teardown.
      def settle(test)
        failed = !real_failures(test).empty?
        Capybara::Simulated::Driver.each_live_on_thread(Thread.current) do |driver|
          next unless driver.respond_to?(:tracing?) && driver.tracing?

          if failed
            shot = driver.trace_screenshot
            driver.current_trace.metadata[:screenshot] = shot if shot
          end
          driver.current_trace.resolve!
        rescue Exception => e # rubocop:disable Lint/RescueException
          warn "capybara-simulated: trace settle failed: #{e.class}: #{e.message}"
        end
      end

      # The hooks that settle and persist each test's trace into `dir`, prepended to Minitest::Test so every test class
      # reaches them through `super`; each no-ops for a test whose drivers recorded nothing (`tracing?`).
      #
      # - `before_teardown` settles the trace (`settle`: the failure's screenshot, the console's source maps) while the
      #   page is still the one the test ended on. Minitest runs every `before_teardown` before any `teardown` or
      #   `after_teardown`, and those are where hosts reset the session: a Rails system test's `after_teardown` calls
      #   `Capybara.reset_sessions!` before its `super`, and a plain Minitest suite resets in `teardown`. A screenshot
      #   taken after that is of no page at all, and a source map would be fetched from the reset session after the
      #   app's data was rolled back. (RSpec's `prepend_after` already runs before the host's reset — `rspec.rb`.)
      # - `after_teardown` WRITES the trace after the host's teardown, `super` first, so the outcome stamped on it counts
      #   a failure the teardown itself raised.
      def hooks(dir)
        Module.new do
          define_method(:before_teardown) do
            Capybara::Simulated::MinitestTrace.settle(self)
          ensure
            super()
          end

          define_method(:after_teardown) do
            super()
          ensure
            begin
              fails = Capybara::Simulated::MinitestTrace.real_failures(self)
              Capybara::Simulated::TracePersistence.persist_all(
                dir,
                title:     "#{self.class}##{name}",
                file:      Capybara::Simulated::MinitestTrace.source_file(self),
                outcome:   fails.empty? ? 'passed' : 'failed',
                exception: fails.first&.message
              )
            rescue StandardError => e
              # Trace output must never turn a test red.
              warn "capybara-simulated: trace persist failed: #{e.message}"
            end
          end
        end
      end

      # Where the test method is defined, as `path:line` (best effort).
      def source_file(test)
        loc = test.class.instance_method(test.name).source_location
        loc && loc.join(':')
      rescue NameError
        nil
      end

      # Skips aren't failures for outcome purposes. `::Minitest` —
      # unqualified `Minitest` here resolves to `Capybara::Minitest`
      # (Capybara ships that submodule), which has no `Skip`.
      def real_failures(test)
        test.failures.reject {|f| f.is_a?(::Minitest::Skip) }
      end
    end
  end
end

if (dir = ENV['CSIM_TRACE_DIR']) && !dir.empty?
  FileUtils.mkdir_p(dir)
  Minitest::Test.prepend(Capybara::Simulated::MinitestTrace.hooks(dir))
end
