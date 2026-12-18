# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A session's reset discards every document of its isolate, and V8 keeps what each one held until its next full GC,
# which the heap's own limit starts only once it is a few times its live size. So a reset makes one itself once the
# heap has grown far enough since the last it made (V8Runtime#relieve_heap_pressure): what the pages before held —
# here sixteen megabytes each, kept by their windows — is gone as it returns, with no collection asked for here.
RSpec.describe 'collecting at a session reset' do
  megabyte = 1_048_576

  def used_heap(session)
    session.driver.browser.instance_variable_get(:@runtime).ctx.heap_statistics[:used_heap_size]
  end

  describe 'what the pages before held' do
    let(:app) {
      lambda {|_env|
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><meta charset="utf-8"><body><script>window.held = new Array(2_000_000).fill(1);</script>
        HTML
      }
    }

    def growth_over_two_pages(threshold)
      stub_const('Capybara::Simulated::V8Runtime::RESET_GC_MB', threshold)
      session = simulated_session(app)
      session.reset!
      fresh = used_heap(session)
      2.times do
        session.visit '/'
      end
      session.reset!
      used_heap(session) - fresh
    end

    it 'is freed once the heap has grown past the threshold' do
      expect(growth_over_two_pages(16)).to be < 8 * megabyte
    end

    it 'is kept below it' do
      expect(growth_over_two_pages(100_000)).to be > 16 * megabyte
    end
  end

  # …a collection that leaves the isolate's compilation cache: the next page's scripts are compiled against
  # it, where the collection V8's public API makes (`low_memory_notification`) clears it first and every script of the
  # page is compiled anew — several times the visit, held here as twice (the least of three visits each, so a pause in
  # one is none in the figure).
  it 'keeps the code the next page runs again' do
    stub_const('Capybara::Simulated::V8Runtime::RESET_GC_MB', 1)
    functions = Array.new(20_000) {|i| "(function f#{i}(a, b) { var c = a + b * #{i}; return c > 0 ? c : -c; })(#{i}, 2);" }.join("\n")
    app       = lambda {|env|
      body = env['PATH_INFO'] == '/big.js' ? functions : '<!DOCTYPE html><meta charset="utf-8"><script src="/big.js"></script>'
      [200, {'content-type' => env['PATH_INFO'] == '/big.js' ? 'text/javascript' : 'text/html'}, [body]]
    }
    session   = simulated_session(app)
    visit     = lambda {
      started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      session.visit '/'
      Process.clock_gettime(Process::CLOCK_MONOTONIC) - started
    }
    visit.call
    kept    = Array.new(3) {
      session.reset!
      visit.call
    }
    cleared = Array.new(3) {
      session.driver.browser.instance_variable_get(:@runtime).ctx.low_memory_notification
      visit.call
    }
    expect(kept.min).to be < cleared.min / 2
  end
end
