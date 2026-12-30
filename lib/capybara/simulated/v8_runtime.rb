# frozen_string_literal: true

# V8 runtime on rusty_racer. The DOM lives in JS; this class owns the
# V8 isolate/context pair, the warm snapshot, the host-fn callbacks the
# bridge reaches back through, and the per-visit `rebuild_ctx` dance.

require 'fileutils'
require 'openssl'
require 'uri'
require 'weakref'

# csim's own native extension: the V8 engine (rusty_racer, linked as a library)
# plus the native DOM, in one cdylib. Loading it defines RustyRacer::* and
# installs the native DOM into every realm. Required BEFORE 'rusty_racer' so the
# gem's Ruby file adds its API wrappers without loading a second V8 .so.
#
# A source install and `rake compile` build the one beside this file; a platform
# gem carries none there, but one build per Ruby minor version, under
# <major.minor>/ (an extension is built against one Ruby's ABI). The one beside
# wins, so a checkout's fresh `rake compile` is never shadowed by a platform
# build left behind. Picked by existence rather than by rescuing a LoadError,
# so a build that is there but fails to load says why.
if File.exist?(File.join(__dir__, "csim_native.#{RbConfig::CONFIG['DLEXT']}"))
  require_relative 'csim_native'
else
  require_relative "#{RUBY_VERSION[/\A\d+\.\d+/]}/csim_native"
end
require 'rusty_racer'

require_relative 'runtime_shared'
require_relative 'host_fns'
require_relative 'script_cache'
require_relative 'worker_runtime'
require_relative 'env'


begin
  stack_kb = (ENV['CSIM_V8_STACK_KB'] || '2000').to_i
  RustyRacer::Platform.set_flags!(stack_size: stack_kb)
  # Default V8 old-space cap is ~1.4 GB, which OOMs on workloads that
  # marshal large pixel buffers across postMessage (Discourse's
  # media-optimization-worker hands a 317 MB raw RGBA frame from an
  # 8900×8900 fixture through the transfer-buffer path). Match
  # Discourse's own testem flag of 4 GB so the test fits.
  #
  # rusty_racer installs a near-heap-limit callback on every isolate,
  # so EXCEEDING this cap raises a catchable `RustyRacer::V8OutOfMemoryError`
  # (and the isolate recovers) instead of V8 aborting the whole process with a
  # fatal "Reached heap limit". So this value doubles as the memory backstop: a
  # runaway script fails one example, it doesn't kill the run. No per-isolate
  # `memory_limit` needed — the default protection catches at the cap.
  max_old_mb = (ENV['CSIM_V8_MAX_OLD_SPACE_MB'] || '4096').to_i
  RustyRacer::Platform.set_flags!('max-old-space-size': max_old_mb) if max_old_mb > 0
  # `WebAssembly.compile` / `instantiate` compile on the calling thread, their promise settled as any other: V8's
  # asynchronous compilation finishes on platform tasks of its own, which this driver's event loop — its own task
  # queues on a virtual clock — never runs as tasks (it pumps V8's message loop once a settle), so a page awaiting
  # its module waited for good.
  RustyRacer::Platform.set_flags!(:'no-wasm-async-compilation')
  # …and `compileStreaming` / `instantiateStreaming`, which V8 gives a context made once its embedder's hook is in —
  # an isolate's first is made before any of the engine's (wasm.rs), so a worker had neither; each realm's setup puts
  # the engine's hook in place of the one this flag gives.
  RustyRacer::Platform.set_flags!(:'wasm-test-streaming')
  # A function's source positions are kept as its bytecode is made, not collected as an error's `stack` first names it:
  # V8 parses the whole script again to collect a top-level frame's — a bundle of 7 MB, 1.3 billion instructions for one
  # `new Error().stack` (core-js reads one as it loads, cloning an Error) — and again each time its bytecode is dropped
  # and read back from the bytecode cache (script_cache.rb), which has none V8 had not collected.
  RustyRacer::Platform.set_flags!(:'no-enable-lazy-source-positions')
  # A function is optimized once it has run as often as V8 has any run, in each realm: never sooner for having been
  # optimized before. V8 remembers that on the code every realm of the isolate shares, and optimizes the function again
  # 30 calls into each later one — for a page that keeps its realm, a saving; for a realm a visit, each thrown away in a
  # moment, compilation over and over of what never runs long enough to repay it (a tenth of all V8 did over Avo's suite).
  RustyRacer::Platform.set_flags!(:'no-profile-guided-optimization')
  # `CSIM_V8_PROF=1` turns on V8's tick-sampling profiler. Output
  # lands in `isolate-*-v8.log`; process with:
  #   node --prof-process isolate-*-v8.log > prof.txt
  # (Standard Node distribution ships the post-processor; no extra
  # install needed.) The log is per-isolate, and warm-compile keeps one
  # isolate for the whole run, so expect a single aggregate log.
  if Capybara::Simulated.env_flag?('CSIM_V8_PROF')
    RustyRacer::Platform.set_flags!(:prof, 'logfile-per-isolate': nil)
  end
  # `CSIM_V8_FLAGS` passes arbitrary V8 flags through to
  # `set_flags_from_string` for perf experiments (JIT tier-up tuning,
  # GC, lite-mode). Whitespace-separated; each token is `--`-prefixed by
  # rusty's `set_flags!`, so write them WITHOUT the leading dashes:
  #   CSIM_V8_FLAGS='jitless'                 -> --jitless
  #   CSIM_V8_FLAGS='sparkplug no-turbofan'   -> --sparkplug --no-turbofan
  #   CSIM_V8_FLAGS='max-opt=1'               -> --max-opt=1
  # Flags may interact with the cached snapshot's compiled-code state, so
  # pair a sweep with `CSIM_SNAPSHOT_CACHE=off`.
  if (raw = ENV['CSIM_V8_FLAGS'].to_s.strip) && !raw.empty?
    flags = raw.split(/\s+/).map {|f| f.sub(/\A--/, '') }
    RustyRacer::Platform.set_flags!(*flags)
  end
rescue RustyRacer::PlatformAlreadyInitialized
end

