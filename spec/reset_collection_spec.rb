# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/garbage'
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

  # …a collection that leaves the isolate's compilation cache: the next page's scripts are compiled against it, where
  # one that clears it first — the collection V8's public API makes (`low_memory_notification`) — has every script of the
  # page compiled anew, from source where no bytecode cache has it — several times the visit, held here as twice (the
  # least of three visits each, in the CPU time of the thread that compiles and runs the page: a wall clock read a loaded
  # machine's preemption into a visit, and the parallel collector's helpers into a process's CPU time).
  describe 'the code the next page runs again' do
    let(:app) {
      functions = Array.new(20_000) {|i| "(function f#{i}(a, b) { var c = a + b * #{i}; return c > 0 ? c : -c; })(#{i}, 2);" }.join("\n")
      lambda {|env|
        case env['PATH_INFO']
        when '/big.js' then [200, {'content-type' => 'text/javascript'}, [functions]]
        when '/mod.js' then [200, {'content-type' => 'text/javascript'}, ['export const answer = 42;']]
        else
          [200, {'content-type' => 'text/html'}, [<<~HTML]]
            <!DOCTYPE html><meta charset="utf-8"><script src="/big.js"></script><script type="module" src="/mod.js"></script>
          HTML
        end
      }
    }

    def runtime(session)
      session.driver.browser.instance_variable_get(:@runtime)
    end

    def visit_time(session)
      started = Process.clock_gettime(Process::CLOCK_THREAD_CPUTIME_ID)
      session.visit '/'
      Process.clock_gettime(Process::CLOCK_THREAD_CPUTIME_ID) - started
    end

    # The least of three visits after `between`, the least of three after a collection that cleared the cache, with no
    # bytecode cache to compile from either; and how many of the collections the reset or rebuild makes came before the
    # first three. Those three compile the page's script and module against the cache itself: none clears it, and
    # neither is looked for in the bytecode cache.
    def kept_and_cleared(session, &between)
      visit_time(session)
      collections = 0
      allow(Capybara::Simulated::V8Runtime).to receive(:engine_call).and_wrap_original {|call, realm, step, *args|
        collections += 1 if step == 'collectDiscarded'
        call.call(realm, step, *args)
      }
      allow(Capybara::Simulated::ScriptCache).to receive(:lookup).and_call_original
      kept = nil
      expect {
        kept = Array.new(3) {
          between.call
          visit_time(session)
        }
      }.not_to(change { Capybara::Simulated::Native.compilation_cache_clears })
      expect(Capybara::Simulated::ScriptCache).not_to have_received(:lookup)
      collected = collections
      allow(Capybara::Simulated::ScriptCache).to receive(:lookup).and_return(nil)
      cleared   = Array.new(3) {
        runtime(session).ctx.instance_variable_get(:@iso).low_memory_notification
        visit_time(session)
      }
      [kept.min, cleared.min, collected]
    end

    it 'is kept by the collection at a session reset' do
      stub_const('Capybara::Simulated::V8Runtime::RESET_GC_MB', 1)
      session                    = simulated_session(app)
      kept, cleared, collections = kept_and_cleared(session) { session.reset! }
      expect(kept).to be < cleared / 2
      expect(collections).to eq(3)
    end

    # …and by the one any rebuild makes past the memory ceiling, a navigation's here
    it 'is kept by the collection past the memory ceiling' do
      stub_const('Capybara::Simulated::V8Runtime::RESET_GC_MB', 0)
      stub_const('Capybara::Simulated::V8Runtime::GC_PRESSURE_MB', 1)
      session                    = simulated_session(app)
      kept, cleared, collections = kept_and_cleared(session) {}
      expect(kept).to be < cleared / 2
      expect(collections).to eq(3)
    end

    # …where a collection did clear it, the page's scripts and modules go the bytecode cache's way again, as they did
    # the first time: none of them is compiled from source as though it had been compiled before.
    it 'is looked for in the bytecode cache once a collection has cleared the cache' do
      session = simulated_session(app)
      session.visit '/'
      allow(Capybara::Simulated::ScriptCache).to receive(:lookup).and_call_original
      session.visit '/'
      expect(Capybara::Simulated::ScriptCache).not_to have_received(:lookup)
      collect_garbage(session)
      session.visit '/'
      expect(Capybara::Simulated::ScriptCache).to have_received(:lookup).with(anything, anything)
      expect(Capybara::Simulated::ScriptCache).to have_received(:lookup).with(anything, anything, kind: :module)
    end
  end
end
