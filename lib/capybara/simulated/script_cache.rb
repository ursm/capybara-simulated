# frozen_string_literal: true

require 'fileutils'
require_relative 'bytes_lru'
require_relative 'env'

module Capybara
  module Simulated
    # Process-wide + on-disk cache of V8 `ScriptCompiler::CachedData`
    # blobs keyed by `(version_tag, sha256(body))`. V8Runtime feeds
    # every `runScript` body through here so the second visit
    # (and every subsequent process) skips the parse + JIT step on
    # large app bundles — Discourse's main chunk goes from ~140 ms of
    # recompile per visit to a deserialize + run path.
    #
    # Cross-process portability requires snapshot-bytes equality:
    # `RustyRacer::Snapshot.new(source)` is non-deterministic, so the
    # blobs we produce here are only consumable by another process if
    # that process loads the SAME snapshot bytes via `Snapshot.load`.
    # `V8Runtime.build_snapshot` handles that side.
    #
    # **Produce path stays at top level.** `Context#compile(produce_
    # cache: true)` is unsafe inside a host-fn callback (V8's
    # `CreateCodeCache` corrupts the parser when re-entered — rusty_racer
    # raises immediately). The host-fn consumer queues misses;
    # `V8Runtime#call` drains the queue from top-level Ruby after each
    # bridge call returns.
    module ScriptCache
      DEFAULT_DIR = File.join(ENV['HOME'] || '/tmp', '.cache', 'capybara-simulated', 'script-cache')
      # A blob no process has read or written for this long goes — a body an app no longer serves (each asset rebuild's
      # digest is a new one), a version tag a V8 upgrade left behind — when a process next writes one (`prune`), as the
      # snapshot cache's do (V8Runtime::SNAPSHOT_STALE_S). Age, not version: the directory is shared by every tree and
      # every process on the machine, each of which may run another V8.
      STALE_S = 7 * 24 * 3600
      # The blobs a process holds, more than an app's bundles come to: a big inline script that carries a request's own data
      # is another source, and another blob, on every visit. One let go of is read from disk again.
      MEM_BYTES = 256 << 20

      @lock     = Mutex.new
      @mem      = BytesLru.new(MEM_BYTES)
      @pending  = {}
      @writer_q = nil
      @writer_t = nil

      at_exit { ScriptCache.flush! }

      class << self
        def dir = ENV['CSIM_SCRIPT_CACHE_DIR'] || DEFAULT_DIR
        # `V8Runtime#call` drains `warm_pending!` after EVERY host-fn call (finds,
        # polls, dispatch), so this is one of the hottest Ruby methods — memoize
        # the env decision instead of re-reading ENV + allocating a string per
        # call (the var is fixed per process).
        def enabled?
          return @enabled unless @enabled.nil?
          @enabled = Simulated.env_flag?('CSIM_SCRIPT_CACHE', default: true)
        end

        def lookup(sha, version_tag, kind: :script)
          return nil unless enabled?
          key = cache_key(sha, version_tag, kind)
          mem_hit = @lock.synchronize { @mem[key] }
          return mem_hit if mem_hit
          path = disk_path_for(sha, version_tag, kind)
          blob = File.binread(path) rescue nil
          return nil unless blob
          # (…its use marked, as it is read — `@mem` answers it after, for as long as it holds it — so `prune` keeps a blob that is read and never written)
          File.utime(nil, nil, path) rescue nil
          @lock.synchronize { @mem[key] || @mem.store(key, blob, blob.bytesize) }
        end

        def store(sha, version_tag, blob, kind: :script)
          return unless enabled? && blob
          key = cache_key(sha, version_tag, kind)
          @lock.synchronize { @mem.store key, blob, blob.bytesize }
          enqueue_disk_write(disk_path_for(sha, version_tag, kind), blob)
        end

        # `stale: true` = the caller HAD a blob and V8 rejected it (the
        # snapshot bytes changed under the same version tag — a bridge edit
        # rebuilds the snapshot, and `Snapshot.new` is non-deterministic).
        # The rejected blob must be evicted from `@mem`, or this guard would
        # treat it as "already cached" and skip the re-produce forever:
        # every visit then hits the stale blob, rejects, and full-parses —
        # a silent, permanent loss of the bytecode cache (caught 2026-06-12:
        # 113/113 rejects on the Discourse perf sample).
        def queue_warm(ctx, sha, label, body, version_tag, kind: :script, stale: false)
          return unless enabled?
          key = cache_key(sha, version_tag, kind)
          @lock.synchronize {
            @mem.delete(key) if stale
            return if @mem.key?(key) || @pending.key?(key)
            @pending[key] = {ctx: ctx, label: label, body: body, version_tag: version_tag, sha: sha, kind: kind}
          }
        end

        def warm_pending!
          # Fast path: `V8Runtime#call` drains here after every host-fn
          # call (including hot polling like `settleGenGet` /
          # `hasReadyTimer`), so the empty-queue branch must not pay
          # the mutex round-trip. `@pending.empty?` lock-free read is
          # safe — at worst a queued miss waits one extra `call`.
          return unless enabled? && !@pending.empty?
          pending = @lock.synchronize { p = @pending; @pending = {}; p }
          return if pending.empty?
          pending.each_value {|job|
            ctx = job[:ctx]
            next unless ctx.respond_to?(:compile)
            begin
              handle = if job[:kind] == :module
                         ctx.compile_module(job[:body], filename: job[:label].to_s, produce_cache: true)
                       else
                         ctx.compile(job[:body], filename: job[:label].to_s, produce_cache: true)
                       end
              blob = handle.cached_data
              handle.dispose
              store(job[:sha], job[:version_tag], blob, kind: job[:kind]) if blob
            rescue StandardError
              # Best effort: a body that fails to produce a cache
              # just keeps doing a parse-from-source next encounter.
            end
          }
        end

        def flush!
          q = @lock.synchronize { @writer_q }
          return unless q
          done = Queue.new
          q.push([:sync, done])
          done.pop
        end

        private

        def cache_key(sha, version_tag, kind = :script)
          prefix = kind == :module ? 'm:' : ''
          "#{version_tag}/#{prefix}#{sha}"
        end

        def disk_path_for(sha, version_tag, kind = :script)
          prefix = kind == :module ? 'm-' : ''
          File.join(dir, version_tag.to_s, "#{prefix}#{sha}.bin")
        end

        # Single background writer serialises disk I/O so the host-fn
        # callback returns immediately. Parallel-worker writes to the
        # same path are made safe by the tempfile+rename pattern. Its first
        # job prunes the stale blobs, once a process, on its thread.
        def enqueue_disk_write(path, blob)
          q = @lock.synchronize {
            unless @writer_q
              @writer_q = Queue.new
              @writer_q.push([:prune])
              @writer_t = Thread.new { writer_loop(@writer_q) }
              @writer_t.name = 'csim-script-cache-writer'
            end
            @writer_q
          }
          q.push([:write, path, blob])
        end

        def writer_loop(q)
          while (job = q.pop)
            case job[0]
            when :write
              _, path, blob = job
              write_atomically(path, blob) rescue nil
            when :prune
              prune
            when :sync
              job[1].push(:done)
            end
          end
        end

        # The blobs not read or written for `STALE_S` deleted — a write a crashed process left half done too — and the
        # version-tag directories that leaves empty. Another process reading one as it goes misses, and compiles from source.
        def prune
          cutoff = Time.now - STALE_S
          Dir.glob(File.join(dir, '*', '*.{bin,tmp}')).each do |f|
            File.delete(f) if File.mtime(f) < cutoff
          rescue SystemCallError
            next
          end
          Dir.glob(File.join(dir, '*/')).each do |d|
            Dir.rmdir(d) if Dir.empty?(d)
          rescue SystemCallError
            next
          end
        end

        def write_atomically(path, blob)
          FileUtils.mkdir_p(File.dirname(path))
          tmp = "#{path}.#{Process.pid}.#{Thread.current.object_id}.tmp"
          File.binwrite(tmp, blob)
          File.rename(tmp, path)
        end
      end
    end
  end
end