module Capybara
  module Simulated
    class V8Runtime

      @@snapshot_lock = Mutex.new
      @@snapshot      = nil
      # Every isolate this process built, held WEAKLY (as `Driver.@@live` holds its drivers). The
      # at_exit sweep disposes whatever is still reachable then, so a run ends with V8's background
      # threads stopped rather than racing interpreter teardown — but a runtime the app has dropped
      # must not be kept alive merely to be swept: a STRONG entry here pinned every session for the
      # life of the process (~31 MB each), which is what exhausted memory on a long single-process
      # corpus run.
      #
      # This alone does NOT make a dropped session collectable, and nothing in csim can: rusty_racer
      # roots every ATTACHED host fn with `rb_gc_register_address`, and ours capture the Browser, so
      # root → Proc → Browser → V8Runtime → Ctx → Isolate is a cycle THROUGH a GC root, which
      # mark-and-sweep cannot break. Measured 2026-09-13: dropping fifteen sessions and forcing a full
      # GC reclaimed none of them (RSS +426 MB, all fifteen isolates alive); `Driver#dispose`, which
      # releases the context's procs, keeps RSS flat. So `dispose` remains mandatory for anything that
      # builds many sessions in one process until that rooting becomes a MARK from rusty_racer's own
      # wrapper — what this registry no longer does is add a second pin of csim's own.
      @@live_lock     = Mutex.new
      @@live          = []

      at_exit do
        @@live_lock.synchronize {
          @@live.each {|ref|
            c = (ref.__getobj__ rescue nil) or next
            begin
              c.terminate rescue nil
              c.dispose
            rescue StandardError
            end
          }
          @@live.clear
        }
      end

      # The host namespace rusty_racer installs into every context (main and per-frame) — on the realm's host object
      # (rusty_racer `HOST_OBJECT`), which no global holds: `drainMicrotasks()` (a native, rendezvous-free microtask
      # checkpoint), `contextGlobal(id)` / `contextOf(value)` (the per-frame realm machinery), and
      # `setPromiseRejectHandler`. The bindings take it as the realm is made (engine.js `hostNamespace`).
      HOST_NAMESPACE_NAME = '@RustyRacer'
      # …and on the same object, the steps every call of the host's into a realm goes to, by name (engine.js `hostSteps`):
      # none of them a property of any global, nor of anything a page's script can reach.
      ENGINE_PATHS = Hash.new {|paths, step| paths[step] = "@steps.#{step}".freeze }
      def self.engine_call(realm, step, *args) = step_of(realm, step).call(*args)
      # Step `step` of `realm` — a Ctx, or a frame realm's context — as a function (RustyRacer::Function) resolved once a
      # realm: a call of it walks no path. A Ctx keeps its own until a reset makes its realm again; a frame realm's, as long
      # as its context object lives. (…a step registered later — a worker's scope's — is on the host object as it is, and
      # found as it is first called.)
      FRAME_STEPS = ObjectSpace::WeakKeyMap.new
      def self.step_of(realm, step)
        return realm.step(step) if realm.is_a?(Ctx)

        (FRAME_STEPS[realm] ||= {})[step] ||= realm.function(ENGINE_PATHS[step])
      end

      # One isolate + its default context, presented as a single handle — the
      # shape the rest of the runtime (and `ScriptCache`) passes around.
      # rusty splits the VM into an `Isolate` (lifecycle / realms / microtasks /
      # terminate) and the `Context`s it hands out (eval / call / attach /
      # compile / reset); this class pairs them and replays recorded host-fn
      # attaches onto per-frame realm contexts (rusty's attach is per-context).
      class Ctx
        def initialize(snapshot: nil, timeout: 0)
          @iso        = RustyRacer::Isolate.new(host_namespace: HOST_NAMESPACE_NAME,
                                                snapshot:       snapshot,
                                                timeout_ms:     timeout.to_i)
          @ctx        = @iso.context
          @attached   = []
          @generation = 0
          @steps      = {}
          @untouched  = false
        end

        # ── Context surface ─────────────────────────────────────────
        # rusty drains microtasks at call-depth zero (V8's default kAuto
        # policy), so a returned eval/call has already run its end-of-script
        # microtasks.
        def eval(src)                               = touched.eval(src)
        def eval_void(src, filename: '<eval>')      = touched.eval_void(src, filename: filename)
        def eval_primitive(src, filename: '<eval>') = touched.eval_primitive(src, filename: filename)
        # The realm's step `name` (engine.js `hostSteps`), resolved as it is first called (`V8Runtime.step_of`).
        def step(name)
          @untouched &&= QUIET_STEPS.include?(name)
          @steps[name] ||= @ctx.function(ENGINE_PATHS[name])
        end

        # Whether the realm is as `init_page_realm` left it, holding the initial about:blank no script has run in and
        # nothing has been asked of but the QUIET_STEPS: those a session's reset ends with and a visit begins with, which
        # read the realm, collect what the last one left, or write what the document that loads into it is told anew.
        QUIET_STEPS = %w[
          clockTell collectDiscarded documentInit forgetOrigins frameNavigationLeft navigationAwaited realmIdentify
          setBrowsingContextGroup setClockEpoch setTraceActive timersActive timersIdle
        ].to_set.freeze
        def untouched? = @untouched
        def untouched! = @untouched = true
        private def touched
          @untouched = false
          @ctx
        end

        # Record every attach so `create_context` can replay them: the bridge
        # in a per-frame realm reaches the same Ruby host fns as the main
        # context, but rusty's attach is per-context.
        def attach(name, prc)
          @attached << [name, prc]
          touched.attach(name, prc)
        end

        # One rendezvous for the whole host-fn table (vs one per fn).
        def attach_many(fns)
          @attached.concat(fns.to_a)
          touched.attach_many(fns)
        end

        # Bumped on every realm reset: realm-bound caches (module handles)
        # key off `[object_id, generation]` so invalidation is intrinsic to
        # reset — the Ctx OBJECT survives a warm reset, so object_id alone
        # can't detect one.
        attr_reader :generation

        # Swap the realm for a snapshot-fresh one on the warm isolate. Per
        # rusty's contract the host fns die with the old context — drop the
        # replay record so the caller's re-attach doesn't accumulate stale
        # entries visit over visit.
        def reset
          touched.reset
          @attached.clear
          @steps.clear
          @generation += 1
        end

        def compile(src, **kw)        = touched.compile(src, **kw)
        def compile_module(src, **kw) = touched.compile_module(src, **kw)
        def synthetic_module(*value, **kw) = touched.synthetic_module(*value, **kw)

        # ── Isolate surface ─────────────────────────────────────────
        def terminate                        = @iso.terminate
        def dispose                          = @iso.dispose
        def perform_microtask_checkpoint     = @iso.perform_microtask_checkpoint
        # V8 heap accounting, for the per-visit heap-pressure relief in `rebuild_ctx`.
        def heap_statistics                  = @iso.heap_statistics
        # Run pending foreground platform tasks — chiefly the FinalizationRegistry cleanup callbacks
        # V8 posts when it collects an object one holds (a CSSOM rule's or sheet's, a TextDecoder's:
        # cssom.js, cascade.js, encoding.js), whose native state is freed only when these run, so the
        # browser pumps once per settle. Watchdog-bracketed inside rusty_racer. (A node's slot is not
        # among them: its handle frees it, at the next node made — node_handle.rs.)
        def pump_message_loop                = @iso.pump_message_loop

        def dynamic_import_handler=(prc)
          @iso.dynamic_import_handler = prc
        end

        # A per-iframe realm: a fresh context in the SAME isolate (shared heap,
        # own global + intrinsics). Carries `.id` / eval / call / dispose — the
        # rest of the surface `create_frame_realm` needs.
        #
        # `to_h` dedups re-attached names to their latest proc, matching
        # attach's override semantics. NOTE: context-bound fns
        # (`runScript*`, the module steps) get realm-bound
        # overrides in `create_frame_realm` after this replay.
        def create_context
          realm = @iso.create_context
          realm.attach_many(@attached.to_h)
          realm
        end
      end

      def self.snapshot
        @@snapshot_lock.synchronize { @@snapshot ||= build_snapshot }
      end

      # `Snapshot.new(source)` is non-deterministic — V8 embeds
      # transient allocator state in the produced bytes, so the same
      # source yields different blobs across runs. V8's bytecode-cache
      # validation (`ScriptCompiler::CompileUnboundScript` with
      # `kConsumeCodeCache`) keys on snapshot bytes, so re-`new`-ing in
      # each process makes cross-process `ScriptCache` hits get
      # rejected. Building once and persisting the dump fixes that:
      # every process boots off byte-identical snapshot bytes and
      # `cached_data` accepts.
      def self.build_snapshot
        cache_path = snapshot_cache_path
        return build_snapshot_uncached unless cache_path
        begin
          FileUtils.mkdir_p(File.dirname(cache_path))
          # Serialize concurrent cold boots (parallel test workers):
          # `Snapshot.new` is non-deterministic, so two processes racing the
          # build would persist different bytes and every ScriptCache entry
          # keyed to the loser's blob gets `cache_rejected` forever after.
          # One process builds under the lock; the rest load its bytes.
          File.open("#{cache_path}.lock", File::CREAT | File::RDWR) do |lock|
            lock.flock(File::LOCK_EX)
            if (bytes = read_verified_snapshot(cache_path))
              # (…in use: its mtime what the pruning of another key's measures it by — best-effort, a read-only cache
              # directory's snapshot loaded all the same)
              begin
                File.utime(nil, nil, cache_path)
              rescue SystemCallError
                nil
              end
              return RustyRacer::Snapshot.load(bytes)
            end
            snap  = build_snapshot_uncached
            # Persist + reload so this process also boots from the same
            # bytes other processes will load — the produce-side snapshot
            # must equal the consume-side snapshot for `cached_data` to
            # accept (see the build_snapshot header rationale).
            bytes = snap.dump
            persist_snapshot_bytes(bytes, cache_path)
            return RustyRacer::Snapshot.load(bytes)
          end
        rescue StandardError
          # Cache plumbing must never break boot; fall back to an
          # in-process build (we just lose the cross-process savings).
          build_snapshot_uncached
        end
      end

      def self.build_snapshot_uncached
        RustyRacer::Snapshot.new(RuntimeShared.snapshot_src)
      end

      # `Snapshot.load` doesn't validate — corrupt bytes surface as a V8
      # FATAL abort at the first `Isolate.new`, long past any rescue here.
      # Verify against the SHA sidecar written at persist time, so a
      # truncated / corrupted blob rebuilds instead of crash-looping every
      # subsequent run.
      def self.read_verified_snapshot(path)
        return nil unless File.exist?(path)
        bytes = File.binread(path)
        sha   = File.read("#{path}.sha256").strip
        OpenSSL::Digest::SHA256.hexdigest(bytes) == sha ? bytes : nil
      rescue StandardError
        nil
      end

      def self.snapshot_cache_path
        return nil unless Simulated.env_flag?('CSIM_SNAPSHOT_CACHE', default: true)
        dir = ENV['CSIM_SNAPSHOT_CACHE_DIR'] ||
              File.join(ENV['HOME'] || '/tmp', '.cache', 'capybara-simulated', 'snapshot')
        sha = OpenSSL::Digest::SHA256.hexdigest(RuntimeShared.snapshot_src)
        tag = cached_data_version_tag
        File.join(dir, "#{tag}-#{sha[0, 16]}.bin")
      end

      def self.persist_snapshot_bytes(bytes, path)
        tmp = "#{path}.#{Process.pid}.tmp"
        File.binwrite(tmp, bytes)
        File.write("#{path}.sha256", OpenSSL::Digest::SHA256.hexdigest(bytes))
        File.rename(tmp, path)
        prune_snapshot_cache(path)
      rescue StandardError
        # Best-effort: snapshot rebuild on every process is fine,
        # we just lose the cross-process startup savings.
      end

      # A multi-MB blob per bridge edit / V8 upgrade accrues forever
      # otherwise. The directory is shared by every tree on the machine — a
      # worktree with another bridge loads its own key concurrently — so only a
      # STALE entry goes (unused for `SNAPSHOT_STALE_S`: a load touches it), and
      # only under its lock, taken without waiting: one another process holds is
      # one being built or loaded, and deleting the lock file under it would let
      # a third build that key unserialized (different bytes, its ScriptCache
      # entries rejected).
      SNAPSHOT_STALE_S = 7 * 24 * 3600
      def self.prune_snapshot_cache(current)
        keep = File.basename(current)
        Dir.glob(File.join(File.dirname(current), '*.bin')).each do |f|
          next if File.basename(f) == keep || Time.now - File.mtime(f) < SNAPSHOT_STALE_S

          File.open("#{f}.lock", File::CREAT | File::RDWR) do |lock|
            next unless lock.flock(File::LOCK_EX | File::LOCK_NB)

            FileUtils.rm_f([f, "#{f}.sha256", "#{f}.lock"])
          end
        rescue StandardError
          next
        end
      end

      def initialize(browser)
        @browser = browser
        @ctx     = nil
        # The window's clock as its event loop tells it, at each move and each step's end, for any thread of the host to
        # read — a worker's following it among them — and the host's clock's offset its documents take (agent_clock.rs
        # `WindowClock`): told to each isolate as its page's realm is made (`init_page_realm`).
        @window_clock = Native::WindowClock.new
        # Every context is built from the base snapshot (bridge +
        # vendor bundle). Library scripts (`<script src>`) get evaluated
        # per-visit just like a real browser does on page navigation.
        # Pre-evaluating libraries into the snapshot heap is not safe:
        # jQuery's `readyList` Callbacks queue would carry `$(handler)`
        # registrations from a prior page's scripts, and a single
        # throwing handler (e.g. touching a DOM node that only existed
        # on the prior page) aborts iteration mid-fire and silently
        # drops every later callback — including the current page's.
        @snapshot = self.class.snapshot
        # `@compiled_module_urls` tracks the module URLs this isolate has
        # already compiled, for the no-cd path in `compile_fetched_module`. It
        # persists across warm realm resets (same isolate, warm in-memory
        # compilation cache) and is cleared on a true rebuild (different
        # isolate, cold cache) and once a collection has cleared the cache
        # (`@compiled_module_clears`, script.rs `compilation_cache_clears`). (A
        # classic script's twin is the isolate's own: script.rs
        # `scriptCompiledBefore`.)
        @compiled_module_urls   = {}
        @compiled_module_clears = Native.compilation_cache_clears
        # The used heap (bytes) the last collection `relieve_heap_pressure` made left.
        @heap_after_gc = 0
        # The number of the last module record made (`module_record`), the map's for it: one series for every realm.
        @module_record_seq = 0
      end

      def eval(code)         = walks_guarded { ctx.eval(code.to_s) }
      def eval_void(code)    = walks_guarded { ctx.eval_void(code.to_s) }
      # A step of the page's realm (`V8Runtime.engine_call`'s, spelled out on the hottest of the host's calls).
      def call(step, *args)
        result = outermost { ctx.step(step).call(*args) }
        ScriptCache.warm_pending!
        result
      end

      # A request of the host's into V8, the frame realms disposed meanwhile let go of once it is the outermost one and has
      # returned (`retire_realm`).
      # (…the drain none after a request that raised — no page microtask runs behind a call that failed — and none of its
      # own able to replace the request's result or exception: a terminated runaway, a host fn raising, logged)
      # (…its walks over a document's tree guarded: `walks_guarded`)
      private def outermost(&)
        @call_depth = (depth = @call_depth.to_i) + 1
        result = depth.zero? ? walks_guarded(top: true, &) : yield
        @call_depth = depth
        dispose_retired_realms(drain: true) if depth.zero? && @retired_realms
        result
      ensure
        if @call_depth != depth
          @call_depth = depth
          dispose_retired_realms(drain: false) if depth.zero? && @retired_realms
        end
      end
      # An entry of the host's into V8 none of its requests is under (`outermost`'s, an event-loop step, a document's
      # load, an eval): the walks over a document's tree and the frame builds it left open as it raised ended — a
      # termination runs no `finally` of the bindings', whose unload counters would otherwise stay raised, every
      # navigation of those documents ignored from then on, and whose build marks set, the frame never built again; and the
      # synchronous host waits it was inside, which kept the agent's script turn open for good. Only
      # those it began, numbered after the last as it was entered: not one under way below it, which another entry began
      # (unload_walks.rs `end_left_open_since`).
      # (`top`: none is, the caller's own depth count aside)
      private def walks_guarded(top: @call_depth.to_i.zero?)
        return yield unless top

        mark = Native.last_mark
        done = false
        result = yield
        done = true
        result
      ensure
        end_left_open_since(mark) if mark && !done
      end
      private def end_left_open_since(mark)
        ended = (V8Runtime.engine_call(@ctx, 'endLeftOpenSince', mark) if @ctx).to_i
        @browser.log_console('warn', "#{ended} unload walk(s) / frame build(s) / host wait(s) left open by a failed entry ended") if ended.positive?
      rescue StandardError
        nil
      end
      # A frame realm the page is done with, its context disposed once no request is under way: V8 refuses to dispose one
      # inside a microtask checkpoint or while a request of it is on the stack — a container's `load` listener removing its
      # frame is one, the load fired as a microtask — and RustyRacer's Context#dispose swallows the refusal, marking the
      # context disposed all the same, so the context and its realm's whole heap lived until the isolate did (161 contexts,
      # 748 MB for 120 frames removed so). A promise job of a realm disposed so that another realm queues later never runs:
      # RustyRacer repoints a retired context to a microtask queue it never drains.
      private def retire_realm(realm)
        (@retired_realms ||= []) << realm
      end
      # (…`drain`: the promise jobs queued in them run first — what a task of theirs settled as it was removed, an XHR's
      # events — each realm disposed whatever the drain did)
      private def dispose_retired_realms(drain:)
        realms, @retired_realms = @retired_realms, nil
        begin
          drain_microtasks if drain
        rescue StandardError => e
          @browser.log_console('warn', "microtask drain before disposing realms failed: #{e.message}")
        ensure
          realms.each {|realm| realm.dispose rescue nil }
        end
      end

      # Route a host-fn call into a specific frame realm's context — or the
      # main context when `realm_id` is nil/0. Each frame realm is a full
      # bridge with its OWN handle registry + `document`, so a node / query
      # op on a frame node (a `within_frame` body) must execute in that
      # realm; running it in the main context would dereference the handle
      # against the wrong registry. Callers (`Browser#dom_call`) gate on
      # `frame_realm_alive?` first, so a disposed realm surfaces as a stale
      # element rather than silently mis-resolving against the main registry.
      # (…a realm whose document is still parsing too: an image's response or an event source's event delivered while a
      # script its parser waits for is on its way)
      def realm_call(realm_id, step, *args)
        return call(step, *args) if realm_id.nil? || realm_id.zero?
        fr = frame_realm(realm_id)
        return call(step, *args) unless fr
        result = outermost { V8Runtime.engine_call(fr, step, *args) }
        ScriptCache.warm_pending!
        result
      end

      # Ids of every live frame / window realm in this isolate (excludes the main
      # realm, id 0). Used to fan a BroadcastChannel post out to sibling realms.
      def frame_realm_ids = frame_realms.keys

      # Is `realm_id` a live frame realm? A frame removed / re-navigated
      # mid-block disposes its realm (`disposeFrameRealm`) while the
      # Browser's `@current_realm_id` may still point at it; the Browser uses
      # this to raise a stale-element instead of running a frame handle op
      # against the main registry.
      def frame_realm_alive?(realm_id)
        !(realm_id.nil? || realm_id.zero?) && frame_realms.key?(realm_id)
      end
      # …or still loading: a frame whose document's parser-time script is running.
      def frame_realm_present?(realm_id)
        frame_realm_alive?(realm_id) || loading_frame_realms.key?(realm_id)
      end
      # …the frame realm itself, loading or loaded: nil for none.
      private def frame_realm(realm_id) = frame_realms[realm_id] || loading_frame_realms[realm_id]

      # bridge.js owns the virtual clock; Ruby still drives it because
      # Capybara's polling cadence is wall-clock-anchored. Use `call`
      # (function reference) rather than `eval` (string compile) — the
      # polling loop hits these every retry tick.
      def drain_timers(max_ms = nil)
        # The bridge's `drainTimers`/`runLoopStep` is a step of the agent's ONE
        # event loop, which runs the tasks of iframe realms and the windows this
        # isolate opened too (timers.js `runTaskIn`), so this one call covers them —
        # no separate Ruby-side fan-out (which would run their tasks twice).
        @browser.apply_controller_changes
        @browser.running_event_loop { walks_guarded { max_ms.nil? ? V8Runtime.engine_call(ctx, 'drainTimers') : V8Runtime.engine_call(ctx, 'drainTimers', max_ms.to_i) } }
      end

      # One event-loop step (task → microtask-checkpoint → render). Returns the
      # `{ 'fired', 'gen', 'dirtied' }` hash — `dirtied` (settleGen changed during
      # the step) is the authoritative find-cache-invalidation signal, since a
      # render-phase rAF / microtask-delivered MutationObserver can mutate the DOM
      # without firing a timer (fired == 0).
      # (…a worker's timer due within it a step of its own stopping at, the worker then running what is due before the
      # window goes on: Browser#worker_due_within, #run_workers_due — one virtual time for the two event loops, the
      # window's — `max_ms` reached all the same, its iteration budget shared, and the steps' answers folded: what fired,
      # in all, whether any dirtied, the last's frame and settle gen; one that `yield_on_gen` ended on a change the last)
      # (…what the service workers changed of their clients' control applied at each of its boundaries, before its tasks
      # run: Browser#apply_controller_changes, worker_delivery.rs `changes_hold`)
      # (…and a step over early at a task that asked a worker something — a fetch its service worker handles, timers.js
      # `askedWorker` — the worker run to that time, `run_workers_due`, before the window goes on from there)
      def run_loop_step(max_ms, max_iter = 10_000, yield_on_gen: false)
        left    = max_ms.to_i
        out     = nil
        waited  = 0.0
        loop do
          @browser.apply_controller_changes
          cut, spent = @browser.worker_due_within(left, waited)
          waited    += spent
          began      = clock
          # `runLoopStep` runs the tasks of child iframe realms itself, the
          # event loop's (timers.js `runTaskIn`): their fired/dirtied are in the result.
          r = @browser.running_event_loop { stepping { walks_guarded { V8Runtime.engine_call(ctx, 'runLoopStep', (cut || left), max_iter.to_i, !!yield_on_gen) } } }
          r = { 'fired' => 0, 'gen' => 0, 'dirtied' => false } unless r.is_a?(Hash)
          out = out ? out.merge(r, 'fired' => out['fired'].to_i + r['fired'].to_i, 'dirtied' => out['dirtied'] || r['dirtied']) : r
          # (…and a step over at the navigation turn, what it made due taken — off the stack, none from inside a call of the
          # host's into the window, whose caller's drain takes it — before what is due after it runs)
          navigated = r['navigation'] && @call_depth.to_i.zero? && !@stepping && @browser.take_frame_navigations_due
          out['gen'] = settle_gen if navigated
          break unless cut || r['asked'] || navigated

          # (…over where that has the page go on: `ending_at_page_plan`, `navigation_overtaken?`)
          break if navigated && (@browser.navigation_overtaken? || @browser.step_cut?)

          waited   += @browser.run_workers_due if cut || r['asked']
          left     -= r['asked'] || navigated ? clock - began : cut
          max_iter -= r['fired'].to_i
          break if max_iter <= 0 || (left <= 0 && !navigated) || left < 0 || (yield_on_gen && r['dirtied'])
        end
        out
      end

      # Whether the host is between its calls into the window — none of its requests under way, no step of the event loop's:
      # where a step may run (`run_navigation_turn`'s rule).
      def at_top_level? = @call_depth.to_i.zero? && !@stepping

      # …the event loop's navigation turn run, where one is queued (timers.js `queueNavigationTurn`), with what is due before
      # it, no clock advance: none from inside a call of the host's into the window, which a step must not nest in. Whether
      # one is queued still.
      def run_navigation_turn(max_iter)
        return true if @call_depth.to_i.positive? || @stepping

        run_loop_step(0, max_iter) if V8Runtime.engine_call(ctx, 'navigationTurnQueued') == true
        V8Runtime.engine_call(ctx, 'navigationTurnQueued') == true
      end

      # …the window's tasks due by `at`, a time its clock has passed — a page's timers a window that waited on a worker in
      # place (Browser#await_worker_reply) owes from before the time the worker's message to deliver now was posted at, which
      # run first, in the order of their times — none from inside a call of the host's into the window, which a step must
      # not nest in.
      def run_due_by(at)
        return if @call_depth.to_i.positive? || @stepping || at >= clock

        run_loop_step((at - clock).floor)
      end

      # (…a step under way, which a host fn a task of it calls must not nest another in: `run_due_by`)
      private def stepping
        was, @stepping = @stepping, true
        yield
      ensure
        @stepping = was
      end

      # The window's virtual clock (ms) as its event loop last told it — as a step moved it, so a worker reads the time a
      # message posted in the middle of a step was sent at, and not the time before it — which a worker's clock follows,
      # read from the worker's own thread (Browser#run_worker).
      def clock = @window_clock.now
      # …and what its `Date` read as its last step left it, before any offset — its own time, which a worker catching up
      # with it takes (`window_clock`'s `catch_up`), on with each move of the clock since: a window's moved on 3 s by a
      # sync XHR's wait read 3 s back — on the agent's `Date` scale, the one every message's time is on (agent_clock.rs
      # `agent_shift_of`).
      def clock_date = @window_clock.date
      attr_reader :window_clock

      # Per-iframe realms (`Isolate#create_context`): a separate V8 context —
      # own global + intrinsics (Function/Error/DOMParser/onerror) — per
      # nested browsing context, so cross-realm tests behave per spec. Keyed
      # by context id; released explicitly by `dispose_frame_realms` on every
      # rebuild — under warm-compile the isolate survives the visit, so
      # nothing else would ever free them.
      def frame_realms = (@frame_realms ||= {})

      # Where nested realm `realm_id` sits in the navigable tree as it was made, the engine's (navigables.rs
      # `realm_tree`): [the realm whose document its container was in — 0 the page's, or none: a window's — its depth,
      # the navigable it was the active document of (0 for none), whether its document was that navigable's first, the
      # number of the top-level traversable whose session history its navigable's entries are in (0 for none), the realm
      # of the top-level document it was made under — a window's `window.open` made in this isolate, or the page's, 0;
      # -1 for a realm the tree does not know: dropped, or never a frame's].
      def frame_realm_tree(realm_id) = realm_direct_call(0, 'realmTree', realm_id.to_i) || [0, 0, 0, false, 0, -1]
      # …the realm that OWNS its container, which a frame's navigation the host makes the document of rebuilds and rebinds
      # it through (Browser#reload_frame_realm_by_id).
      def frame_realm_parent(realm_id)
        return 0 if realm_id.nil? || realm_id.zero?
        frame_realm_tree(realm_id)[0]
      end

      # The realms of the windows `window.open` made in this isolate that the host made (`create_window_realm`) — each
      # one of a window's documents, a navigation's the next — and has not disposed. What is known of each window — its
      # key, its opener, its session history — is the engine's (navigables.rs `window_keys`), and its browsing context
      # group its realms' (realm_location.rs `browsingContextGroup`).
      def window_realms = (@window_realms ||= Set.new)
      # …the key of the window realm `realm`'s document is of (navigables.rs `windowKeyOf`), nil for a realm no window's.
      # (…none asked where no window is: a page that opened none, a runtime disposed)
      def window_key(realm)
        return nil unless window_realms.include?(realm.to_i)

        key = V8Runtime.engine_call(ctx, 'windowKeyOf', realm.to_i).to_i
        key unless key.negative?
      end
      # …and the realm of the document window `key` is at now, nil for one gone: closed by a script or the user, its realm
      # disposed, or discarded with its page's (`dispose_frame_realms`).
      def window_realm(key)
        return nil if key.nil? || window_realms.empty?

        realm = V8Runtime.engine_call(ctx, 'windowRealmOf', key.to_i).to_i
        realm if window_realms.include?(realm)
      end
      # How many times a window `window.open` made in this isolate was made, navigated, closed or let go of — what a
      # driver's handle on one keys its cache on (RealmWindow).
      def window_gen = @window_gen || 0
      def window_realms_changed = (@window_gen = window_gen + 1)

      # (…but those of `kept`: the windows `window.open` made in this isolate and their frames, top-level traversables of
      # their own, which outlive the page that opened them — `window_realm_trees`)
      def dispose_frame_realms(kept: [])
        [@realm_module_tables, @window_realms, @loading_frame_realms].each do |realms|
          realms&.select! {|id, _| kept.include?(id) }
        end
        # Free each frame realm's native arena (an isolate-global Dom entry keyed by its context_id)
        # before disposing the realm — otherwise a page's frame arenas accumulate across visits — and
        # those the engine keeps as discarded (navigables.rs `discardedRealmList`: a frame removed or navigated, its
        # context disposed), whose arenas, and their marks as discarded, lived on until now. Done from the main context
        # (its engine's `dropRealm` frees ANY realm's arena); main (id 0) is untouched.
        going = (@frame_realms&.keys || []) - kept
        # (…where windows are kept, which may hold WindowProxies of the frames going: each proxy of one answering as its
        # browsing context's gone — `closed`, no `parent` — platform-globals.js `realmHooks.evictWindowProxy` — and its window
        # neutered, which a held proxy still reads its document through: discarded, its arena kept while any window is —
        # a script of one may hold a WindowProxy of such a frame and read the document it showed, as Chrome's does
        # (measured: `closed` true, `parent` null, its title and text its document's) — and dropped with the last window
        # kept, whose heap alone knows whether one still does)
        unless kept.empty?
          going.each do |id|
            evict_window_proxies(id)
            (V8Runtime.engine_call(@ctx, 'neuterDetachedWindow', id) if @ctx) rescue nil
            # (…discarded whatever became of that: the mark the page's leave drops it by)
            (V8Runtime.engine_call(@ctx, 'discardRealm', id.to_i) if @ctx) rescue nil
          end
          @realms_discarded = true unless going.empty?
        end
        # (…and the blob URLs each realm going with the page made — a frame's, a same-isolate popup's — revoked as its
        # document goes, as the page's own are: the window's registry, browser.rb `revoke_realm_blobs`)
        going.each {|id| @browser.revoke_realm_blobs(id) rescue nil }
        if @ctx && kept.empty?
          # (…asked of the engine only where a realm was discarded since the last such drop: none, the common visit's)
          discarded = @realms_discarded ? (Array(V8Runtime.engine_call(@ctx, 'discardedRealmList')) rescue []).select {|id| id.positive? && !@frame_realms&.key?(id) } : []
          @realms_discarded = false
          (going | discarded).each do |id|
            V8Runtime.engine_call(@ctx, 'dropRealm', id.to_i)
          rescue StandardError
            nil
          end
        end
        window_realms_changed
        return if @frame_realms.nil?
        going.each {|id| @frame_realms.delete(id).dispose rescue nil }
      end
      # The realms of the windows `window.open` made in this isolate that are open — their documents' and their frames' —
      # which a navigation of the page leaves as they are: each window a top-level traversable of its own, its opener the
      # page's browsing context, whichever document it shows next (HTML).
      def window_realm_trees
        windows = window_realms.select {|id| frame_realms.key?(id) }
        windows.flat_map {|id| [id, *realms_made_under(id)] }
      end
      # …and the page's own document's: its realm and its frames' (`realms_made_under` 0) — what HTML "destroy a
      # document" destroys of a closed window whose isolate hosts the windows it made (Browser#destroy_page).
      def page_realm_tree = [0, *realms_made_under(0)]
      # The realms made in realm `id`'s document's frames, and in theirs, … — each after those made in its own, the order
      # they are disposed in (navigables.rs `realms_made_under`).
      private def realms_made_under(id) = Array(realm_direct_call(0, 'realmsMadeUnder', id.to_i))

      # Frame-scoped navigation: tear down the realm `old_id` and build a fresh
      # one for the same `<iframe>` from the just-fetched document, returning the
      # new realm's context id. A new context (not an in-place document reset) is
      # the right model — it drops the prior frame document's timers / listeners
      # / module state, exactly like the main page's per-visit rebuild. `load` the document's record (`create_frame_realm`):
      # its 'parent' keeps the new realm's `parent`/`top` wired to the owning realm, and what the container gives the
      # document is seeded as on the first build (`frameSeed`: its margins, its origins and sandboxing, and
      # the container itself, whose navigable the new realm is linked to as it is made). The Browser then re-points the
      # iframe element at the new id (`rebindFrameRealm`).
      def reload_frame_realm(old_id, load)
        # A re-navigated document discards its child browsing contexts, so dispose the old realm's
        # DESCENDANT frame realms too — not just old_id. The JS src-reassignment path gets this for
        # free (the old document's iframe elements go away → DOM-unregister disposes their realms);
        # the Ruby reload path (Browser#navigate_realm_self) rebuilds without that DOM teardown, so
        # a descendant frame's realm would otherwise linger and its contentWindow stay live. (The old document the
        # Browser has unloaded already, as a navigation the page made unloads it: Browser#unload_frame_document.) The
        # WindowProxies of the frame kept, over the new document's window next.
        dispose_frame_realm_tree(old_id, keep_proxies: true)
        create_frame_realm(ctx, load)
      end

      # Dispose a frame realm and every descendant frame realm (transitively), deepest first so a
      # parent's child realms (the engine's) are consistent as each level is torn down.
      def dispose_frame_realm_tree(id, keep_proxies: false)
        realms_made_under(id).each {|realm| dispose_frame_realm(realm) }
        dispose_frame_realm(id, keep_proxies: keep_proxies)
      end

      # Navigate a window realm (`win.location = …`): a FRESH realm for the new
      # document, like reload_frame_realm — an in-place `loadDocument` on an
      # already-loaded realm does NOT re-run inline scripts, but a fresh realm does.
      # Returns the new realm's context id; `init` what the document is made of (Browser#document_init), `client_id` the
      # client its navigation reserved, `viewport` the window's.
      def reload_window_realm(old_id, body, init, client_id: nil, viewport: nil)
        # (…the window the one window, its key and its browsing context group the ones its documents had — its opener
        # the engine's, which the window keeps by its key)
        key, group = window_key(old_id), window_group(old_id)
        # Like reload_frame_realm, a re-navigated window discards its child browsing contexts — dispose
        # the descendant frame realms too, not just old_id, so a popup's iframes don't linger.
        dispose_frame_realm_tree(old_id, keep_proxies: true)
        create_window_realm(
          init['url'], body,
          window_key: key, retarget_from: old_id, group: group, init: init, client_id: client_id, viewport: viewport
        )
      end
      # The navigation's reserved client id — the realm ADOPTS it as its service-worker Client identity
      # (`event.resultingClientId` resolves to THIS client after commit). Seeded BEFORE the document loads so the realm's
      # own client reports (sw-client.js clientId()) already carry it; the browser-side alias keeps message routing and
      # record minting coherent (sw_adopt_client_id). A frame's and a window's alike, and the page's (`realm` the main
      # context, `realm_id` 0: `init_page_realm`).
      def adopt_client_id(realm, client_id, realm_id: realm.id)
        return if client_id.to_s.empty?

        V8Runtime.engine_call(realm, 'realmIdentify', 'clientId', client_id.to_s)
        @browser.sw_adopt_client_id(realm_id, client_id.to_s)
      end
      # A navigable gone on from realm `from`'s document to realm `to`'s: the WindowProxy of it every realm holds over the
      # new one's window — one object however its active document changes (HTML) — before the new document's scripts run.
      def retarget_window_proxies(from, to)
        V8Runtime.engine_call(ctx, 'retargetWindowProxies', proxy_holders, from, to)
      rescue StandardError
        nil
      end
      # …and, its window gone, dropped: they would pin the dead global and be handed back stale.
      # (…`successor` where the realm is another document's from now on: the page's, its group left — `rebuild_ctx`)
      def evict_window_proxies(id, successor: false)
        V8Runtime.engine_call(ctx, 'evictWindowProxies', proxy_holders, id, successor)
      rescue StandardError
        nil
      end
      # …and those of the navigables destroyed between two documents, no document after the last one made.
      def evict_lost_window_proxies
        V8Runtime.engine_call(ctx, 'evictLostWindowProxies', proxy_holders)
      rescue StandardError
        nil
      end
      # The realms that may hold a WindowProxy of another's window: every live one.
      def proxy_holders = [0] + frame_realms.keys + loading_frame_realms.keys

      # Tear down a single frame realm (e.g. a descendant frame destroyed when an
      # ancestor frame re-navigates). No-op for nil/0/unknown ids. `keep_proxies`: its navigable goes on to another
      # document, whose window the WindowProxies of it are to be over next (`retarget_window_proxies`).
      def dispose_frame_realm(id, keep_proxies: false)
        return if id.nil? || id.zero?

        evict_window_proxies(id) unless keep_proxies

        loading_frame_realms.delete(id)
        # The frame's browsing context is going away — revoke the blob URLs it
        # created (url-lifetime "Removing an iframe").
        @browser.revoke_realm_blobs(id) rescue nil
        # Drop it from the SW Client registry so matchAll stops returning a dead client.
        @browser.sw_unregister_client(id) rescue nil
        # A dedicated worker is owned by the context that created it — discarding the context
        # terminates it (and unregisters its own client record).
        @browser.terminate_realm_workers(id) rescue nil
        # …and the fetches it made let go of (Browser#frame_realm_disposed).
        @browser.frame_realm_disposed(id)
        @realm_module_tables&.delete(id)
        window_realms_changed if @window_realms&.delete?(id)
        # Evict from the main realm's stepped windows so the event loop stops
        # running a disposed context's tasks. A FRAME realm is also evicted via the DOM
        # unregister path (its iframe element going away), but a WINDOW realm has no
        # element — this is its only eviction, and it covers the reload (dispose +
        # recreate) path too, where the old id would otherwise leak in the set.
        V8Runtime.engine_call(ctx, 'setSteppedWindow', id.to_i, false) rescue nil
        # The custom element reactions the backup element queue owes its elements run first, as its microtask would have
        # before the old document went. Then what nothing can run any more goes, which the engine keeps: its mutation
        # observers (nothing can notify them), its timers, whose handlers held its global, and the reactions still owed
        # (`RealmArena::discard_realm`).
        V8Runtime.engine_call(ctx, 'runBackupReactionsOf', id.to_i) rescue nil
        V8Runtime.engine_call(ctx, 'discardRealm', id.to_i) rescue nil
        # (…its document discarded, the navigables in it between two documents lost with it)
        evict_lost_window_proxies
        fr = frame_realms.delete(id)
        retire_realm(fr) if fr
        # (…its arena the engine keeps as discarded, for the page's leave to drop: `dispose_frame_realms`)
        @realms_discarded = true
        nil
      end

      # One microtask checkpoint — a checkpoint runs the queue until empty, so a
      # single one is all `settle` needs to advance chained `await`/`.then`
      # queues between ticks. The bridge's (`yield`), not rusty's native
      # one: HTML runs steps after the drain (IndexedDB's transaction cleanup),
      # and a delivery loop that calls this between messages makes each message
      # a task of its own.
      def drain_microtasks
        V8Runtime.engine_call(@ctx, 'yield') if @ctx
      end

      # Run pending foreground platform tasks (FinalizationRegistry cleanup callbacks) so the native
      # state of collected CSSOM rules and sheets and TextDecoders is freed. The browser calls this once
      # per settle and once per visit; a no-op when the queue is empty (the common case).
      def pump_message_loop
        @ctx&.pump_message_loop
      end

      # (…of realm `realm`'s document, a window `window.open` made in this isolate: its own, which none of the page's
      # changes)
      def settle_gen(realm = nil)
        (realm ? realm_call(realm, 'settleGenGet') : V8Runtime.engine_call(ctx, 'settleGenGet')).to_i
      end

      def has_ready_timer?
        return false if @ctx.nil?
        !!V8Runtime.engine_call(ctx, 'hasReadyTimer')
      end

      # Delay (ms) until the nearest scheduled timer relative to the virtual
      # clock, or -1 if none. Drives the horizon-gated fast-forward in
      # `Browser#tick_real_time`.
      def next_timer_delay_ms
        return -1 if @ctx.nil?
        V8Runtime.engine_call(ctx, 'nextTimerDelay').to_i
      end

      # Brings up a snapshot-fresh realm for the next page via the warm path:
      # `Context#reset` swaps in a brand-new global on the long-lived isolate —
      # a FULL fresh realm, not a partial in-context reset (those are unsafe per
      # feedback_visit_always_rebuilds: library init guards stick, delegates
      # leak) — keeping the isolate's in-memory compilation cache + tiered-up
      # code warm across visits (measured −4.5..19% suite wall). Only a refused
      # reset falls back to the cold route: dispose the isolate and build a
      # fresh one (synchronously, on this thread). And a realm nothing has touched
      # since it was made is as fresh: kept (`reuse_untouched_realm`).
      # (…`keep_windows`: a navigation of the page, which the windows it opened outlive — not the session's reset;
      # `client_id` the reserved client id of the navigation whose document the realm is for: `init_page_realm`)
      def rebuild_ctx(keep_windows: true, client_id: nil, document: true)
        @page_client_id = client_id
        @page_document  = document
        # (…a new page's `Date` and hold not where the last page's left them — the next document's from its first step, as its
        # time origin is its own; the event loop's virtual clock runs on under it, which the windows it opened and the
        # workers following it outlive it on: the engine's, told as the realm is made — a worker's clock, which followed a
        # clock read as 0 until then, went back with it and jumped on by the whole session's time — its `Date` none from here,
        # before the realm is: a worker's thread reads it meanwhile, the old page's no longer its window's)
        @window_clock.document_begins
        # Produce any queued bytecode-cache blobs while every queued target
        # (frame realms included) is still alive — a job queued by the last
        # activity of a test (e.g. a timer-fired dynamic import in a lazy
        # frame) would otherwise compile against a disposed context and be
        # dropped, leaving the disk cache permanently cold for that body.
        ScriptCache.warm_pending!
        # …and a frame's or a window's realm still to be disposed (`retire_realm`): its last promise jobs are of the page
        # that goes, not run in the next one's, which they would touch.
        dispose_retired_realms(drain: true) if @retired_realms && @call_depth.to_i.zero?
        return @ctx if @ctx&.untouched? && reuse_untouched_realm
        # Drop the previous page's iframe realms (a new visit = new nested
        # browsing contexts). Explicit — under warm-compile the isolate
        # survives, so nothing else would ever release them.
        kept = keep_windows && @ctx ? window_realm_trees : []
        # (…the page's browsing context group left for another by the navigation whose document this makes, the windows
        # kept of the old one's: Browser#leave_browsing_context_group)
        left = @browser.browsing_context_group.take_left
        dispose_frame_realms(kept: kept)
        # …and the blob URLs the last page made revoked in the host registry too, as the engine's store forgets them as the
        # realm begins anew (File API's unloading document cleanup steps).
        @browser.revoke_realm_blobs(0) rescue nil
        @browser.forget_blob_copies rescue nil
        # …and the main realm's ports and channels let go of in the isolate's registries, which outlive the context: the
        # next page reuses realm 0 (a channel of this page would otherwise hear its posts).
        (V8Runtime.engine_call(@ctx, 'forgetRealmObjects', 0) rescue nil) if @ctx
        # Warm path: per rusty's reset contract the snapshot is REPLAYED —
        # including its precompiled code cache — so re-visited app modules
        # compile at in-memory-hit cost (~3.3× cheaper than a cold
        # `cached_data` deserialize; see `@compiled_module_urls`). Host fns,
        # module handles (invalidated via `Ctx#generation`), and every
        # post-snapshot `c.eval` died with the old realm — re-seed exactly
        # as `build_ctx` does after `Ctx.new`. A refused reset (mid-drain /
        # suspended request — can't happen from these top-level call sites,
        # but the contract reserves it, e.g. after a watchdog terminate
        # wedges a nested rendezvous) falls back to the cold rebuild below —
        # loudly, because a persistent fallback is an invisible perf cliff
        # (and log_console is trace-gated, nil during reset!).
        if @ctx
          begin
            @ctx.reset
            attach_host_fns(@ctx)
            init_page_realm(@ctx)
            # `@ctx.reset` swapped in a snapshot-fresh realm and `dispose_frame_realms`
            # above tore down the visit's iframe realms — but V8 keeps those dead
            # contexts as RECLAIMABLE GARBAGE until its next full GC, which its
            # allocation limit starts only once the heap is a few times its live
            # size. See `relieve_heap_pressure`.
            relieve_heap_pressure(session_reset: !keep_windows)
            # (…the WindowProxies of the page's navigable the windows it kept hold — their `opener` — over its new
            # document's window, as a navigable's are over each document it goes on to; none where the page left their
            # browsing context group for another, its new document a new browsing context's, whose WindowProxy no window
            # of theirs holds: theirs of the one discarded — `closed`, no `parent`, `top` nor `opener` — HTML "obtain a
            # browsing context to use for a navigation response", Browser#leave_browsing_context_group)
            unless kept.empty?
              left ? evict_window_proxies(0, successor: true) : retarget_window_proxies(0, 0)
            end
            return @ctx
          rescue StandardError => e
            warn "[capybara-simulated] warm context reset failed, falling back to cold rebuild: #{e.class}: #{e.message}"
            @browser.log_console('warn', "warm context reset failed, falling back to full rebuild: #{e.message}")
          end
        end
        # (…none of whose realms a new isolate has: the windows kept go with the old one, their workers and clients too)
        kept.each {|id| dispose_frame_realm(id) }
        dispose_frame_realms
        old = @ctx
        @ctx = nil
        # The cold rebuild brings up a *different* isolate, whose in-memory
        # compilation cache is cold — drop the no-cd tracking so the next
        # visit goes back through the on-disk bytecode-cache path.
        @compiled_module_urls.clear
        # (…and its heap one `relieve_heap_pressure` has collected nothing of yet)
        @heap_after_gc = 0
        # Tear the old isolate down synchronously, on this (the only) thread
        # that ever drove it. Each isolate is created, used, and disposed on
        # the main thread — never dispatched to from a second thread (see
        # `ctx`), which rusty_racer's thread-confined isolates require. This
        # cold path is only the rare reset-failure fallback, so the inline
        # teardown isn't on the steady-state path.
        dispose_ctx(old) if old
        # (…a new isolate's clock, its event loop's, starting at 0: the one way the window's clock goes back, which its
        # workers follow it back on — Browser#run_worker's `worker_clock_step`)
        @ctx = build_and_track_ctx
      end

      # The realm of the session's last reset, or of its start, made the next document's where nothing has touched it
      # since (`Ctx#untouched?`): a visit is mostly a test's first act, and the realm it would make — some 4 ms of
      # deserialized snapshot and host functions — the very one it would throw away. What a realm is told of its document
      # as it is made is told again — its clock, its group and its client — and what it is told of the session (its user
      # agent, its network) reaches it as it changes, which touches it. No frame, window, blob URL or port is of a realm no
      # script ran in, and a navigation that leaves its browsing context group — for a cross-origin isolated one, which a
      # Window is made for — has touched it (Browser#leave_browsing_context_group). Whether it was: false where a step
      # failed, its realm to be made again.
      private def reuse_untouched_realm
        V8Runtime.engine_call(@ctx, 'clockTell', @window_clock.id)
        tell_group(@ctx, page_group.first)
        relieve_heap_pressure(session_reset: false)
        begin_about_blank_time(@ctx) unless @page_document
        adopt_page_client(@ctx)
        true
      rescue StandardError => e
        # (…loudly, as a refused reset is: `rebuild_ctx`)
        warn "[capybara-simulated] the reset's realm could not be reused, making another: #{e.class}: #{e.message}"
        false
      end
      # Whether the session's page is an initial about:blank nothing has touched — or not made yet, as nothing has asked.
      def page_untouched? = @ctx.nil? || @ctx.untouched?

      # Capybara calls `Driver#reset!` between tests; Browser delegates
      # here. With per-visit rebuild already running, the inter-test
      # path is the same operation.
      # (…the session's next page in a realm no document has made cross-origin isolated)
      def reset_page
        rebuild_ctx(keep_windows: false, document: false)
      end

      # Memory-pressure threshold (MB) above which any rebuild makes the collection
      # `relieve_heap_pressure` makes. Measured against used heap **+ external**
      # (ArrayBuffer backing stores, image pixel buffers) — `used_heap_size` alone
      # misses the external component, which on image-heavy specs is the bulk of
      # the footprint. Default 1 GB: far above a normal single visit (~200-500 MB)
      # so ordinary specs never reach it, far below the 4 GB old-space cap so a
      # multi-visit spec reclaims long before the near-heap-limit GC would thrash.
      # `0` disables.
      GC_PRESSURE_MB = (ENV['CSIM_V8_GC_PRESSURE_MB'] || '1024').to_i

      # How far (MB) the used heap may have grown, since the last collection
      # `relieve_heap_pressure` made, before a session's reset makes one. `0`
      # disables.
      RESET_GC_MB = (ENV['CSIM_V8_RESET_GC_MB'] || '64').to_i

      # Opt-in heap accounting on every rebuild (CSIM_HEAP_DIAG). Resolved once
      # at load (rule 3: don't re-read env per call); zero cost when off.
      HEAP_DIAG = Simulated.env_flag?('CSIM_HEAP_DIAG')

      # A full GC where the host knows the heap holds garbage V8 has not looked
      # for. The stat read is cheap (a counter snapshot every visit).
      #
      # At a session's reset (`session_reset`) every document of the isolate has
      # just been discarded — each page's realm a context of several megabytes,
      # which V8 alone leaves until the heap is a few times its live size, and
      # then keeps the pages it freed for the next round: the resident heap is
      # the peak before a GC, not what is live (measured 2026-12-18 on Avo: 60-75
      # MB live, 230-330 MB before each of V8's own). So once the used heap has
      # grown RESET_GC_MB past what the last collection here left, the reset makes
      # one of its own. No realm of the session's is left to see what it frees:
      # its WeakRefs and FinalizationRegistries went with their documents. (The
      # used heap alone: external memory has a limit of its own in V8, which
      # collects by it, and a collection may free backing stores after it returns
      # — a figure read here still counts the dead ones.)
      #
      # Past GC_PRESSURE_MB (used heap + external), at any rebuild — a navigation's
      # too, between tasks, where V8 may collect at any allocation — the same
      # collection, as the last resort: a multi-visit spec that piled up dead
      # per-frame realms, measured at ~once per 25-50 iframe-heavy visits.
      #
      # Either way the collection is node_handle.rs `collectDiscarded`, which keeps
      # the isolate's compilation cache, the next page's scripts and modules
      # compiled against it (as long as V8 has not flushed their bytecode). V8's
      # public collections clear it, and the records of what this isolate compiled
      # (script.rs `scriptCompiledBefore`, `@compiled_module_urls`) with it
      # (script.rs `compilation_cache_clears`): the next page's every script would
      # be compiled anew, from source or the bytecode cache.
      def relieve_heap_pressure(session_reset:)
        s    = @ctx.heap_statistics
        used = s[:used_heap_size].to_i
        over = GC_PRESSURE_MB.positive? && used + s[:external_memory].to_i > GC_PRESSURE_MB * 1_048_576
        grew = session_reset && RESET_GC_MB.positive? && used - @heap_after_gc >= RESET_GC_MB * 1_048_576
        if HEAP_DIAG
          warn(format('[csim heap] used=%dMB ext=%dMB native_ctx=%d over=%s grew=%s',
                      used >> 20, s[:external_memory].to_i >> 20,
                      s[:number_of_native_contexts].to_i, over, grew))
        end
        return unless over || grew

        V8Runtime.engine_call(@ctx, 'collectDiscarded')
        a              = @ctx.heap_statistics
        @heap_after_gc = a[:used_heap_size].to_i
        if HEAP_DIAG
          warn(format('[csim heap]   -> after GC used=%dMB native_ctx=%d',
                      @heap_after_gc >> 20, a[:number_of_native_contexts].to_i))
        end
      end

      # Built lazily on first use, on the calling (main) thread. There is no
      # pool / background pre-warm: under warm-compile the steady-state visit
      # reuses this one isolate via `Context#reset` (rebuild_ctx) and never
      # builds another, so a pool's async pre-warm bought nothing — and a pool
      # dispatched to its entries from a refill thread before the main thread
      # used them, migrating an isolate's caller thread. Building here keeps
      # every isolate confined to one thread for its whole life. The one-time
      # synchronous build is ~3 ms.
      def ctx
        return @ctx if @disposed   # don't resurrect a disposed runtime (closed window)
        @ctx ||= build_and_track_ctx
      end

      # build_ctx + register for at_exit cleanup. Registering prunes the entries
      # already collected, so the array tracks the LIVE isolates rather than
      # growing once per session for the life of the process.
      def build_and_track_ctx
        c = build_ctx
        @@live_lock.synchronize {
          @@live.select!(&:weakref_alive?)
          @@live << WeakRef.new(c)
        }
        c
      end

      # Terminate + dispose a tracked isolate and drop it from the at-exit
      # `@@live` registry. Dispose FIRST and de-register only on success: if
      # `dispose` raises (rescued), the isolate stays registered so the at_exit
      # sweep retries it — as far as it can, the entry being weak: a caller that
      # then drops the runtime leaves the sweep a dead ref, and the retry falls to
      # the wrapper's own free. Shared by the cold-rebuild fallback
      # (`rebuild_ctx`) and `#dispose`.
      def dispose_ctx(c)
        return unless c
        c.terminate rescue nil
        c.dispose
        @@live_lock.synchronize {
          @@live.select!(&:weakref_alive?)
          @@live.reject! {|ref| (ref.__getobj__ rescue nil).equal?(c) }
        }
      rescue StandardError
      end

      # Tear this runtime's isolate down for good. Each auxiliary window
      # (`window.open` / a switched-into `target=_blank`) is its own Browser +
      # V8Runtime + isolate; without this, closing the window reaped its
      # background threads (Browser#dispose) but left the isolate ALIVE — and no
      # GC reclaims it, the attached host fns being GC roots (see `@@live`). Over
      # a long suite those isolates (and their RSS) accumulated (measured: V8
      # isolate count 2 → 10, RSS ~2.7 → 6.6 GB across the Discourse suite).
      # Idempotent; only ever called on teardown
      # (Browser#dispose) — never on the per-test `reset_page` path, which
      # reuses the isolate via `Context#reset`. The `ctx` getter stops rebuilding
      # once `@disposed`, so a stray post-close call can't resurrect the isolate.
      def dispose
        return if @disposed
        @disposed = true
        dispose_frame_realms rescue nil
        c, @ctx = @ctx, nil
        dispose_ctx(c)
      end

      # Per-call wall-clock cap (ms). Off by default. Opt in via
      # `CSIM_V8_CALL_TIMEOUT_MS=30000` for long-running suites where an
      # occasional JS-side infinite loop would otherwise stall the whole
      # run; the timeout converts the hang into a
      # `RustyRacer::ScriptTerminatedError` on that one example — whose
      # `#message` / `#js_backtrace` name the looping JS
      # frame (function + source position), so an in-V8 hang is diagnosable
      # from the failure alone, no live debugger attach needed. The
      # terminate escalates through any nested frames (it is
      # isolate-global by design), and the isolate itself stays healthy
      # for subsequent calls — csim treats a terminated call as fatal to
      # that call only. The clean slate comes from the next rebuild: a
      # warm `Context#reset` normally, or — if the terminate wedged a
      # suspended request and reset is refused — the loud cold-rebuild
      # fallback in `rebuild_ctx`.
      CALL_TIMEOUT_MS = (ENV['CSIM_V8_CALL_TIMEOUT_MS'] || '0').to_i

      # V8's bytecode-cache version tag. Keys every ScriptCache entry so a
      # V8 upgrade invalidates stale bytecode. Fixed per process → memoized.
      def self.cached_data_version_tag
        return @cached_data_version_tag if defined?(@cached_data_version_tag)
        @cached_data_version_tag = RustyRacer.cached_data_version_tag
      end

      def build_ctx
        c = Ctx.new(snapshot: @snapshot || self.class.snapshot, timeout: CALL_TIMEOUT_MS)
        attach_host_fns(c)
        init_page_realm(c)
        c
      end
      # …the page's: a new environment, as each document is though its realm is the last one's — its service-worker
      # client the one its navigation reserved (`rebuild_ctx`'s `client_id`), else one of its own (the session's first
      # document, a reset's, an about:blank, blob: or error document), adopted before its scripts run; the last one's let
      # go of as it unloaded (Browser#sw_unload_document_clients).
      # (…and, where no document of the host's loads into it — the session's page before any visit, a reset's, `document`
      # false — the initial about:blank a browsing context is made with: HTML "create a new browsing context and
      # document", URL about:blank, mode "quirks", as its response is `ABOUT_BLANK_RESPONSE`)
      def init_page_realm(c)
        V8Runtime.engine_call(c, 'clockTell', @window_clock.id)
        # (…the window's blob URL registry, which its realms' and its workers' URLs go in: Browser#blob_window)
        V8Runtime.engine_call(c, 'setBlobWindow', @browser.blob_window)
        init_realm(c)
        # (…the keyboard's held modifiers and keys down forgotten with the page they were pressed on — a session's input
        # state begins anew with each top-level document, as `reset!` begins one: keys.rs `RELEASE`)
        V8Runtime.engine_call(c, 'keyRelease')
        unless @page_document
          V8Runtime.engine_call(c, 'makeInitialAboutBlank')
          begin_about_blank_time(c)
        end
        adopt_page_client(c)
        c.untouched! unless @page_document
        @page_document = false
      end
      # The time origin of the session's initial about:blank, now — as the host takes one of a document it loads
      # (Browser#boot_response_into_ctx): none until something read its clock, `document.timeline` told the time
      # of the whole session.
      private def begin_about_blank_time(c)
        V8Runtime.engine_call(c, 'setClockEpoch', Process.clock_gettime(Process::CLOCK_REALTIME, :float_millisecond))
      end
      private def adopt_page_client(c)
        adopt_client_id(c, @page_client_id || @browser.mint_resulting_client_id, realm_id: 0)
        @page_client_id = nil
      end

      # A window realm's own state (`initRealm()`: its document skeleton, its Window's members, what of its interfaces it
      # makes as a page first reaches them — bridge.entry.js `hostSteps.initRealm`) and the user agent a test
      # set, which its navigator answers — the top-level window's and every frame's and pop-up's alike.
      # …and whether it is cross-origin isolated: its top-level document's, which a frame's shares (its browsing context
      # group's, the browser's to leave for another as a document commits: Browser#leave_browsing_context_group).
      # (…and in its window's browsing context group — realm_location.rs `agent_cluster_key` — and of its session history,
      # which `history.length` reads: session_history.rs `HISTORIES` — and its session's service worker registry, which its
      # Service Worker objects read: sw_objects.rs)
      # (…`group` the browsing context group and its cross-origin isolation of a window `window.open` made in this isolate
      # and of its frames — the one it was opened in, which its host's page may have left since: `window_group` — else
      # the page's)
      def init_realm(c, group = nil)
        name, isolated = group || page_group
        tell_group(c, name)
        V8Runtime.engine_call(c, 'setSessionHistory', @browser.session_history_id)
        V8Runtime.engine_call(c, 'setServiceWorkerRegistry', @browser.sw_partition)
        V8Runtime.engine_call(c, 'initRealm', isolated == true)
        V8Runtime.engine_call(c, 'setUserAgent', @browser.default_user_agent) if @browser.default_user_agent
        V8Runtime.network_conditions(c, @browser)
      end

      private def tell_group(c, name) = V8Runtime.engine_call(c, 'setBrowsingContextGroup', name, "w#{@browser.object_id}")

      # The network the browser emulates (Browser#online=, #slow_uploads=), told a realm as it is made — no event for it.
      def self.network_conditions(c, browser)
        V8Runtime.engine_call(c, 'setOnline', false, false) unless browser.online?
        V8Runtime.engine_call(c, 'slowUploads', true) if browser.uploads_held?
      end

      # …and as it changes, to each live realm.
      def network_changed(online, held)
        [@ctx, *frame_realms.values].compact.each do |realm|
          V8Runtime.engine_call(realm, 'setOnline', online)
          V8Runtime.engine_call(realm, 'slowUploads', held)
        end
      end

      # …and a user agent set once the realms are made: each live one's navigator answers it from then on.
      def user_agent_changed(ua)
        [@ctx, *frame_realms.values].compact.each do |realm|
          V8Runtime.engine_call(realm, 'setUserAgent', ua)
        end
      end


      def attach_host_fns(c)
        self.class.attach_host_fns(c, @browser)
        attach_run_script_with_cache(c)
        attach_module_steps(c)
        attach_dynamic_imports(c)
        attach_frame_realm_loader(c)
        seed_layout(c)
      end

      # The style engine and the layout, in the main realm and in every frame realm alike: a frame's document is a page
      # like any other.
      def seed_layout(c)
        # The style engine (stylo): it styles the page, answers every style read and runs the CSS animations, and the
        # Rust walk lays the page out from it.
        V8Runtime.engine_call(c, 'enableStylo')
        # …and the check on the Rust walk's subtree reuse: every pass walked again without it, and any difference thrown.
        V8Runtime.engine_call(c, 'verifyLayoutReuse') if Simulated.env_flag?('CSIM_NL_REUSE_VERIFY')
        # …and the check on the arena: the whole JS tree held against it at every layout and cascade entry, what it finds
        # kept here — a page navigated away or a frame removed takes no record with it — for the harness to take.
        if Simulated.env_flag?('CSIM_ARENA_VERIFY')
          V8Runtime.engine_call(c, 'verifyArena')
          c.attach('@arenaVerifyFailed', ->(message) { (@arena_verify_failures ||= []) << message.to_s; nil })
        end
      end

      # The differences CSIM_ARENA_VERIFY=1 found since the last call, in every realm this runtime ran.
      def take_arena_verify_failures
        failures = @arena_verify_failures || []
        @arena_verify_failures = []
        failures
      end

      # The bridge calls `createFrameRealm(frame)` (from `iframe.contentWindow`'s getter) to spin up a real per-iframe
      # realm whose `parent`/`top` point at the realm the frame's container is in. This runs re-entrantly inside the main
      # ctx's eval — rusty services nested requests while a host callback is in flight. Returns the realm's context id,
      # or nil on failure: the frame then has no window, as one past the nesting limit has none (navigables.rs
      # `MAX_FRAME_DEPTH`). The bridge maps `iframe.contentWindow` to `RustyRacer.contextGlobal(id)`. `frame` is the
      # document the frame loads, as the bridge has it (bridge.entry.js `realmHooks.frameWindow`): its record (`create_frame_realm`).
      def attach_frame_realm_loader(c)
        c.attach('@createFrameRealm', ->(frame) {
          RuntimeShared.safe_call { create_frame_realm(c, frame) }
        })
        # …and a frame's initial about:blank navigated to a document of its origin: loaded into the same realm, its Window
        # kept (`reuse_frame_realm`).
        c.attach('@reuseFrameRealm', ->(id, frame) {
          RuntimeShared.safe_call { reuse_frame_realm(id.to_i, frame) }
        })
        # Re-navigating an iframe (src/srcdoc reassigned) builds a fresh realm;
        # the bridge calls this to tear down the superseded one so it doesn't
        # linger in @frame_realms and get re-drained on every poll tick.
        # Disposing a non-executing child realm mid-callback is safe.
        # (…its WindowProxies kept where its navigable goes on to another document: `retarget_window_proxies`)
        c.attach('@disposeFrameRealm', ->(id, kept) {
          dispose_frame_realm(id, keep_proxies: kept == true)   # also revokes the realm's blob URLs
          nil
        })
        # …and a navigable given up on between two documents: the WindowProxies of it, over its last one's window, dropped
        # — or, those of every navigable destroyed so (navigables.rs `lost`).
        c.attach('@windowProxiesGone', ->(id) {
          evict_window_proxies(id.to_i)
          nil
        })
        c.attach('@lostWindowProxies', -> {
          evict_lost_window_proxies
          nil
        })
      end

      # Build the iframe's realm: a snapshot-built isolate replays the whole
      # bridge into every new context automatically, so the realm already has
      # `document` / `DOMParser` / the event loop; re-seed the post-snapshot JS
      # state, point it at its own URL with the top frame as parent/top, then
      # load its document (running its scripts in the realm). Tracked for
      # event-loop draining + teardown.
      # Whether frame realm `realm_id`'s document is the first its navigable had (`frame_realm_tree`).
      def first_frame_realm?(realm_id) = frame_realm_tree(realm_id)[3]
      # …and the navigable its document is the active document of, 0 for none.
      def frame_realm_navigable(realm_id) = frame_realm_tree(realm_id)[2]
      # What a service worker's navigation of the client at realm `realm_id` to `url` comes to (navigables.rs
      # `client_navigation`).
      def client_navigation(realm_id, url) = realm_direct_call(0, 'clientNavigation', realm_id.to_i, url.to_s)
      # …and the realms whose documents navigable `nav` had.
      def navigable_realms(nav) = realm_direct_call(0, 'navigableRealms', nav.to_i) || []
      # The frame realms being made, until they are registered as alive: a frame's document still parsing, whose own
      # inline scripts run first — and the URL one has (its location's), which a descendant's cookies ask after (nil
      # for no such realm).
      def loading_frame_realms = (@loading_frame_realms ||= {})
      def loading_frame_realm_url(realm_id)
        realm = loading_frame_realms[realm_id] or return nil
        V8Runtime.engine_call(realm, 'locationPart', 0).to_s
      rescue StandardError
        nil
      end
      # The URL of realm `realm_id`'s document (0 the page's), as its engine has it — its location's href (url_ops.rs
      # `parts`' first), read with none of its Location's security check, which is a script's.
      def realm_url(realm_id) = realm_call(realm_id, 'locationPart', 0).to_s
      # …and step `step` of realm `realm_id` (0 the page's), loading or loaded, made on its context directly — from
      # inside a V8 callback (the module resolver), where `call`'s script-cache warm must not run — nil where the realm is
      # gone.
      def realm_direct_call(realm_id, step, *args)
        realm = realm_id.to_i.zero? ? ctx : frame_realm(realm_id) or return nil
        V8Runtime.engine_call(realm, step, *args)
      rescue StandardError
        nil
      end


      # Bring a freshly-created realm context — made from the snapshot, its bindings in it already — up to a runnable
      # bridge, shared by the frame and window realm constructors. The
      # replayed script / module steps close over the MAIN ctx they were first
      # attached to, so a realm's javascript: URL or `type=module` script would
      # run against the main document, and its bytecode cache's produce compile
      # in it — rebind realm-executing variants on top, then reseed per-realm JS.
      def seed_realm_bridge(realm, group = nil)
        attach_run_script_with_cache(realm)
        attach_module_steps(realm, realm)
        reseed_realm_js(realm, group)
        # (…its console's lines wanted as its page's are: Browser#console_wanted?)
        V8Runtime.engine_call(realm, 'setTraceActive', true) if @browser.console_wanted?
        realm
      end
      # The page's browsing context group and whether it is cross-origin isolated: what a window `window.open` made in
      # this isolate is opened in (`window_group`), its page's group left by a navigation since (navigation_fetch.rs
      # `CoopEnforcement`) keeping it.
      def page_group = [@browser.browsing_context_group.name, @browser.browsing_context_group.isolated?]
      # …and that of the top-level document realm `realm`'s is in: a window's its own, the page's otherwise — that of a
      # realm the tree does not know among them, which no window's group is kept for.
      def window_group(realm)
        return page_group if window_realms.empty?

        top = top_level_realm(realm)
        (realm_direct_call(top, 'browsingContextGroup') if top&.positive? && window_realms.include?(top)) || page_group
      end
      # The realm of the top-level document realm `realm`'s is in: a window's `window.open` made in this isolate, or the
      # page's, 0 — nil for a realm the tree does not know (`frame_realm_tree`): one dropped, whose document has no
      # top-level one any more.
      def top_level_realm(realm)
        return 0 if realm.to_i.zero?

        top = frame_realm_tree(realm)[5]
        top unless top.negative?
      end

      # A new realm for a frame's document — `load` its record, what it is made of: the bridge's (bridge.entry.js
      # `realmHooks.frameWindow`: the engine's `frameResponse`, with what the container gives it) or the host's, for a
      # document it made of its own fetch (`reload_frame_realm`) — its id returned, nil where it failed to load. The
      # record's members: 'url', 'body'; 'parent' the realm of its container's document, 'container' that container (its
      # nid: a new realm's, linked to its navigable), 'margins' what it gives its body; 'init' what the engine makes its
      # document of (document_init.rs: its type, its origins, its base URL, its sandboxing, its referrer, the fields of its
      # response, its initiator's policy container, whether it is a PDF's viewer), 'status' and 'headers' a host fetch's; 'clientId' the
      # client its navigation reserved; 'jsUrlSource' a `javascript:` URL's script, 'historyState' a traversal's `[state]`
      # and 'formState' what its controls were left as.
      def create_frame_realm(parent_ctx, load)
        parent_id, link = load['parent'].to_i, load['container']
        realm = parent_ctx.create_context
        # (…its depth and its parent the engine's once its container's navigable is given it, before its document loads:
        # the frame's own scripts run during loadDocument below and may synchronously build NESTED frames, whose
        # depth is one more than this one's)
        loading_frame_realms[realm.id] = realm           # (…its URL asked for while it loads: loading_frame_realm_url)
        seed_realm_bridge(realm, window_group(parent_id))
        # (…the host's clock's offset its parent's time origin holds: agent_clock.rs `TimeOrigin`)
        V8Runtime.engine_call(realm, 'timeTravelFrom', parent_id.to_i)
        # Wire `parent` / `top` to the realm that owns this iframe (its context
        # id passed from `realmHooks.frameWindow`), BEFORE the frame's scripts run —
        # `top` propagates up the chain (the main realm's `top` is itself). A
        # nested frame thus reaches its TRUE parent, not unconditionally the
        # main frame — platform-globals.js `setParentRealm`, which answers nothing (a WindowProxy marshalled back would run
        # its traps, a cross-origin parent's `ownKeys` a SecurityError).
        V8Runtime.engine_call(realm, 'setParentRealm', parent_id.to_i)
        load_frame_document(realm, load)
        realm.id
      rescue StandardError => e
        @browser.log_console('warn', "frame realm load failed: #{e.message}")
        # A realm created before the failure (load threw) is untracked — not in
        # frame_realms — so nothing would ever drain or dispose it. Tear it down here
        # (safe: it's non-executing in the rescue), taken off its container's navigable,
        # which was linked to it before the load (none of its parent's child realms):
        # dispose_frame_realm unwinds what it registered — the module handles its scripts
        # compiled before the throw among them — and marks it discarded, the WindowProxies
        # retargeted over it kept for the navigable's next document or its destruction to
        # retarget or drop; the explicit dispose is the backstop, as it is untracked.
        if realm
          realm_call(parent_id.to_i, 'linkFrameRealm', link, -1) rescue nil if link
          dispose_frame_realm(realm.id, keep_proxies: true)
          realm.dispose rescue nil
        end
        nil
      end

      # Navigate frame realm `id` from its initial about:blank to a document of that one's origin: loaded into the same
      # realm, its Window kept — HTML "create and initialize a Document object" reuses the initial about:blank's Window
      # for a document of its origin, so what the parent did to the window before the navigation's response was in (its
      # properties, its listeners: `frame.contentWindow.onload = …`) the new document's Window has (Chrome 156 and
      # Firefox 159 measured: an expando and a load listener set as the parent parsed). Its Document object is the one
      # its realm has, renewed (dom-nodes.js `renewDocument`) and parsed again — the gap CLAUDE.md lists for a
      # window's. Its id, or nil where the realm is gone.
      def reuse_frame_realm(id, load)
        realm = frame_realms[id] or return nil
        # (…the initial about:blank a service-worker client no more, as a window's: `reuse_window_realm` — while the realm
        # is still among the frame realms, which a state the unregister's Try Activate tells reaches)
        V8Runtime.engine_call(realm, 'swClientDiscarded')
        @browser.sw_unregister_client(id)
        frame_realms.delete(id)
        loading_frame_realms[id] = realm
        V8Runtime.engine_call(realm, 'renewDocument')
        load_frame_document(realm, load)
        id
      rescue StandardError => e
        @browser.log_console('warn', "frame realm load failed: #{e.message}")
        loading_frame_realms.delete(id)
        frame_realms[id] = realm if realm
        id
      end

      # …and the document it is made for, loaded into frame realm `realm` — a new one's, its record's 'container' the one
      # whose navigable it is the active document of from now on, or its initial about:blank's, whose Window the document
      # keeps (none: `reuse_frame_realm`): what its response and its container give it seeded first — every part of it, a
      # kept realm's reseeded whatever it had (document_init.rs `documentCreate`) — then parsed, its load fired; the realm
      # registered as alive.
      def load_frame_document(realm, load)
        url, parent_id = load['url'].to_s, load['parent'].to_i
        # Pass the URL + document body as call ARGUMENTS, not interpolated into
        # an eval string: the marshaller carries them losslessly, so arbitrary
        # HTML / control bytes survive (Ruby's String#inspect is NOT a faithful
        # JS string escaper — it mangles \a, \e, and binary bytes).
        V8Runtime.engine_call(realm, 'updateLocation', url) unless url.empty?
        adopt_client_id(realm, load['clientId'])
        # The realm's document is the active document of the container's navigable (its nid, in the parent realm) —
        # BEFORE the document loads, so a frame whose load handler reads window.name (its navigable's target name, made
        # from the container's `name` and kept across its navigations) to identify itself sees it
        # (declarative-shadow declarative-child-frame).
        # …the realm of the document it had before, if any, what the WindowProxies of it are over until it loads. (…and
        # the engine's from then on: which navigable that is, and whether its document is the first that navigable has —
        # its initial about:blank where it is about:blank: `first_frame_realm?`; a container inserted again a new
        # navigable's)
        link = load['container']
        retarget_from = link ? realm_call(parent_id, 'linkFrameRealm', link, realm.id).to_i : -1
        # What it is made of — its policy container (its entry's, where that kept one), its referrer, its Refresh, its
        # controller: Browser#frame_document_init (document_init.rs) — and its classic history API state, a traversal's to
        # its entry (`reload_frame_realm`). (…asked as its navigable is linked: its entry the navigable's)
        init = @browser.frame_document_init(url, parent_id, realm.id, status: load['status'], headers: load['headers'], **load['init'])
        init['historyState'] = load['historyState'][0] if load['historyState']
        load_document(realm, load['body'], init) do
          # The frame's viewport is its container's content box, which it takes itself (layout.js
          # `takeFrameViewport`) — here first, BEFORE the document loads, at the size that is no resize.
          V8Runtime.engine_call(realm, 'takeFrameViewport')
          # …and the container's `marginwidth` / `marginheight`, which the framed body's first style already reads.
          V8Runtime.engine_call(realm, 'frameMarginsChanged', *load['margins']) if load['margins']
          # The navigable's WindowProxy, held in any realm, its new document's window's from its first script on — as a
          # window's (`create_window_realm`).
          retarget_window_proxies(retarget_from, realm.id) if retarget_from >= 0
        end
        V8Runtime.engine_call(realm, 'restoreFormState', load['formState']) if load['formState']
        # (…its service-worker client record made as it was created — bridge.entry.js `initializeDocument` — a navigation's
        # reserved one let go of where it made none)
        @browser.sw_document_loaded(realm.id)
        # A `javascript:` URL frame: the initial empty document is now loaded and
        # parent/top are wired, so evaluate the URL's script in the realm (global
        # scope). Per HTML, only a STRING result navigates the frame to a new
        # document built from it; any other result (incl. the common undefined)
        # leaves the about:blank document, so only its side effects (e.g.
        # `parent.foo()`) take effect — run as every javascript: URL is (url-parse.js `evaluateJavascriptSource`:
        # a top-level Script, an object result never walked, a throw reported at the frame's `onerror`) — and
        # evaluated as nothing in a frame sandboxed against scripts, where scripting is disabled.
        if (js_url_source = load['jsUrlSource'])
          begin
            result = V8Runtime.engine_call(realm, 'evaluateJavascriptSource', js_url_source.to_s)
            walks_guarded { V8Runtime.engine_call(realm, 'loadDocument', result, 'text/html') } if result.is_a?(String)
          rescue StandardError => e
            @browser.log_console('warn', "javascript: URL frame threw: #{e.message}")
          end
        end
        frame_realms[realm.id] = realm
        loading_frame_realms.delete(realm.id)
        # (…its referrer kept with its session history entry: Browser#frame_document_made)
        begin
          @browser.frame_document_made(realm.id, load['referrer'])
        rescue StandardError => e
          @browser.log_console('warn', "frame history entry referrer: #{e.message}")
        end
        # Fire the nested document's window `load`. The frame's inline scripts ran
        # during loadDocument and registered their `window.onload` (the usual
        # `window.onload = () => parent.postMessage(...)` a frame reports back
        # through); without firing it, an eagerly-built frame that the parent never
        # touches would never run its load handler. Safe if no handler is set
        # (dispatches to an empty listener list). Guarded so a frame whose load
        # handler throws doesn't abort the build.
        V8Runtime.engine_call(realm, 'fireWindowLoad') rescue nil
      end

      # A document a navigation of a window `window.open` made in this isolate made, loaded into realm `realm` — a new
      # one's, or the one of its initial about:blank, whose Window it keeps (`reuse_window_realm`): made of `init`
      # (Browser#document_init: its URL, its origins, its policy container, its referrer, its controller, a replay's
      # classic history API state), the client its navigation reserved (`client_id`) — then its parse and its scripts.
      private def load_window_document(realm, body, init, client_id: nil)
        V8Runtime.engine_call(realm, 'updateLocation', init['url'])
        # (…its `Date` what its server rendered it with: the host's clock's offset, where that has moved since its opener's
        # document was booted)
        V8Runtime.engine_call(realm, 'setTimeTravel', @browser.window_travel_offset_ms)
        adopt_client_id(realm, client_id)
        load_document(realm, body, init)
        @browser.sw_document_loaded(realm.id)
      end
      # …and either's — a frame's too — made of `init` in realm `realm`: what HTML "create and initialize a Document object"
      # makes it of first — its origins, its base URL, what it begins with: bridge.entry.js `initializeDocument`,
      # document_init.rs `documentCreate` — then what the block seeds (a frame's viewport and margins, the WindowProxies
      # of its navigable retargeted over a window whose origin is already its document's), then its parse.
      private def load_document(realm, body, init)
        V8Runtime.engine_call(realm, 'initializeDocument', init)
        yield if block_given?
        # (…its response's `Refresh` header its declarative refresh, its `Link` header what it preloads: HTML "create and
        # initialize a Document object")
        walks_guarded { V8Runtime.engine_call(realm, 'loadDocument', body.to_s, init['contentType'].to_s, init['refresh'], init['link']) }
      end

      # Navigate window realm `id` from its initial about:blank to a document of that one's origin: loaded into the same
      # realm, its Window kept — HTML "create and initialize a Document object" reuses the initial about:blank's Window
      # for a document of its origin, so what the opener did to the window as `open()` returned (its properties, its
      # listeners: `w.onload = …`) the new document's Window has (Chrome measured for `open(url)`'s; Chrome makes a new
      # Window for `open()` then `location = url`, which HTML does not). Its Document object is the one its realm has,
      # renewed (dom-nodes.js `renewDocument`) and parsed again — a gap: HTML makes a new one (CLAUDE.md).
      def reuse_window_realm(id, body, init, client_id: nil)
        realm = frame_realms[id] or return nil
        # (…the initial about:blank a service-worker client no more — its document replaced, its controller none, as a
        # document's unload makes it: Handle Service Worker Client Unload — the new document a client of its own)
        V8Runtime.engine_call(realm, 'swClientDiscarded')
        @browser.sw_unregister_client(id)
        V8Runtime.engine_call(realm, 'renewDocument')
        load_window_document(realm, body, init, client_id: client_id)
        id
      rescue StandardError => e
        @browser.log_console('warn', "window realm load failed: #{e.message}")
        id
      end

      # Build a same-origin auxiliary WINDOW (window.open / open_new_window) as a
      # realm in THIS isolate — like an iframe's frame realm, but top-level: `parent`
      # === `top` === the window itself (the bridge default, so unlike
      # create_frame_realm we don't wire them to a container), and `window.opener`
      # points at the opener realm's WindowProxy. Tracked in `frame_realms` so
      # realm_call / the event loop's step / dispose_frame_realms cover it for free.
      # Returns the new realm's context id; the opener-side `window.open` wraps it in
      # a `frameWindowProxyFor` (platform-globals.js), so `popup.document` is a real
      # same-isolate Document (cross-window adoptNode works). The single isolate also
      # makes a same-origin window far cheaper than today's isolate-per-window.
      # (…`retarget_from` the realm whose document this one replaces — its window the same WindowProxy wherever a realm
      # holds one, retargeted before the document's scripts run: `realmHooks.retargetWindowProxy` — `init` what a
      # navigation's document is made of (Browser#document_init), `client_id` the client its navigation reserved;
      # `window_name` a new window's target name, its session history's to keep from then on, as a navigation of it hands
      # it on: navigables.rs `window_name`)
      def create_window_realm(
        url,
        body,
        opener_id: nil,
        window_name: nil,
        window_key: nil,
        retarget_from: nil,
        client_id: nil,
        viewport: nil,
        group: page_group,
        init: nil
      )
        realm = seed_realm_bridge(ctx.create_context, group)
        # (…the host's clock's offset its opener's time origin holds, for its initial about:blank: agent_clock.rs `TimeOrigin`)
        V8Runtime.engine_call(realm, 'timeTravelFrom', opener_id.to_i) if opener_id
        # (…its viewport the window's — the one it was made with, a navigation's the document's before it had — which its
        # document loads at: viewport.rs)
        V8Runtime.engine_call(realm, 'viewportSet', viewport[0].to_i, viewport[1].to_i, true) if viewport
        # Mark it a top-level window realm: its location's navigations planned in its own realm's plan, which the host
        # takes for it (`consume_pending_window_nav`), as the page's are its own. That a script may close it, and the
        # realm that opened it (its `window.opener`), are the engine's (`setSteppedWindow` below), by the window's key:
        # the realm of its first document, which a document it navigates to keeps (navigables.rs `window_key`).
        window_key ||= realm.id
        V8Runtime.engine_call(realm, 'realmIdentify', 'windowKey', window_key.to_i)
        # `window.open()` with no URL opens about:blank — that IS the new document's URL, and a
        # realm built from the snapshot would otherwise keep reporting the OPENER's (making the
        # popup a phantom duplicate of its opener everywhere a document URL is read, the service-
        # worker client set included). What it is made of — its opener's origins, base URL and policy container — is
        # `init`'s, as any document's (document_init.rs `opener`), created as it loads below: its sandboxing the
        # window's popup sandboxing flag set, which `setSteppedWindow` records first.
        initial = url.to_s.empty?
        V8Runtime.engine_call(realm, 'updateLocation', 'about:blank') if initial
        # Register the realm as alive BEFORE its document loads: its inline scripts run
        # synchronously inside loadDocument and may post to a BroadcastChannel the
        # opener listens on (a blob popup that posts then self.close()s). The delivery
        # path gates on `frame_realm_alive?`, so the realm must already be tracked or its
        # own load-time post is dropped. Mirrors create_frame_realm seeding its depth /
        # parent maps before the load for the same reason.
        frame_realms[realm.id] = realm
        # Register with the page's (main) realm's stepped windows so the event loop
        # runs THIS realm's tasks too — otherwise its queued tasks (e.g. a
        # BroadcastChannel delivery from a blob document) never fire.
        V8Runtime.engine_call(ctx, 'setSteppedWindow', realm.id, true, opener_id&.to_i, window_key.to_i)
        V8Runtime.engine_call(realm, 'setWindowName', window_name.to_s) unless window_name.nil?
        window_realms << realm.id
        window_realms_changed
        retarget_window_proxies(retarget_from, realm.id) if retarget_from
        if initial
          load_document(realm, body, init)
          # (…a new window's initial about:blank completely loaded as it is made, firing no load: bridge.entry.js
          # `completeInitialDocument`)
          V8Runtime.engine_call(realm, 'completeInitialDocument') rescue nil
        else
          load_window_document(realm, body, init, client_id: client_id)
        end
        realm.id
      rescue StandardError => e
        @browser.log_console('warn', "window realm load failed: #{e.message}")
        if realm
          # The realm is registered (frame_realms / parents / the stepped windows)
          # BEFORE the document loads, so a load-time throw must roll all of that back
          # — otherwise frame_realm_alive? and the event loop keep treating a
          # disposed context as live. dispose_frame_realm unwinds the registries (and
          # disposes if registered); the explicit dispose is the backstop for a throw
          # that happened before registration.
          dispose_frame_realm(realm.id)
          realm.dispose rescue nil
        end
        nil
      end

      # ── Module scripts ──
      #
      # The engine keeps each document's module map and fetches its module graphs (module_map.rs); the host compiles each
      # module that comes in into a record of its realm (`module_record`) — the map keeps its number — and, as a module
      # script runs, links its graph by the links the map hands over and evaluates it (`eval_module_graph`). `target` is
      # the realm: nil for the main one, or a frame's / a window's context (a Module is bound to its context).

      # What a module of `target` came in as — `source`, its base URL `base` (its response's URL; an inline one's its
      # document's), its module type `type` (module_map.rs `ModuleType`) — made a module script (HTML "create a … module
      # script", `RuntimeShared.module_record_of`), its record carrying the referring script of the fetch options `plan`
      # and its base its `import()`s name: `[record, requests, base, script id]` (its requests the map takes: `RuntimeShared.module_requests`; its
      # script id what a stack frame of it names it by, module_map.rs `activeScript`); or its parse error
      # `[name, message, filename, lineno]`.
      def module_record(target, source, base, type, plan, inline: false)
        target ||= ctx
        base = base.to_s
        m = RuntimeShared.module_record_of(target, source, base, type, plan) do |body, host_defined|
          inline ? compile_inline_module(body, base, target, host_defined) : compile_fetched_module(body, base, target, host_defined)
        end
        id = (@module_record_seq += 1)
        module_table(target)[:records][id] = m
        [id, RuntimeShared.module_requests(m, source, type), base, m.script_id]
      rescue RustyRacer::ParseError => e
        RuntimeShared.module_error(e.message, base)
      end

      # A module script's graph run (bridge.entry.js `runModuleScript`), as the map handed it over (`moduleGraphResult`):
      # its links taken — `[root, base, [specifier, record, …], …]` — its root linked and evaluated: true where it ran (a
      # throw in it, or its top-level await's rejection, reported at its window, `error` event and all, as HTML "run a
      # module script" reports it: the realm's own `reportError` step), or its link's error to rethrow (an export none of
      # its modules has), `RuntimeShared.module_error`'s.
      def eval_module_graph(target, result)
        m = linked_module(target || ctx, result) or return false
        m.evaluate(report: '@steps.reportError')
        true
      rescue RustyRacer::ParseError, RustyRacer::RuntimeError => e
        # (ScriptTerminatedError deliberately propagates: a watchdog terminate must escalate)
        RuntimeShared.module_error(e.message)
      end
      # …its root's record, linked (RuntimeShared.linked_module).
      def linked_module(target, result) = RuntimeShared.linked_module(module_table(target), result)

      ModuleLinkFailed = RuntimeShared::ModuleLinkFailed

      # A fetched module's body compiled under its URL. No-cd warm path: once this isolate has compiled a URL, its in-memory
      # compilation cache holds the bytecode keyed by source — skip `cached_data` so V8 hits that cache directly (~0.04
      # ms/module) instead of paying the forced kConsumeCodeCache deserialize (~0.15 ms/module). The first compile of each
      # URL goes through the on-disk bytecode cache and warms it. The in-memory cache is source-keyed and re-populated by
      # every compile, so a changed body or a GC-aged-out entry costs ONE re-parse and is warm again — no sticky cliff.
      # (Only the on-disk blob for a changed body stays unwarmed; acceptable, module URLs here are fingerprinted-immutable.)
      # Realms share the isolate's cache, so the tracking applies to frame-realm compiles too. On a cold rebuild, and
      # once a collection has cleared the cache, `@compiled_module_urls` is cleared and everything returns to the
      # `cached_data` path.
      def compile_fetched_module(body, url, target, host_defined)
        clears = Native.compilation_cache_clears
        unless clears == @compiled_module_clears
          @compiled_module_urls.clear
          @compiled_module_clears = clears
        end
        return target.compile_module(body, filename: url, host_defined: host_defined) if @compiled_module_urls.key?(url)

        sha     = OpenSSL::Digest::SHA256.hexdigest(body)
        version = self.class.cached_data_version_tag
        cached  = ScriptCache.lookup(sha, version, kind: :module)
        m       = target.compile_module(body, filename: url, cached_data: cached, host_defined: host_defined)
        ScriptCache.queue_warm(target, sha, url, body, version, kind: :module, stale: !cached.nil?) if cached.nil? || m.cache_rejected?
        @compiled_module_urls[url] = true
        m
      end
      # …an inline one's under its document's base URL: a script of its own each time, in no module map (HTML "create a
      # JavaScript module script"), cached by its source alone — one as big as a classic script the bytecode cache takes
      # (`SCRIPT_CACHE_MIN_BYTES`): a small one parses faster than its blob deserializes, and one that carries a request's
      # own data (a token, a timestamp, a record as JSON) is a source no other visit has, which would add a blob per visit.
      def compile_inline_module(body, url, target, host_defined)
        return target.compile_module(body, filename: url, host_defined: host_defined) if body.bytesize < SCRIPT_CACHE_MIN_BYTES

        sha     = OpenSSL::Digest::SHA256.hexdigest(body)
        version = self.class.cached_data_version_tag
        cached  = ScriptCache.lookup(sha, version, kind: :module)
        m       = target.compile_module(body, filename: url, cached_data: cached, host_defined: host_defined)
        ScriptCache.queue_warm(target, sha, url, body, version, kind: :module, stale: !cached.nil?) if cached.nil? || m.cache_rejected?
        m
      end

      # A realm's module records, by the number the map keeps, the links of each module the map handed over, by its base
      # URL, and the `import()`s it waits on its graphs for, by their token: the main realm's until a rebuild or a warm reset
      # makes it again (the key carries `Ctx#generation`: a warm reset keeps the same Ctx OBJECT), a frame's or a window's
      # until its realm is disposed.
      def module_table(target)
        return (@realm_module_tables ||= {})[target.id] ||= {records: {}, links: {}, imports: {}} unless target.equal?(ctx)

        key = [ctx.object_id, ctx.generation]
        @main_module_table = {records: {}, links: {}, imports: {}} if @main_module_table_key != key
        @main_module_table_key = key
        @main_module_table
      end

      # The host's steps of a realm's module scripts (subresource-host.js, bridge.entry.js), bound to it — nil the main
      # realm, whichever Ctx it is when they are called: a module's fetch landed and made a record (`H_MODULE_TAKE`), one
      # whose source the engine has made one (`H_MODULE_RECORD`), a module script's graph run, an `import()`'s graph come to what
      # it settles it with (`settleImport`).
      def attach_module_steps(c, realm = nil)
        c.attach('@moduleFetchTake', ->(r) {
          RuntimeShared.safe_call {
            answer = @browser.module_fetch_take(r)
            next answer unless answer.is_a?(Hash)

            # (…its response's referrer policy its fetch options' from here on: HTML "fetch a single module script", "if
            # referrerPolicy is not the empty string, set options's referrer policy to referrerPolicy")
            plan = answer[:policy] ? Native.subresource_plan_under(r['plan'].to_i, answer[:policy]) : r['plan'].to_i
            [*module_record(realm, answer[:source], answer[:base], r['type'], plan), plan]
          }
        })
        c.attach('@moduleRecord', ->(source, base, type, plan, inline) {
          RuntimeShared.safe_call {
            @browser.note_module_source_map(base, source) unless inline
            module_record(realm, source, base, type, plan, inline: inline)
          }
        })
        c.attach('@evalModuleGraph', ->(result) { RuntimeShared.safe_call { eval_module_graph(realm, result) } })
        c.attach('@settleImport', ->(token, result) {
          import = module_table(realm || ctx)[:imports].delete(token)
          RuntimeShared.settle_import(import, module_table(realm || ctx), result) if import
          nil
        })
      end

      # `import('x')` (rusty's dynamic-import hook, which hands over its RustyRacer::DynamicImport — of the realm the
      # import was called in, a frame's fetched and linked in that frame): its graph begun in that realm (bridge.entry.js
      # `moduleImport`, its module type by its `type` import attribute, the referring script its referrer's record
      # carries) under a token of the realm's module table, which settles it as its graph comes to what it does
      # (`settleImport`) — its promise pending meanwhile, the event loop running on.
      def attach_dynamic_imports(c)
        c.dynamic_import_handler = lambda do |import|
          type = RuntimeShared.import_type(import)
          next if type == false

          context = import.context
          target = context.id.zero? ? ctx : context
          token = (@import_seq = (@import_seq || 0) + 1)
          module_table(target)[:imports][token] = import
          V8Runtime.engine_call(target, 'moduleImport', token, import.specifier, type, import.host_defined || 0)
        end
      end

      # Back the JS-side `runScript` with Ruby host fns that bytecode-cache each big script body in a process-wide hash +
      # on-disk store (`Context#compile` + `Script#cached_data`). Discourse's main
      # chunk is ~140 ms of parse + JIT per visit otherwise; the cache reduces
      # it to a deserialize + run path. Worker isolates run on their own
      # threads — `compile` from the main thread against a Worker isolate is
      # unsafe — so the class-level `attach_host_fns` (used by `build_worker`)
      # intentionally skips this attach.
      # V8's bytecode cache only pays off above a body-size threshold
      # — the rendezvous round-trip + Ruby-side SHA256 + disk read
      # runs ~150–300 µs, while compiling a tiny script in the
      # realm (`runClassicScript`) is a few µs. Above the
      # threshold, V8 parse + JIT cold-path is multiple ms — worth
      # the cache. Redmine's jQuery + Stimulus inline scripts
      # (median ~400 B) dominated the regression: pre-threshold,
      # routing every snippet through Ruby blew the 122-test suite
      # from 56 s → 224 s. Threshold sweep:
      #
      #   threshold | Redmine wall
      #     1 KB    | 143 s
      #     8 KB    | 103 s
      #    32 KB    |  90 s
      #    64 KB    |  62 s  ← baseline parity
      #
      # 64 KB keeps Discourse's main Ember chunk (140 KB+) on the
      # cache path while Stimulus / Trix / etc. shorts stay on the
      # in-engine path. `CSIM_SCRIPT_CACHE_MIN_BYTES=0` forces
      # the cache for everything (debug / cross-process bench).
      SCRIPT_CACHE_MIN_BYTES = (ENV['CSIM_SCRIPT_CACHE_MIN_BYTES'] || '65536').to_i

      def attach_run_script_with_cache(c)
        version_tag = self.class.cached_data_version_tag
        debug = Simulated.env_flag?('CSIM_SCRIPT_CACHE_DEBUG')
        # Big bodies → the bytecode cache: the code it keeps of one this isolate has not compiled before (a binary String,
        # a Uint8Array to the page), which the engine compiles the page's own string from (engine.js `runScript`, script.rs
        # `runClassicScript`) — nil where it keeps none. Only such a script comes here: one compiled before the engine
        # finds in V8's source-keyed in-memory cache (script.rs `scriptCompiledBefore`) — none of a 19 MB chunk's text
        # copied out of V8 (~30 ms a visit), nor its SHA256 taken, nor the disk read — and finds by the identity of the
        # string the isolate holds of it (subresource_obtain.rs `held_text_in`), which a compile of the host's copy of it
        # would have had V8 compare in full with that copy on every page. The dispatcher below runs small bodies in the
        # engine with none, so they don't pay the rendezvous round-trip.
        # V8 forbids `produce_cache: true` from inside a host-fn callback, so a miss — or a blob the engine refused
        # (`@scriptCodeCacheStale`) — is queued for a top-level produce by `ScriptCache.warm_pending!` after the current
        # `V8Runtime#call` returns.
        c.attach('@scriptCodeCache', ->(label, body) {
          src    = body.to_s
          sha    = OpenSSL::Digest::SHA256.hexdigest(src)
          cached = ScriptCache.lookup(sha, version_tag)
          $stderr.puts "[runScript] label=#{label.to_s[0, 60]} hit=#{!cached.nil?}" if debug
          ScriptCache.queue_warm(c, sha, label, src, version_tag) if cached.nil?
          cached
        })
        c.attach('@scriptCodeCacheStale', ->(label, body) {
          src = body.to_s
          $stderr.puts "[runScript] label=#{label.to_s[0, 60]} rejected" if debug
          ScriptCache.queue_warm(c, OpenSSL::Digest::SHA256.hexdigest(src), label, src, version_tag, stale: true)
          nil
        })
        # A javascript: URL's source (url-parse.js `evaluateJavascriptSource`), run as a top-level Script, as HTML runs it — its
        # declarations the global's wherever they sit — its completion value handed back only where it is a primitive:
        # a string replaces the document, and an object it ends with (`javascript:window.open(…)`'s Window) is never
        # walked. A throw is rethrown as the value thrown, which the caller reports.
        c.attach('@runJavascriptURL', ->(label, body) { c.eval_primitive(body.to_s, filename: label.to_s) })
        install_run_script_dispatcher(c)
      end

      # The JS-side `runScript` dispatcher: every classic script run as a Script of the realm in the engine (script.rs
      # `runClassicScript`: HTML "run a classic script" — its top-level declarations the global ones, its `let` / `const` /
      # `class` in the global lexical environment the realm's scripts share, a redeclaration a SyntaxError before any of
      # it runs; named its label, which its errors' stacks and its `import()`s' referrer report), a body past the
      # bytecode-cache threshold from the code the host fns above keep of it: engine.js `installRunScript`. It snapshots
      # the CURRENT `scriptCodeCache` host fns, so it must run after the attach it captures
      # (`attach_run_script_with_cache` installs it last for exactly that reason).
      # With the cache off there is nothing to ask the host for: every script is compiled in the engine as it is.
      def install_run_script_dispatcher(c)
        V8Runtime.engine_call(c, 'installRunScript', ScriptCache.enabled? ? SCRIPT_CACHE_MIN_BYTES : Float::INFINITY)
      end

      # A fresh per-frame realm boots from the snapshot, so the realm's own state is seeded as the page's is
      # (`init_realm`), and its layout; the `runScript` dispatcher comes from `attach_run_script_with_cache`
      # (realm-bound).
      def reseed_realm_js(c, group = nil)
        init_realm(c, group)
        seed_layout(c)
      end

      # The host functions of the table (HostFns), and the window's or worker's own beside them (`own`, by name — over the
      # table's of a name), on `c`'s host object at one rendezvous: this runs per cold build, per worker, and per warm
      # realm reset. Class-level, as a worker isolate has no Runtime instance wrapping it.
      def self.attach_host_fns(c, browser, own = {}, except: [])
        c.attach_many(HostFns.browser(browser, except: except).merge(own.transform_keys {|name| "@#{name}" }))
        # Register the bridge's recorder for V8's promise-reject notifications
        # — the one channel that surfaces rejections no handler sees by HTML's
        # notify task (fire-and-forget async functions, bare `Promise.reject`,
        # a throwing `then` callback with nothing downstream): unhandled-rejection.js
        # `watchPromiseRejections`. Post-snapshot: the host namespace doesn't exist
        # while the snapshot is built, which is why it is ours to ask. Main realm only —
        # the recorder routes per-realm via `contextGlobal` itself, and a
        # frame-realm registration would dangle once that realm is disposed.
        V8Runtime.engine_call(c, 'watchPromiseRejections')
      end

      # Worker-isolate factory: fresh isolate from the shared snapshot, the host functions attached — the table's and the
      # worker's own (`worker_fns`, Browser#run_worker's: what rides its outbox to the window's thread) — and its worker
      # scope installed. Returns the `WorkerRuntime` that `Browser#run_worker` drives.
      def self.build_worker(browser, worker_fns, kind:, name: '', isolated: false, secure: true)
        c = Ctx.new(snapshot: snapshot)
        # (…but no hijackable fetch: a held response is delivered to a window's realm alone, so a worker's XHR goes the
        # way every request did before one could be held — answered at once)
        attach_host_fns(c, browser, worker_fns, except: ['rackFetchAsync'])
        # The worker's scope, of its KIND — 'dedicated', 'shared' or 'service' — and name (worker-globals.js).
        # (…cross-origin isolated as the context that made it is — a service worker by no document's headers: not)
        V8Runtime.engine_call(c, 'installWorkerScope', kind, name.to_s, isolated, secure)
        # …its blob URLs entered in its window's registry, as the page's are (`init_page_realm`).
        V8Runtime.engine_call(c, 'setBlobWindow', browser.blob_window)
        # …and the user agent a test set, which its navigator answers as its requests send it.
        V8Runtime.engine_call(c, 'setUserAgent', browser.default_user_agent) if browser.default_user_agent
        network_conditions(c, browser)
        WorkerRuntime.new(c)
      end
    end
  end
end
