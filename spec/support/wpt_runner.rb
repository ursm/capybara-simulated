# frozen_string_literal: true

require_relative 'fonts'
require 'capybara/simulated'
require 'rack'
require 'yaml'
require 'zlib'
require 'set'
require 'json'
require 'io/wait'
require 'open3'
require 'tmpdir'
require 'digest'
require 'securerandom'
require 'cgi/escape'
# The reftest raster diff reads both renderings' PNGs with the driver's own decoder.
require_relative 'raster'
require_relative 'layout_declines'
require_relative 'engine_global'

# Drives the vendored web-platform-tests (spec/wpt/) through the :simulated
# driver and normalises each file's testharness.js results. Shared by the
# behavioural-conformance gate (spec/support/wpt_gate.rb) and the allowlist regenerator
# (script/regen_wpt_expected_failures.rb).
#
# Per file the runner: serves spec/wpt/** through a Rack app, visits the test,
# dispatches window 'load' (the driver doesn't auto-fire it), drains the
# virtual clock so the harness completion + any async-test timers run, and
# reads the results our reporter (spec/wpt/resources/testharnessreport.js)
# stashed on `globalThis.__wptResults`.
#
# A REFTEST has no harness: it names a reference with `<link rel="match">` and is
# judged by rendering both through the painter and comparing the images (see
# `run_reftest`). It reports in the same shape as a harness file — one
# pseudo-subtest per reference — so the gate, the allowlists and wpt_diag treat
# the two kinds identically.
#
# A CRASHTEST asserts nothing: it passes when it loads, and paints, without a crash
# (see `run_crashtest`) — one pseudo-subtest again, whatever is in the file.
module WptRunner
  ROOT              = File.expand_path('../wpt', __dir__)
  REASON_PHRASE_ENV = Capybara::Simulated::Browser::REASON_PHRASE_ENV
  # The generic WPT `.py` request-handler executor (a minimal wptserve shim), one process serving them in turn.
  PY_HANDLER        = File.expand_path('../../script/wpt_py_handler.py', __dir__)
  # One .py request at a time — see `run_py_handler`.
  PY_EXEC_LOCK      = Mutex.new
  PY_ANSWER_TIMEOUT = 60
  PY_CACHE_PREFIX   = File.join(Dir.tmpdir, 'csim-wpt-pycache')
  EXPECTED_PATH     = File.expand_path('wpt_expected_failures.yml', __dir__)
  OUT_OF_SCOPE_PATH = File.expand_path('wpt_out_of_scope.yml', __dir__)
  SKIP_PATH         = File.expand_path('wpt_skip.yml', __dir__)

  # Sentinel allowlist value for a file whose harness never reaches completion
  # (unsupported include, parse crash, real hang → testharness timeout, …).
  HARNESS_ERROR = 'HARNESS_ERROR'

  # A file's HARNESS status (testharness's OK / ERROR / TIMEOUT / PRECONDITION_FAILED) is held to the allowlist as a
  # subtest of its own: a status other than OK is a pseudo-subtest that fails, `[harness] ERROR`, … — and so is a
  # run that reports no subtest at all. Without it a file whose harness errored passed on whatever subtests it had
  # made: one whose include is missing (an absolute `<script src>` not vendored: the helper undefined, the inline
  # script throwing) completed with none, measuring nothing — every idlharness file did — and one that threw past its
  # subtests (an uncaught HierarchyRequestError) gated green on the ones before the throw. Per variant: each one's
  # status counts. The pseudo-subtest names the status, not its message (which carries a stack, and would churn): a
  # file whose harness errors for a NEW reason, while it errored before, stays as listed.
  HARNESS_STATUSES = {1 => 'ERROR', 2 => 'TIMEOUT', 3 => 'PRECONDITION_FAILED'}.freeze
  NO_SUBTESTS = '[harness] no subtests'

  # Per-file drain budget. We drain in small virtual-clock steps and stop the
  # instant the harness reports completion — so sync and quick-async tests pay
  # almost nothing. A file with a still-pending test then gets its virtual clock
  # jumped past testharness's own harness-timeout horizon, which fires the
  # `setTimeout(tests.timeout, …)` testharness arms internally and completes the
  # file with every pending subtest marked TIMEOUT. (The global `timeout()` is a
  # no-op unless the file opted into `explicit_timeout`, so it can't be used to
  # force this.) Big virtual jumps are ~free in wall-clock — they only run the
  # few timers actually due — so the suite still runs in seconds.
  # Progress-aware normal drain: pump ONE real-cadence animation frame at a time
  # (`Browser#run_event_loop_frame`) and keep going while the page makes progress, up
  # to a generous frame cap. Each frame runs ALL work ready at the current instant
  # to quiescence (microtasks, due-now timers, render-phase rAF, and the nav /
  # form-submit / worker chains they trigger) and THEN advances ONE frame interval
  # — modelling a real browser. The clock therefore tracks real cadence (~16.67
  # ms/frame) instead of the ~100 ms-per-evaluate_script poll tick the old loop
  # incurred three times per frame (~20× too fast). That matters for files running
  # many sequential rAF `promise_test`s (focus-dynamic-type-change-on-blur: ~80
  # tests × 2 rAF; focus-navigation's double-rAF per Tab hop): their queues drain
  # inside testharness's own 10 s harness timeout, where the old fast clock tripped
  # it after ~30 frames and marked the still-pending tests TIMEOUT. A genuinely
  # idle test (only far-future timers like the harness timeout remain) makes no
  # progress and bails to the force-timeout below within DRAIN_IDLE_BAIL frames; a
  # self-rescheduling animation loop is bounded by DRAIN_MAX_STEPS (then the force
  # jump fires testharness's timeout).
  FRAME_MS           = 16   # ~one 60 Hz animation frame (run_loop_step takes whole ms)
  # Frame cap: FRAME_MS × DRAIN_MAX_STEPS (≈ 10.2 s) lands just past testharness's
  # 10 s harness timeout, which self-completes a still-running normal file first.
  DRAIN_MAX_STEPS    = 640
  LONG_TIMEOUT       = %r{<meta\s+name=["']?timeout["']?\s+content=["']?long|^//\s*META:\s*timeout=long}i
  # Consecutive no-progress frames → idle → force-timeout. Only ever reached while the harness is
  # still PENDING (the loop breaks the instant `__wptResults` is set), so this bounds "how long a
  # pending-but-apparently-idle page waits before we force testharness's timeout". It must clear the
  # longest INVISIBLE completion chain: a promise_test resolving off a cross-isolate SW message
  # (body → test.done → cleanup=unregister/terminate-worker → next test) progresses over several
  # frames via microtasks + worker-thread wall time with NO DOM / timer / async-channel footprint, so
  # the progress detector can't see it. Under CPU load that chain takes ~4 frames; at the old value of
  # 2 the runner force-timeouted a promise_test one round-trip from completing (postmessage.https
  # transferable-ArrayBuffer subtests flaked [TIMEOUT] under load — see settle_drain memory). 12 gives
  # margin without materially slowing a genuinely-idle page's force-timeout (12 × FRAME_MS ≈ 190 ms,
  # still far below testharness's 10 s harness timeout and the DRAIN_MAX_STEPS cap).
  DRAIN_IDLE_BAIL    = 12
  # Real-time grace rounds after an idle-bail before the force-timeout (see the
  # drain loop): 10 ms sleep + one frame each, resumed on any progress signal.
  DRAIN_GRACE_ROUNDS = 20
  # Real-time bounds on the clock-hold while cross-thread work is in flight — a
  # worker's, or an `<img>` fetched on a host thread (the wait-hold branch of the
  # drain loop): a page's `step_timeout(2000)` race against an image's entry must
  # not be decided by how loaded the CI runner is (resource-timing/sizes-redirect-img
  # flaked exactly so). Generous — they only bite
  # on a page whose worker pending never resolves (a wedged counter would
  # otherwise hold the clock forever); a healthy loaded runner resumes on the
  # next delivered reply, typically well under a second per stretch.
  # Per-STRETCH (one uninterrupted run of held frames) — catches a wedge fast.
  DRAIN_WORKER_WAIT_MAX_S = 10
  # Cumulative per FILE — a page alternating brief progress with wedged waits
  # re-arms the stretch bound each time, so without a file-level ceiling its
  # wall time is only bounded by stretches × 10 s. Far above any legitimate
  # total (a loaded CI file's holds sum to seconds).
  DRAIN_WORKER_WAIT_FILE_MAX_S = 120
  # A frame with no rAF / async / due-now work still counts as PROGRESS (resets the
  # idle-bail) while a timer is parked within this horizon — a `step_timeout`-style
  # wait the test is deliberately sitting on (e.g. confirming a `scrollend` does NOT
  # fire within 500 ms). Without this the runner declares such a wait idle after
  # DRAIN_IDLE_BAIL frames (~33 ms) and force-timeouts the still-pending test before
  # its wait resolves. The horizon sits above the longest legitimate per-test wait
  # in the corpus (3 s) and below testharness's 10 s normal harness timeout, so a
  # genuinely idle page (only that far-future timeout parked) still bails promptly.
  DRAIN_PENDING_TIMER_HORIZON_MS = 5_000
  FORCE_TIMEOUT_MS   = 12_000  # > the 10 s normal harness timeout (+ margin)
  LONG_TIMEOUT_MS    = 55_000  # cumulative ≈ 67 s > the 60 s `meta timeout=long`
  POST_TIMEOUT_STEPS   = 3   # let a completion that chains through a final
                             # microtask / timer hop land after the jump
  POST_TIMEOUT_STEP_MS = 50  # small virtual step per post-jump settle hop
  DRAIN_ITER         = 5_000
  # `runLoopStep`'s per-call task cap pins the virtual clock to `limit` only
  # when it runs out of *due* timers — if it hits the iter cap first it returns
  # short of `limit`. The big force jumps must actually reach the harness-timeout
  # horizon, so they get a cap large enough to walk a 1 ms-clamped setInterval
  # across the whole 67 s (≈67 k firings) plus margin.
  FORCE_DRAIN_ITER   = 100_000

  CONTENT_TYPES = {
    '.html' => 'text/html',
    '.htm'  => 'text/html',
    '.xhtml' => 'application/xhtml+xml',
    '.xht'  => 'application/xhtml+xml',
    '.xml'  => 'application/xml',
    '.js'   => 'text/javascript',
    '.mjs'  => 'text/javascript',
    '.json' => 'application/json',
    '.svg'  => 'image/svg+xml',
    '.css'  => 'text/css',
    '.event_stream' => 'text/event-stream',   # wptserve constants.py
    '.wasm' => 'application/wasm',
    '.gif'  => 'image/gif',
    '.png'  => 'image/png',
    '.jpg'  => 'image/jpeg',
    '.jpeg' => 'image/jpeg',
    '.bmp'  => 'image/bmp',
    '.webp' => 'image/webp',
    '.avif' => 'image/avif',
    '.mp4'  => 'video/mp4',
    '.webm' => 'video/webm',
    '.ogv'  => 'video/ogg',
    '.ogg'  => 'audio/ogg'   # .ogg is ambiguous; the common meaning is Ogg audio (.ogv is the video ext)
  }.freeze

  # Canonical WPT server identity for `.sub.*` template substitution. wptserve
  # rewrites `{{host}}` / `{{ports[...]}}` / `{{domains[...]}}` / … in `.sub.`
  # files at serve time; we emulate the subset our vendored corpus uses and
  # visit `.sub.` files at this exact host:port (see `run`) so resolved-URL
  # assertions — e.g. innerhtml-mxss's `a.href` — match. Non-`.sub.` files keep
  # the default www.example.com origin, so this is scoped to the `.sub.` set.
  SUB_HOST        = 'web-platform.test'
  SUB_ALT_HOST    = 'not-web-platform.test'
  # (…and the default origin's host, with its alt host)
  DEFAULT_HOST     = 'www.example.com'
  DEFAULT_ALT_HOST = 'not-example.com'
  # The first of the ports it serves each scheme at.
  SUB_HTTP_PORT   = '8000'
  SUB_HTTPS_PORT  = '8443'
  # `ports[http][1]` / `ports[https][1]` — the SECOND port wptserve exposes, a genuinely
  # different origin from port [0]. The in-process app routes by host+path (port is
  # ignored on dispatch), so a distinct port is purely an origin distinction that lets
  # the "same domain, different port" CORS scenarios actually be cross-origin.
  SUB_HTTP_PORT2  = '8001'
  SUB_HTTPS_PORT2 = '8444'
  # WebSocket ports (`ports[ws][0]` / `ports[wss][0]`) — wptserve's defaults. The
  # websockets `.sub.js` files build `ws://{{host}}:{{ports[ws][0]}}/echo`; the in-process
  # app routes WS upgrades by host+path (port ignored on dispatch), so these are just the
  # origin markers the URL carries.
  SUB_WS_PORT     = '8880'
  SUB_WSS_PORT    = '8881'
  SUB_ORIGIN     = "http://#{SUB_HOST}:#{SUB_HTTP_PORT}"
  # wptserve serves a `.https.*` file only over its HTTPS origin (the `.https.`
  # filename marker IS that routing): same canonical host, the https port. A test
  # that reads `get_host_info().HTTPS_ORIGIN` and compares it to its own
  # `location.host` (the cross-partition blob suite) only matches when visited
  # here, and only here does `location.protocol === 'https:'` pick the https ports.
  SUB_HTTPS_ORIGIN = "https://#{SUB_HOST}:#{SUB_HTTPS_PORT}"

  # WPT's universal cross-context message bus (common/dispatcher/dispatcher.js
  # send()/receive()) stores per-uuid FIFO queues in a SERVER-WIDE stash shared
  # across every browsing context and origin — that sharing is the whole point: a
  # popup on one site reads what an opener on another wrote. The vendored
  # dispatcher.py needs wptserve's persistent `request.server.stash`, which our
  # per-request `python3` subprocess can't provide (a fresh process each call sees
  # an empty stash → eternal "not ready"). So back the queue natively in-process.
  # One Rack app serves all origins here, so a single uuid→queue map IS the
  # server-wide stash. Guarded by a mutex (worker threads poll it concurrently).
  DISPATCHER_STASH = Hash.new {|h, k| h[k] = [] }
  DISPATCHER_LOCK  = Mutex.new

  # File-backed request.server.stash for the .py shim (each request runs as a process of its own would, so
  # cross-request state must live on disk). One dir for the process,
  # cleared per file (run_one) for the same run-order independence the session reset gives.
  require 'digest'
  require 'tmpdir'
  require 'fileutils'
  module_function

  # The `server.stash` directory, per PROCESS rather than per module load: the regenerator FORKS
  # workers, and they inherit whatever the parent had already built. `prepare_session!` clears this
  # directory per file, so a shared one would let one worker delete another's in-flight entry.
  # Keyed on the pid, so a fork gets its own without any handoff. (Under flatware the shard files
  # load this module AFTER the fork, so each worker already had its own — this only makes that
  # independence explicit instead of incidental.)
  STASH_LOCK = Mutex.new
  def stash_dir
    return @stash_dir if @stash_dir && @stash_pid == Process.pid
    # Synchronised because `run_py_handler` reads this from the driver's threads (see its header),
    # and the memo is otherwise check-then-act: a lost race would mktmpdir twice and leave
    # `prepare_session!` clearing a directory the handlers aren't writing to. Once per process, so
    # the lock costs nothing. (A forked child re-enters here with the parent's ivars set and its
    # own pid, which is the whole point — it must not share the parent's stash.)
    STASH_LOCK.synchronize do
      next @stash_dir if @stash_dir && @stash_pid == Process.pid
      owner      = Process.pid
      @stash_pid = owner
      @stash_dir = Dir.mktmpdir('csim-wpt-stash')
      dir        = @stash_dir
      at_exit { FileUtils.remove_entry(dir, true) if Process.pid == owner }
      @stash_dir
    end
  end

  # The python3 serving the `.py` requests of this process (script/wpt_py_handler.py): one, started as the first needs it —
  # a fresh one per request cost ~28 ms of interpreter start each, which a file of 400 redirect hops (fetch/api/redirect/
  # redirect-count) spent past its budget under load — and per PROCESS, as the stash is: a forked regen worker starts its
  # own. Its stdin and stdout, or nil where it could not be started. (…ended with the process: stdin closed, it exits)
  def py_handler_process
    return @py_handler if @py_handler && @py_handler_pid == Process.pid
    @py_handler_pid = Process.pid
    stdin, stdout, waiter = Open3.popen2({'PYTHONPYCACHEPREFIX' => PY_CACHE_PREFIX}, 'python3', PY_HANDLER)
    stdin.binmode
    stdout.binmode
    owner = Process.pid
    at_exit { stdin.close if Process.pid == owner && !stdin.closed? }
    @py_handler = [stdin, stdout, waiter]
  rescue SystemCallError
    @py_handler = nil
  end

  # A response's body `bytes`, which its server took `seconds` over after its headers.
  # …in `pieces`, each up to a byte of it at so many of those seconds.
  SlowBody = Struct.new(:bytes, :seconds, :pieces) {
    def each
      from = passed = 0
      [*pieces, [bytes.bytesize, seconds]].each do |to, at|
        Capybara::Simulated::SleepHook.slept(at - passed) if at > passed
        yield bytes.byteslice(from...to) if to > from
        from, passed = to, [at, passed].max
      end
    end
  }

  # fetch/api/resources/infinite-slow-response.py, which writes until its client is gone — what no handler that answers once
  # can: 2 KB, then a byte each 10 ms, its state the stash's, `open` until it is over. A fetch's is cut by the driver
  # (`Browser::ENDLESS_SLEPT_MS`); past HORIZON_SECONDS it ends, as the shim's do, for a client that reads all of it.
  class EndlessBody
    HORIZON_SECONDS = 120

    def initialize(state_file)
      @state_file = state_file
      stash 'open'
    end

    def each
      yield '.' * 2048
      (HORIZON_SECONDS * 100).times do
        yield '.'
        Capybara::Simulated::SleepHook.slept(0.01)
      end
    end

    def close = stash('closed')

    private

    # (…as Python pickles a string, protocol 0)
    def stash(state) = (File.binwrite(@state_file, "V#{state}\n.") if @state_file)
  end
  # …the file the shim's stash keeps `key` of `path` in.
  def stash_file(path, key) = File.join(stash_dir, Digest::SHA1.hexdigest("#{path}\0#{key}"))

  # Run a vendored WPT `.py` request handler through script/wpt_py_handler.py (a
  # minimal wptserve shim), returning a Rack `[status, headers, [body]]` — or nil to
  # fall through (handler missing / python3 unavailable / malformed output) so the
  # caller serves the source as text as before. The request goes as one JSON line and
  # its body's bytes; the answer comes as one JSON metadata line then the raw body
  # bytes — binary-safe. The seconds it slept are the server's (`SleepHook.slept`), or the block's where one is given.
  def run_py_handler(pyfile, req, env)
    input = env['rack.input']
    body  = input ? input.read.to_s : ''
    input.rewind if input.respond_to?(:rewind)
    # Author-set request headers keep their EXACT names (casing + token chars) via the
    # raw side list browser.rb stashes; the CGI-mangled HTTP_* keys only reconstruct an
    # approximate Title-Case name, so use them solely for the headers NOT in that list
    # (the UA defaults: User-Agent, Host, Accept, …). inspect-headers / echo-headers echo
    # the names verbatim, so the author casing must survive.
    raw     = env['csim.raw_request_headers'] || []
    seen    = raw.map {|name, _| name.downcase }
    headers = raw.map {|name, value| [name, value.to_s] }
    # Skip the HTTP_* env keys that an author header already covers — matched on the
    # MANGLED key (apply_request_headers' upcase + '-'→'_'), since reconstructing the
    # name back can't recover the original (a tchar name's `_` would re-emerge as `-`),
    # so a name-level dedup would wrongly let the mangled twin through as a duplicate.
    covered = raw.map {|name, _|
      m = name.to_s.upcase.tr('-', '_')
      %w[CONTENT_TYPE CONTENT_LENGTH].include?(m) ? m : "HTTP_#{m}"
    }
    env.each do |k, v|
      next unless k.is_a?(String) && k.start_with?('HTTP_')
      next if covered.include?(k)
      headers << [k.sub('HTTP_', '').split('_').map(&:capitalize).join('-'), v.to_s]
    end
    # CONTENT_TYPE / CONTENT_LENGTH live in env without the HTTP_ prefix (CGI
    # convention); a handler that echoes them (content.py's X-Request-Content-Length)
    # needs them forwarded as ordinary headers — unless an author already set them (then
    # they're in the raw list with the author's casing, and re-adding would duplicate).
    headers << ['Content-Type', env['CONTENT_TYPE'].to_s] if env['CONTENT_TYPE'] && !seen.include?('content-type')
    headers << ['Content-Length', env['CONTENT_LENGTH'].to_s] if env['CONTENT_LENGTH'] && !seen.include?('content-length')
    # (…each value the bytes the driver sends, its JSON's a code point each)
    headers = headers.map {|name, value| [name, value.b.encode(Encoding::UTF_8, Encoding::ISO_8859_1)] }
    request = JSON.generate(
      handler:   pyfile,
      method:    req.request_method.to_s,
      url:       req.url.to_s,
      headers:   headers,
      doc_root:  ROOT,
      # request.server.stash backing dir — shared across a test file's requests (the CORS preflight-denied flow stashes
      # state across reset/preflight/complete); cleared per file in run_one.
      stash_dir: stash_dir,
      body_len:  body.bytesize
    )
    # Serialized: the driver's threads (a race-network leg's rack_fetch racing the page's own .py fetches) share the one
    # process, which answers a request at a time — the race semantics never need two .py handlers IN PARALLEL (the leg
    # races the worker's in-isolate busy-wait, not other IO), and .py handlers are subsecond. A process that died — or
    # answered out of the protocol — is let go of, the next request starting another.
    meta, rbody = PY_EXEC_LOCK.synchronize do
      handler = py_handler_process or return nil
      stdin, stdout, waiter = handler
      answered = false
      begin
        stdin.write(request, "\n", body)
        stdin.flush
        # (…a handler that never answers let go of after PY_ANSWER_TIMEOUT, its process with it, the next request starting
        # another: the lock it holds would wedge every other request of the process)
        raise EOFError unless stdout.wait_readable(PY_ANSWER_TIMEOUT)
        line  = stdout.gets or raise EOFError
        head  = JSON.parse(line)
        raise EOFError if head['body_len'].to_i.positive? && !stdout.wait_readable(PY_ANSWER_TIMEOUT)
        out   = [head, stdout.read(head['body_len'].to_i) || ''.b]
        answered = true
        out
      rescue StandardError
        return nil
      ensure
        # (…an exchange cut short however — a raise, an exception thrown into the thread, an EventSource reader's cancel
        # — leaves its answer unread, which the next request would take for its own: the process let go of)
        # (…killed, a hung one, and reaped)
        unless answered
          @py_handler = nil
          stdin.close unless stdin.closed?
          stdout.close unless stdout.closed?
          begin
            Process.kill(:KILL, waiter.pid)
          rescue SystemCallError
            nil
          end
          waiter.join(1)
        end
      end
    end
    # (…the handler's header bytes, which its JSON carries Latin-1-decoded, as the bytes they are — what wptserve puts
    # on the wire — in the UTF-8-tagged string a Rack app hands over, valid or not)
    hdrs = combine_headers(Array(meta['headers']).map {|name, value| [name, value.to_s.encode(Encoding::ISO_8859_1).force_encoding(Encoding::UTF_8)] })
    # (…`?pipe=header(…)` on it too, as wptserve runs a response's pipes whatever made it)
    req.GET['pipe'].to_s.scan(/header\(([^)]*)\)/) {|(args)| return [500, {}, []] unless pipe_header(hdrs, args) }
    # A custom HTTP reason phrase (status.py's `status = (code, "text")`): what the response's status line would read,
    # which the driver takes from the request's env (Browser::REASON_PHRASE_ENV).
    req.env[REASON_PHRASE_ENV] ||= meta['status_text'].to_s if meta['status_text']
    # (…the time its `time.sleep`s modeled the server's, as an app's sleep is: before its first byte, and as its body is
    # read)
    responded, streamed = meta['slept'].map(&:to_f)
    # (…one the wire cut short had whole, its time all before its first byte)
    rbody, responded, streamed = Capybara::Simulated::Browser::CutShortBody.new(rbody), responded + streamed, 0 if meta['cut_short']
    if block_given?
      yield responded + streamed
    else
      # (…its interim responses, a Rack app's to hand its server's `rack.early_hints`, each as long after the last as it was)
      slept = 0.0
      meta['interim'].each do |at, fields|
        Capybara::Simulated::SleepHook.slept(at - slept) if at > slept
        slept = at
        env['rack.early_hints']&.call(fields.to_h)
      end
      Capybara::Simulated::SleepHook.slept(responded - slept) if responded > slept
      rbody = SlowBody.new(rbody, streamed, meta['pieces']) if streamed.positive?
    end
    [meta['status'].to_i, hdrs, rbody.is_a?(String) ? [rbody] : rbody]
  rescue StandardError, JSON::ParserError
    nil
  end

  # The reports a test's pages had sent, asked of the handler that takes them (`report.py`): it sleeps until as many as it
  # is asked for are in, `timeout` seconds at most, while the page that asks goes on to have them sent. So an XHR, which a
  # response may come to later (`rack.hijack`), is answered as they are in, or once the page's clock has gone that far on —
  # the handler asked again as each report comes — and any other request with what is in once those on their way are.
  def report_handler(pyfile, req, env)
    unless req.get?
      answer = run_py_handler(pyfile, req, env)
      @reports_taken = @reports_taken.to_i + 1
      return answer
    end
    session.driver.await_reports
    return run_py_handler(pyfile, req, env) unless env['rack.hijack?']

    timeout = req.GET['timeout'].to_f
    drain   = @drain
    over    = drain.ms + timeout * 1000
    io      = env['rack.hijack'].call
    Thread.new do
      taken = nil
      while drain.equal?(@drain)
        late = drain.ms >= over
        if late || taken != @reports_taken
          taken = @reports_taken
          slept = 0
          @reports_read = true
          status, headers, body = run_py_handler(pyfile, req, env) {|s| slept = s } || [500, {}, []]
          @reports_read = false
          break io.write(http_response(status, headers, body.join)) if late || slept < timeout
        end
        sleep 0.002
      end
    rescue SystemCallError, IOError
      nil # (…the page gone, and its request with it)
    ensure
      @reports_read = false
      io.close
    end
    [200, {}, []]
  end
  def http_response(status, headers, body)
    fields = headers.merge('content-length' => body.bytesize, 'connection' => 'close')
    "HTTP/1.1 #{status} \r\n#{fields.map {|name, value| "#{name}: #{value}\r\n" }.join}\r\n".b << body.b
  end

  # Whether `host` is one the tests are served at.
  def served_host?(host)
    ['www.example.com', SUB_HOST, SUB_ALT_HOST].any? {|root| host == root || host.end_with?(".#{root}") }
  end

  # wptserve's `header(name,value[,append])` pipe: a response header set. (…a `\,` in its value a comma, as wptserve's pipe
  # parser unescapes it; a line folded — obs-fold — joined with a space, as an HTTP client reads it; a field appended kept as an Array of its fields)
  # Whether the pipe ran: one whose `append` is no boolean, or with more arguments — a value with a bare comma — raises there, and
  # the response is a 500.
  def pipe_header(headers, args)
    name, value, append, *more = args.split(/(?<!\\),/, -1)
    return false unless more.empty? && value && [nil, 'true', '1', 'false', '0'].include?(append&.downcase)

    name   = name.strip.downcase
    append = %w[true 1].include?(append&.downcase)
    # (…of HTTP whitespace alone: a vertical tab or a form feed reaches the header's parser, header-parsing-failures)
    value = value.gsub(/\\(.)/, '\\1').gsub(/\r?\n[ \t]+/, ' ').gsub(/\A[ \t]+|[ \t]+\z/, '')
    headers[name] = append && headers.key?(name) || name == 'set-cookie' ? Array(headers[name]) + [value] : value
    true
  end

  # Collapse an ordered list of [name, value] response-header pairs into Rack's
  # name→value Hash: names lowercased, each value normalized (leading/trailing HTTP
  # whitespace stripped — NOT \v/\f, which headers-some-are-empty preserves), and a
  # field that appears more than once — and Set-Cookie always — kept as an Array of
  # its fields, Rack 3's multi-value shape, which the driver reads as a browser builds
  # the response header list: the fields combined with ", " (headers.py's repeated
  # X-Custom-Header-Comma, the `.asis` duplicate-header fixtures: getResponseHeader
  # sees "1, 2", not "2"; two empty fields ", "), and a cookie per Set-Cookie field (a
  # cookie's Expires itself holds a comma; setSameSite.py lands four jar entries).
  def combine_headers(pairs)
    Array(pairs).each_with_object({}) do |(name, value), hdrs|
      key = name.to_s.downcase
      # (…a value's bytes, whatever they are in the string's encoding)
      val = value.to_s.b.gsub(/\A[\t\n\r ]+|[\t\n\r ]+\z/, '').force_encoding(value.to_s.encoding)
      hdrs[key] = hdrs.key?(key) || key == 'set-cookie' ? Array(hdrs[key]) + [val] : val
    end
  end

  # Parse a vendored `.asis` ("as is") fixture — a raw HTTP response: a status line,
  # header lines (bare-LF in the corpus, duplicates significant), a blank line, then
  # the body. Served verbatim with NO added Content-Type / Date / Server (the point of
  # .asis), so getAllResponseHeaders reflects exactly the listed fields. Returns a Rack
  # `[status, headers, [body]]`.
  def serve_asis(file, env)
    raw           = File.binread(file)
    head, _, body = raw.partition(/\r?\n\r?\n/)
    lines         = head.split(/\r?\n/)
    status_line   = lines.shift.to_s          # e.g. "HTTP/1.1 280 HELLO"
    # (…one that is no HTTP status line no response at all: a status no response has, -1, which the driver takes for a
    # network error, as a browser does a malformed response — css/cssom's malformed-http-response.asis)
    code          = status_line.match?(%r{\AHTTP/\d}) ? (status_line[/\A\S+\s+(\d{3})/, 1] || '200').to_i : -1
    reason        = status_line[/\A\S+\s+\d{3}\s+(.+)/, 1]
    pairs         = lines.filter_map {|l| n, v = l.split(':', 2); [n, v] unless n.to_s.empty? }
    hdrs          = combine_headers(pairs)
    env[REASON_PHRASE_ENV] ||= reason if reason && !reason.empty?
    [code, hdrs, [body]]
  end

  # The response headers wptserve adds from files beside `file` (handlers.py `load_headers`), `path` the requested URL's
  # path: its directory's `__dir__.headers` and a sibling `<file>.headers` (e.g. Last-Modified for document.lastModified;
  # import-maps/bare's Content-Type for its extensionless modules) — the file's own after its directory's, a name it
  # declares replacing the directory's. A `.sub.headers` one is taken in place of the plain one, its tokens substituted:
  # the CSP tests' policies and Set-Cookie headers, a preload resource's Cache-Control. A generated wrapper (a `.any.js`
  # test's page, its worker script) carries its JS source's, as serve.py's WrapperHandler gives it them.
  def declared_headers(file, path, req)
    ["#{File.dirname(file)}/__dir__", file].each_with_object({}) do |base, resp_headers|
      hdr_file = ["#{base}.sub.headers", "#{base}.headers"].find {|f| File.file?(f) } or next
      text = File.read(hdr_file)
      text = substitute(text, path, req.GET, host: req.host, scheme: req.scheme, headers: req.env, escape: 'none') if hdr_file.end_with?('.sub.headers')

      declared = Hash.new {|fields, name| fields[name] = [] }
      text.each_line do |line|
        name, val = line.split(':', 2)
        declared[name.strip.downcase] << val.strip if name && val
      end
      # (…one declared more than once sent more than once)
      declared.each {|name, values| resp_headers[name] = values.size == 1 ? values.first : values }
    end
  end

  # Emulate wptserve's server-side `{{…}}` substitution for `.sub.` files (the
  # subset our vendored corpus references). `req_path` feeds the `location[...]`
  # tokens. Unknown tokens are left verbatim so a new, unhandled pattern shows
  # up loudly as a literal `{{…}}` in a failing assertion rather than silently
  # mis-substituting to something plausible.
  # wptserve's non-ASCII subdomains (its config's `subdomains`), as its substitution writes them: IDNA A-labels.
  SUB_IDN_LABELS = {'élève' => 'xn--lve-6lad', '天気の良い日' => 'xn--n8j6ds53lwwkrqhv28a'}.freeze
  # …each label of a subdomain (`www.élève`, wptserve's two-label product too) written so.
  def idn_labels(subdomain) = subdomain.split('.').map {|label| SUB_IDN_LABELS.fetch(label, label) }.join('.')

  # The escape type of a substitution (wptserve handlers.py `wrap_pipeline`, pipes.py `sub`): the first `sub` of the
  # pipeline's — a `.sub.` file's own, which wptserve puts ahead of the query's, `html` for a markup file and `none` for
  # any other; else the query's first `sub(…)`, `html` where it says none (`?pipe=sub`), whatever the file is.
  MARKUP_EXTENSIONS = %w[.html .htm .xht .xhtml .xml .svg].freeze
  def substitution_escape(req_path, query)
    if File.basename(req_path.to_s).include?('.sub.')
      MARKUP_EXTENSIONS.include?(File.extname(req_path.to_s)) ? 'html' : 'none'
    else
      sub = query['pipe'].to_s.split('|').map(&:strip).find {|fn| fn.match?(/\Asub(\(|\z)/) }
      arg = sub.to_s[/\Asub\(\s*(\w*)\s*\)/, 1].to_s
      arg.empty? ? 'html' : arg
    end
  end

  # (…`headers` the request's Rack env, whose headers `{{headers[name]}}` names; `escape` the escape type where it is not
  # the requested file's own — `none` for the headers a `.sub.headers` file declares)
  def substitute(body, req_path, query = {}, host: nil, scheme: 'http', headers: {}, escape: substitution_escape(req_path, query))
    # The `{{host}}` / `{{ports}}` / `{{domains}}` / `{{location}}` tokens resolve to the
    # ORIGIN OF THE DOCUMENT fetching this `.sub.` resource — get-host-info.sub.js builds
    # HTTP_ORIGIN from them and a test compares it to its own document origin. So derive
    # them from the requesting Host, not a fixed constant: a `.sub.` test visited at the
    # canonical web-platform.test:8000 keeps that origin (unchanged), while a plain test
    # at www.example.com that pulls in get-host-info.sub.js gets www.example.com origins
    # (so its "same-origin" request is actually same-origin, and HTTP_REMOTE_ORIGIN —
    # `www1.` + host — is genuinely cross-origin). The canonical wptserve host family
    # (web-platform.test / not-web-platform.test) runs on :8000/:8443; every other host
    # (www.example.com) uses the default 80/443 (elided), matching its port-less origin.
    host         = SUB_HOST if host.to_s.empty?
    sub_family   = host == SUB_HOST || host == SUB_ALT_HOST || host.end_with?(".#{SUB_HOST}", ".#{SUB_ALT_HOST}")
    http_port    = sub_family ? SUB_HTTP_PORT   : '80'
    https_port   = sub_family ? SUB_HTTPS_PORT  : '443'
    http_port2   = sub_family ? SUB_HTTP_PORT2  : '81'
    https_port2  = sub_family ? SUB_HTTPS_PORT2 : '444'
    # (…the request's own port, either of a scheme's two)
    cur_port     = headers['SERVER_PORT'] || (scheme == 'https' ? https_port : http_port)
    # `location[…]` tokens reflect the REQUEST's own location (real wptserve reads the
    # Host header), so they keep the requesting host even when `{{host}}` below is
    # canonicalized to the family root.
    loc_host     = cur_port == (scheme == 'https' ? '443' : '80') ? host : "#{host}:#{cur_port}"
    # Real wptserve substitutes `{{host}}` with the CONFIG host (browser_host), never a
    # request subdomain: get-host-info.sub.js fetched FROM www1.web-platform.test must
    # still report ORIGINAL_HOST = web-platform.test — it derives REMOTE_HOST as
    # 'www1.' + host, so a www1 substitution doubles the prefix and flips every origin
    # comparison (navigation-redirect's other-origin helper then drops the top window's
    # messages on its origin filter) — nor the alt domain, whose pages' `{{host}}` is the
    # config host too (cookie-helper.sub.js on not-web-platform.test must still name
    # web-platform.test its SECURE_ORIGIN). The default origin's hosts are a family of their own, its root www.example.com for
    # its subdomains and its alt host.
    host = if sub_family
      SUB_HOST
    elsif host.end_with?(".#{DEFAULT_HOST}", DEFAULT_ALT_HOST)
      DEFAULT_HOST
    else
      host
    end
    # (…`hosts[alt]` another SITE, as wptserve's alt domain is: `not-` before the host's registrable domain — the last
    # two labels, realm_location.rs `site` — so a NOTSAMESITE origin is cross-site to the page, not a subdomain of it)
    alt_host = "not-#{host.split('.').last(2).join('.')}"
    escape = escape == 'html' ? CGI.method(:escapeHTML) : :itself.to_proc
    # File.binread gives ASCII-8BIT; splicing the UTF-8 replacement strings below
    # would raise Encoding::CompatibilityError the moment the body carries any
    # non-ASCII byte. `.sub.` templates are UTF-8 source, so reinterpret as such.
    # (…`{{$name:expr}}` writes what `expr` gives and keeps it as `name`, for a later `{{$name}}` of the same file to write
    # again — wptserve pipes.py `template`'s variables, one table per substituted file: a `.sub.headers` Set-Cookie and
    # the CSP report URL beside it naming one id)
    variables = {}
    body.dup.force_encoding('UTF-8').gsub(/\{\{(?:\$(\w+)(?::([^}]+))?|([^}$][^}]*))\}\}/) do |whole|
      var, var_expr, expr = Regexp.last_match.captures
      next variables.fetch(var, whole) if var && !var_expr

      value = case var_expr || expr
      when 'host'                      then host
      when 'ports[http][0]'            then http_port
      when 'ports[http][1]'            then http_port2
      when /\Aports\[http\]\[\d+\]\z/  then http_port
      when 'ports[https][0]'           then https_port
      when 'ports[https][1]'           then https_port2
      when /\Aports\[https\]\[\d+\]\z/ then https_port
      # The WS ports are the SAME for every host (real wptserve runs ws on 8880 / wss on 8881
      # regardless of origin), and deliberately NON-default so `WebSocket#url` keeps the port in
      # its serialization (ws://host:80/ would elide the 80 and the url tests compare the literal).
      when /\Aports\[ws\]\[\d+\]\z/    then SUB_WS_PORT
      when /\Aports\[wss\]\[\d+\]\z/   then SUB_WSS_PORT
      # HTTP/2 has no separate in-process port; the `?wpt_flags=h2` websocket variant only
      # needs a valid wss port to route to the same WS server (scheme/port ignored on dispatch).
      when /\Aports\[h2\]\[\d+\]\z/    then SUB_WSS_PORT
      when 'location[scheme]'          then scheme
      when 'location[server]'          then "#{scheme}://#{loc_host}"
      when 'location[host]'            then loc_host
      when 'location[port]'            then cur_port
      when 'location[path]'            then req_path
      when /\Adomains\[([^\]]*)\]\z/      then (m = Regexp.last_match(1)).empty? ? host : "#{idn_labels(m)}.#{host}"
      when /\Ahosts\[alt\]\[([^\]]*)\]\z/ then (m = Regexp.last_match(1)).empty? ? alt_host : "#{idn_labels(m)}.#{alt_host}"
      when /\Ahosts\[\]\[([^\]]*)\]\z/    then (m = Regexp.last_match(1)).empty? ? host : "#{idn_labels(m)}.#{host}"
      # `{{GET[name]}}` → the value of the `name` query parameter (wptserve's
      # request-substitution). Absent params substitute to the empty string, which
      # the form-action tests rely on (`?action=` → an empty action attribute).
      # (A repeated param resolves to Rack's last value; wptserve takes the first.
      # No vendored `.sub.` template references a repeated GET parameter.)
      # (…escaped as the pipeline's escape type asks, `substitution_escape`: a quote in an attribute value the template
      # puts it in stays in it, meta refresh parsing.html's `content="{{GET[input]}}"`, where an es-module.sub.js
      # `import` keeps its URL's `&`)
      when /\AGET\[([^\]]+)\]\z/        then escape.(query[Regexp.last_match(1)].to_s)
      # …`{{headers[name]}}` the request's own header (empty for none) and `{{uuid()}}` a fresh UUID each time it is
      # written, as wptserve's are (fetch/metadata keys each subtest's recorded headers by one)
      when /\Aheaders\[([^\]]+)\]\z/    then escape.(headers["HTTP_#{Regexp.last_match(1).upcase.tr('-', '_')}"].to_s)
      # …or, `{{header_or_default(name, default)}}`, the default written there for none
      when /\Aheader_or_default\(\s*([^,\s]+)\s*,\s*(.*?)\s*\)\z/
        escape.(headers["HTTP_#{Regexp.last_match(1).upcase.tr('-', '_')}"] || Regexp.last_match(2))
      when 'uuid()'                    then SecureRandom.uuid
      # …and `{{fs_path(file)}}` where the file, from the test's directory, is on the disk
      when /\Afs_path\(([^)]+)\)\z/     then File.expand_path(Regexp.last_match(1), File.join(ROOT, File.dirname(req_path)))
      end
      next whole unless value

      variables[var] = value if var
      value
    end
  end

  # ── In-process WebSocket server (RFC6455) ───────────────────────────────
  #
  # The websockets/ WPT suite connects to `ws://{{host}}:{{ports[ws][0]}}/<handler>` — paths
  # wptserve maps to `handlers/<handler>_wsh.py` pywebsocket scripts. There's no Python WS
  # server here, so the Rack app answers the upgrade itself: it completes the RFC6455 server
  # handshake on the hijacked socket, then runs a native handler on a background thread — the
  # pywebsocket fixtures re-expressed in Ruby, the same way `dispatcher.py` / `encoding.py`
  # are emulated in `app`. The browser's WebSocket client (Browser#ws_open) already speaks the
  # client half over this same in-process socketpair; the server writes UNmasked frames and
  # reads the client's masked ones (RFC6455 §5.3).
  WS_ACCEPT_GUID = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'

  # One server-side WebSocket connection over the hijacked io: message reassembly + framing.
  class WsConn
    def initialize(io)
      @io = io
    end

    # Next application message, reassembling continuation frames and answering ping inline:
    # `[:text, String]`, `[:binary, bytes]`, `[:close, code_or_nil, reason]`, or nil at EOF.
    def receive
      data   = +''.b
      msg_op = nil
      loop do
        frame = read_frame or return nil
        fin, opcode, payload = frame
        case opcode
        when 0x8
          code   = payload.bytesize >= 2 ? payload.byteslice(0, 2).unpack1('n') : nil
          reason = payload.bytesize > 2 ? payload.byteslice(2..).force_encoding('UTF-8') : ''
          return [:close, code, reason]
        when 0x9 then write_frame(0xA, payload); next   # ping → pong
        when 0xA then next                              # pong → ignore
        when 0x0 then data << payload                   # continuation
        else          msg_op = opcode; data << payload  # 0x1 text / 0x2 binary
        end
        next unless fin

        return msg_op == 0x2 ? [:binary, data] : [:text, data.force_encoding('UTF-8')]
      end
    end

    def send_text(str)   = write_frame(0x1, str.to_s.dup.force_encoding('UTF-8').b)
    def send_binary(b)   = write_frame(0x2, b.to_s.b)
    def send_ping(b = '') = write_frame(0x9, b.to_s.b)
    # Write bytes to the socket WITHOUT framing them — echo_raw injects the client's payload as raw
    # frame bytes to exercise the client's frame parser.
    def write_raw(bytes) = @io.write(bytes.to_s.b)

    # Close handshake: an omitted code sends a bodyless close (RFC6455 §5.5.1).
    def send_close(code = 1000, reason = '')
      payload = code ? [code.to_i].pack('n') + reason.to_s.dup.force_encoding('UTF-8').b : ''.b
      write_frame(0x8, payload)
    end

    private

    def read_frame
      hdr = read_n(2) or return nil
      b0, b1 = hdr.bytes
      fin    = (b0 & 0x80) != 0
      opcode = b0 & 0x0f
      masked = (b1 & 0x80) != 0
      len    = b1 & 0x7f
      if    len == 126 then len = (read_n(2) or return nil).unpack1('n')
      elsif len == 127 then len = (read_n(8) or return nil).unpack1('Q>')
      end
      mask = masked ? (read_n(4) or return nil) : nil
      payload = len.zero? ? ''.b : (read_n(len) or return nil)
      payload = xor(payload, mask) if mask   # client frames are masked; unmask
      [fin, opcode, payload]
    end

    def write_frame(opcode, payload)
      payload = payload.to_s.b
      len     = payload.bytesize
      out     = [0x80 | opcode].pack('C')                       # FIN + opcode; server never masks
      if    len < 126     then out << [len].pack('C')
      elsif len < 65_536  then out << [126, len].pack('Cn')
      else                     out << [127, len].pack('CQ>')
      end
      out << payload
      @io.write(out)
    end

    def read_n(n)
      buf = @io.read(n)
      buf if buf && buf.bytesize == n
    end

    def xor(payload, key)
      kb = key.bytes
      payload.bytes.each_with_index.map {|byte, i| byte ^ kb[i & 3] }.pack('C*')
    end
  end

  # echo_wsh.py — mirror each message back (text→text, binary→binary); on the "Goodbye" text,
  # echo it then start the closing handshake; on a client close, echo its code + reason.
  WS_ECHO = lambda do |conn, _ctx|
    loop do
      msg = conn.receive or break
      case msg[0]
      when :text
        conn.send_text(msg[1])
        if msg[1] == 'Goodbye'
          conn.send_close(1000)
          break
        end
      when :binary then conn.send_binary(msg[1])
      when :close  then conn.send_close(msg[1], msg[2]); break
      end
    end
  end

  # echo_exit_wsh.py / echo_close_data_wsh.py — drain WITHOUT echoing; on "Goodbye" (or the
  # client's close) start the closing handshake, echoing a client-sent code + reason.
  WS_DRAIN_EXIT = lambda do |conn, _ctx|
    loop do
      msg = conn.receive or break
      if    msg[0] == :close                       then conn.send_close(msg[1], msg[2]); break
      elsif msg[0] == :text && msg[1] == 'Goodbye' then conn.send_close(1000); break
      end
    end
  end

  # `handlers/<name>_wsh.py` re-expressed natively. Each entry: `protocol` picks the subprotocol
  # to send back (from the client's `ctx`; nil = none), `run` services the connection given
  # `(WsConn, ctx)`. `ctx` = { requested: [subprotocols], raw_protocol: header, query: raw
  # string, origin: }. Unknown paths fall back to `echo`.
  WS_HANDLERS = {
    'echo'            => {protocol: ->(c) { c[:requested].include?('echo') ? 'echo' : nil }, run: WS_ECHO},
    'echo_exit'       => {run: WS_DRAIN_EXIT},
    'echo_close_data' => {run: WS_DRAIN_EXIT},
    # echo-query_wsh.py — send the raw query string once on open, then close. (`_v13` is the same
    # handler under a pywebsocket protocol-version marker.)
    'echo-query'      => {run: ->(conn, c) { conn.send_text(c[:query]); conn.send_close(1000) }},
    'echo-query_v13'  => {run: ->(conn, c) { conn.send_text(c[:query]); conn.send_close(1000) }},
    # empty-message_wsh.py — the first message must be empty; report pass/fail, then close.
    'empty-message'   => {run: ->(conn, _c) { m = conn.receive; conn.send_text(m && m[0] == :text && m[1] == '' ? 'pass' : 'fail'); conn.send_close(1000) }},
    # protocol_wsh.py — accept the client's requested-protocol header verbatim and send it back.
    'protocol'        => {protocol: ->(c) { c[:raw_protocol].empty? ? nil : c[:raw_protocol] },
                          run: ->(conn, c) { conn.send_text(c[:raw_protocol]); conn.send_close(1000) }},
    # protocol_array_wsh.py — accept the FIRST requested subprotocol and send it back.
    'protocol_array'  => {protocol: ->(c) { c[:requested].first },
                          run: ->(conn, c) { conn.send_text(c[:requested].first.to_s); conn.send_close(1000) }},
    # handshake_protocol_wsh.py — always select `foobar` (the client rejects it unless it offered
    # exactly that); handshake_no_protocol selects none. Both then close immediately (transfer=pass).
    'handshake_protocol'    => {protocol: ->(_c) { 'foobar' }, run: ->(conn, _c) { conn.send_close(1000) }},
    'handshake_no_protocol' => {protocol: ->(_c) { nil },      run: ->(conn, _c) { conn.send_close(1000) }},
    # origin_wsh.py — accept, then send back the request's Origin (the document origin the server saw).
    'origin'          => {run: ->(conn, c) { conn.send_text(c[:origin]); conn.send_close(1000) }},
    # referrer_wsh.py — send back the handshake's Referer header (none, as Fetch makes it: its referrer is `no-referrer`).
    'referrer'        => {run: ->(conn, c) { conn.send_text(c[:referer] || 'MISSING AS PER FETCH') }},
    # echo-cookie_wsh.py — send back the handshake's Cookie header (or "(none)").
    'echo-cookie'     => {run: ->(conn, c) { conn.send_text(c[:cookie] || '(none)'); conn.send_close(1000) }},
    # set-cookie_wsh.py — set a cookie via a handshake-response header, then keep the connection
    # open until the client closes. (The HttpOnly variant, set-cookie_http, is deliberately NOT
    # handled here: modelling HttpOnly means hiding the cookie from document.cookie while still
    # sending it on requests — a core cookie-jar change with app-suite blast radius. Until that
    # lands, set-cookie_http falls back to echo so it doesn't leak an HttpOnly cookie into
    # document.cookie; cookies/005 stays allowlisted.)
    'set-cookie'      => {extra_headers: ->(c) { ["Set-Cookie: ws_test_#{c[:query]}=test; Path=/"] }, run: WS_DRAIN_EXIT},
    # echo_raw_wsh.py — write each received message's payload back as RAW bytes (unframed), so the
    # payload IS interpreted as frames by the client; stop on the "exit" message.
    'echo_raw'        => {run: lambda do |conn, _c|
      loop do
        msg = conn.receive or break
        break if msg[0] == :close || msg[1] == 'exit' || msg[1] == 'exit'.b
        conn.write_raw(msg[1])
      end
    end},
    # simple_handshake_wsh.py — accept, then immediately do a clean close with code 1001 / "PASS".
    'simple_handshake' => {run: ->(conn, _c) { conn.send_close(1001, 'PASS') }},
    # invalid_wsh.py — write a non-101 garbage response so the opening handshake fails.
    'invalid'         => {raw_handshake: ->(io, _accept, _c) { io.write("FOO BAR BAZ\r\n\r\n") }},
    # wrong_accept_key_wsh.py — a 101 with a bogus Sec-WebSocket-Accept: the client must reject it.
    'wrong_accept_key' => {raw_handshake: lambda do |io, _accept, _c|
      io.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" \
               "Sec-WebSocket-Accept: thisisawrongacceptkey\r\n\r\n")
    end},
  }.freeze

  def websocket_upgrade?(env)
    env['HTTP_UPGRADE'].to_s.downcase == 'websocket' && env['rack.hijack?']
  end

  # Resolve a `/<name>` path to its handler. A path with NO `handlers/<name>_wsh.py` file fails the
  # opening handshake (nil), the way wptserve 404s an unmapped ws path (opening-handshake/006's
  # /invalid1..3). A real handler we haven't re-expressed natively yet falls back to echo so the
  # handshake at least completes (its own test stays allowlisted until the handler lands).
  def ws_handler_for(name)
    return WS_HANDLERS[name] if WS_HANDLERS.key?(name)
    return WS_HANDLERS['echo'] if File.exist?(File.join(ROOT, 'websockets', 'handlers', "#{name}_wsh.py"))

    nil
  end

  # Answer a WS upgrade on the hijacked socket, then service frames on a background thread.
  # Returns a Rack triple (ignored — the connection is hijacked).
  def websocket_serve(env)
    io      = env['rack.hijack'].call
    accept  = Digest::SHA1.base64digest(env['HTTP_SEC_WEBSOCKET_KEY'].to_s + WS_ACCEPT_GUID)
    raw     = env['HTTP_SEC_WEBSOCKET_PROTOCOL'].to_s
    ctx     = {
      requested:    raw.split(',').map(&:strip).reject(&:empty?),
      raw_protocol: raw,
      query:        env['QUERY_STRING'].to_s,
      origin:       env['HTTP_ORIGIN'].to_s,
      cookie:       env['HTTP_COOKIE'],
      referer:      env['HTTP_REFERER'],
    }
    name    = env['PATH_INFO'].to_s.sub(%r{\A/}, '').sub(%r{\Ahandlers/}, '').sub(/_wsh\.py\z/, '')
    handler = ws_handler_for(name)
    if handler.nil?
      io.close rescue nil                                       # unmapped path → fail the handshake
      return [101, {}, []]
    end
    if handler[:raw_handshake]
      handler[:raw_handshake].call(io, accept, ctx)             # handler writes its own (maybe bad) response
    else
      chosen = handler[:protocol]&.call(ctx)
      resp = +"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
      resp << "Sec-WebSocket-Accept: #{accept}\r\n"
      resp << "Sec-WebSocket-Protocol: #{chosen}\r\n" if chosen && !chosen.empty?
      Array(handler[:extra_headers]&.call(ctx)).each {|h| resp << "#{h}\r\n" }
      resp << "\r\n"
      io.write(resp)
    end
    unless handler[:run]
      io.close rescue nil                                       # no data phase (e.g. a rejected handshake)
      return [101, {}, []]
    end
    Thread.new do
      Thread.current.report_on_exception = false
      handler[:run].call(WsConn.new(io), ctx)
    rescue StandardError
      # connection dropped mid-frame — nothing to recover, just tear down
    ensure
      io.close rescue nil
    end
    [101, {}, []]
  end

  # What wptserve does with a handler that raises: a 500 for the test to read, and no error of the session's.
  class HandlerErrors
    def initialize(app) = @app = app

    def call(env)
      @app.call(env)
    rescue StandardError => e
      [500, {'content-type' => 'text/plain'}, ["#{e.class}: #{e.message}"]]
    end
  end

  # wptserve's HTTP ports speak no TLS, nor its HTTPS ones anything else: a request of the other scheme there — a mixed
  # content image's, upgraded — ends in a network error (a status no response has: `serve_asis`).
  class OneSchemePerPort
    HTTP_PORTS  = [SUB_HTTP_PORT, SUB_HTTP_PORT2].freeze
    HTTPS_PORTS = [SUB_HTTPS_PORT, SUB_HTTPS_PORT2].freeze

    def initialize(app) = @app = app

    def call(env)
      other = env['rack.url_scheme'] == 'https' ? HTTP_PORTS : HTTPS_PORTS
      return [-1, {}, []] if other.include?(env['SERVER_PORT'].to_s)

      @app.call(env)
    end
  end

  # wptserve serves a `.h2.` test over HTTP/2, and so what the test fetches from it: a response with no reason phrase
  # (RFC 9113 §8.3.1), whatever its handler gave. The driver's transport is the app's own, one of no HTTP version, so the
  # server says so — its status line's reason phrase the empty one (Browser::REASON_PHRASE_ENV), before any handler
  # may give its own — for a test that is one, and for the requests it makes (its own Referer, a worker variant's
  # script's).
  class NoReasonOverH2
    def initialize(app) = @app = app

    def call(env)
      env[REASON_PHRASE_ENV] = '' if "#{env['PATH_INFO']} #{env['HTTP_REFERER']}".include?('.h2.')
      @app.call(env)
    end
  end

  def app
    @app ||= Rack::Builder.new {
      use HandlerErrors
      use OneSchemePerPort
      use NoReasonOverH2
      run lambda {|env|
        req  = Rack::Request.new(env)
        path = req.path_info
        # WebSocket upgrade → the in-process RFC6455 server (see WsConn / WS_HANDLERS). The
        # websockets/ suite's `.sub.js` builds `ws://{{host}}:{{ports[ws][0]}}/echo`; the app
        # completes the handshake and services frames on the hijacked socket.
        if WptRunner.websocket_upgrade?(env)
          next WptRunner.websocket_serve(env)
        end
        # `encoding.py?label=X` — WPT's charset CGI. We don't run Python; emulate
        # its one behaviour (echo the label into a `<meta charset>`), which is
        # all the characterSet-normalization tests need. No byte decoding (the
        # body is ASCII).
        if path.end_with?('/encoding.py')
          label = req.params['label'].to_s.gsub('&', '&amp;').gsub('"', '&quot;').gsub('<', '&lt;')
          next [200, {'content-type' => 'text/html'}, [%{<!doctype html><meta charset="#{label}">}]]
        end
        # `dispatcher.py` — WPT's cross-context message bus (see DISPATCHER_STASH).
        # POST appends the body to the uuid queue and returns "done"; GET pops the
        # front (or "not ready" when empty); `show-headers` pushes the request
        # headers as JSON; OPTIONS is the CORS preflight. uuid + flags come from the
        # query string (`req.GET`), so reading them never consumes the POST body.
        if path.end_with?('/dispatcher/dispatcher.py')
          gq   = req.GET
          cors = {
            'access-control-allow-credentials' => 'true',
            'access-control-allow-methods'     => 'OPTIONS, GET, POST',
            'access-control-allow-headers'     => 'Content-Type',
            'access-control-allow-origin'      => (env['HTTP_ORIGIN'] || '*'),
            'cache-control'                    => (gq.key?('cacheable') ? 'max-age=31536000' : 'no-cache, no-store, must-revalidate'),
            'content-type'                     => 'text/plain'
          }
          next [200, cors, ['']] if req.request_method == 'OPTIONS'
          uuid = gq['uuid'].to_s
          ret  = WptRunner::DISPATCHER_LOCK.synchronize do
            queue = WptRunner::DISPATCHER_STASH[uuid]
            if gq.key?('show-headers')
              hdrs = env.select {|k, _| k.start_with?('HTTP_') }
                        .transform_keys {|k| k.sub(/\AHTTP_/, '').downcase.tr('_', '-') }
              queue.push(JSON.generate(hdrs))
              ''
            elsif req.request_method == 'POST'
              input = env['rack.input']
              body  = input ? input.read.to_s : ''
              input.rewind if input.respond_to?(:rewind)
              queue.push(body)
              'done'
            else
              queue.empty? ? 'not ready' : queue.shift
            end
          end
          next [200, cors, [ret]]
        end
        # (redirect.py is no longer special-cased: the real WPT handler runs through
        # the generic .py shim below — it reads the `code`/`location`/`delay`/followed
        # params the old fast-path's `status`-only stub got wrong, e.g. xhr
        # send-redirect's non-followed 300/304/305/306 cases.)
        # `percent-encoding.py` — WPT's URL query/fragment encoder CGI. It
        # base64-decodes the `value` param (UTF-8), emits each code point as a
        # numeric character reference inside `<a href="…?REFS#REFS">`, and serves
        # it as `text/html;charset=<encoding>`. The HTML parser turns the refs back
        # into code points; the driver's URL parser then percent-encodes the query
        # per the document charset (UTF-8 here) and the fragment always as UTF-8.
        if path.end_with?('/percent-encoding.py')
          value    = req.params['value'].to_s.tr(' ', '+')   # undo Rack's +→space
          encoding = req.params['encoding'].to_s
          decoded  = begin
            value.unpack1('m0').force_encoding('UTF-8')
          rescue ArgumentError
            ''
          end
          refs = decoded.each_codepoint.map {|cp| format('&#x%X;', cp) }.join
          # Match percent-encoding.py byte-for-byte: it unconditionally emits
          # `text/html;charset=<encoding>` (the encoding param is always present).
          next [200, {'content-type' => "text/html;charset=#{encoding}"}, [%{<!doctype html>\n<a href="https://doesnotmatter.invalid/?#{refs}##{refs}">test</a>\n}]]
        end
        # `contenttype_setter.py` — WPT's Content-Type CGI (Document-contentType
        # tests). Emulate its behaviour: set Content-Type from type/subtype, with
        # an optional `mime` <meta http-equiv> in the body (a non-authoritative
        # override the response header is meant to win over) and a removeContentType
        # escape. No Python; the driver's contentType reflection is what's tested.
        if path.end_with?('/contenttype_setter.py')
          headers = {'content-type' => 'text/html'}
          type = req.params['type']; subtype = req.params['subtype']
          headers['content-type'] = "#{type}/#{subtype}" if type && subtype
          headers.delete('content-type') if req.params['removeContentType']
          body = String.new('<head>')
          body << %{<meta http-equiv="Content-Type" content="#{req.params['mime']}; charset=utf-8"/>} if req.params['mime']
          body << '</head>'
          next [200, headers, [body]]
        end
        # `form-submission.py` — WPT's form-submission entity-body validator: it
        # checks the POSTed body matches the expected encoding for the enctype and
        # echoes "OK"/"FAIL". We don't run Python; emulate its logic (the
        # submit-entity-body tests POST here from a form inside an iframe and read
        # back "OK"). Content-Type is compared EXACTLY (no charset), matching what
        # the driver sends per enctype.
        if path.end_with?('/form-submission.py')
          qparams = Rack::Utils.parse_query(req.query_string)
          input   = env['rack.input']
          raw     = input ? input.read.to_s : ''
          input.rewind if input.respond_to?(:rewind)
          ctype   = (env['CONTENT_TYPE'] || '').to_s
          ok =
            if qparams['query'] == '1'
              case ctype
              when 'application/x-www-form-urlencoded' then raw == 'foo=bara'
              when 'text/plain'                        then raw == "qux=baz\r\n"
              else
                # multipart/form-data: the first `foo` field must be `bar`.
                boundary = ctype[/boundary=("?)([^";]+)\1/, 2]
                val = nil
                if boundary
                  raw.split("--#{boundary}").each do |part|
                    next unless part =~ /name="foo"/
                    _hdrs, _, body = part.partition("\r\n\r\n")
                    (val = body.sub(/\r\n\z/, '')) && break unless body.empty?
                  end
                end
                val == 'bar'
              end
            elsif qparams.key?('expected_body')
              raw == qparams['expected_body'].to_s
            else
              false
            end
          next [200, {'content-type' => 'text/plain'}, [ok ? 'OK' : 'FAIL']]
        end
        # `echo-content.py` — WPT's request-body echo CGI (the FileAPI
        # send-file-formdata tests POST a multipart body here and assert on the
        # echoed bytes). Emulate it: return the raw request body verbatim as
        # text/plain so the test can compare the serialized multipart structure.
        if path.end_with?('/echo-content.py')
          body = req.body ? req.body.read.to_s : ''
          next [200, {'content-type' => 'text/plain'}, [body]]
        end
        # `echo-content-escaped.py` — like echo-content.py but escapes control /
        # non-ASCII bytes as `\xNN` and doubles backslashes (so a form-target-frame
        # navigation isn't sniffed as a download), restoring CRLF. The FileAPI
        # send-file-form (form-submission) tests read it back from an iframe.
        if path.end_with?('/echo-content-escaped.py')
          raw = (req.body ? req.body.read.to_s : '').b
          out = raw.bytes.map {|byte|
            if byte <= 0x1F || byte >= 0x7F then format('\\x%02x', byte)
            elsif byte == 0x5C              then '\\\\'
            else byte.chr
            end
          }.join.gsub('\\x0d\\x0a', "\r\n")
          next [200, {'content-type' => 'text/plain; charset=UTF-8'}, [out]]
        end
        # `.any.js` / `.window.js` multi-global tests ship only the JS source; WPT
        # generates the per-global HTML wrapper at serve time. Synthesize the
        # window-variant wrapper (`X.any.html` ← `X.any.js`) on request: testharness
        # + report + each `// META: script=` dep + the test source.
        if (m = path.match(%r{\A(/.+\.(?:any|window))\.html\z})) && File.file?(js = File.expand_path(File.join(WptRunner::ROOT, "#{m[1]}.js")))
          next [200, {'content-type' => 'text/html', **WptRunner.declared_headers(js, path, req)}, [WptRunner.any_js_wrapper("#{m[1].sub(%r{\A/}, '')}.js")]]
        end
        # …and a worker variant's: its page, the worker script it runs, and the GLOBAL probe a module worker imports.
        if (m = path.match(%r{\A(/.+\.any)\.(worker|serviceworker|serviceworker-module)\.html\z})) && File.file?(js = File.expand_path(File.join(WptRunner::ROOT, "#{m[1]}.js")))
          global = m[2] == 'worker' ? 'dedicatedworker' : m[2]
          next [200, {'content-type' => 'text/html', **WptRunner.declared_headers(js, path, req)}, [WptRunner.any_js_worker_page("#{m[1].sub(%r{\A/}, '')}.js", global)]]
        end
        # …and a `.worker.js` test's page, which runs the test file itself in a dedicated worker.
        if (m = path.match(%r{\A(/.+\.worker)\.html\z})) && !m[1].end_with?('.any.worker') && File.file?(js = File.expand_path(File.join(WptRunner::ROOT, "#{m[1]}.js")))
          next [200, {'content-type' => 'text/html', **WptRunner.declared_headers(js, path, req)}, [WptRunner.worker_js_page("#{m[1].sub(%r{\A/}, '')}.js")]]
        end
        if (m = path.match(%r{\A(/.+\.any)\.worker(-module)?\.js\z})) && File.file?(js = File.expand_path(File.join(WptRunner::ROOT, "#{m[1]}.js")))
          next [200, {'content-type' => 'text/javascript', **WptRunner.declared_headers(js, path, req)}, [WptRunner.any_js_worker_script("#{m[1].sub(%r{\A/}, '')}.js", as_module: !m[2].nil?)]]
        end
        if path == WptRunner::WORKER_GLOBAL_PROBE
          next [200, {'content-type' => 'text/javascript'}, [WptRunner.global_probe(false)]]
        end
        if path.end_with?('/infinite-slow-response.py')
          next [200, {'content-type' => 'text/plain'}, WptRunner::EndlessBody.new(req.GET['stateKey'] && WptRunner.stash_file("#{File.dirname(path)}/", req.GET['stateKey']))]
        end
        # Any other vendored `.py` handler: run it under the minimal wptserve shim
        # (script/wpt_py_handler.py) via python3 instead of serving its source as
        # text. The hardcoded fast-paths above stay (proven + no subprocess); this
        # covers the long tail (echo / set-headers / return-(headers, body)).
        if path.end_with?('.py')
          pyfile = File.expand_path(File.join(WptRunner::ROOT, path))
          if pyfile.start_with?(WptRunner::ROOT + '/') && File.file?(pyfile)
            resp = path.end_with?('/reporting/resources/report.py') ? WptRunner.report_handler(pyfile, req, env) : WptRunner.run_py_handler(pyfile, req, env)
            next resp if resp
          end
        end
        # (…its path percent-decoded, as wptserve's file lookup unquotes it: meta refresh's `support/url foo`)
        file = File.expand_path(File.join(WptRunner::ROOT, Rack::Utils.unescape_path(path)))
        # wptserve answers a directory request (e.g. GET `/`) with a 200 HTML listing;
        # Document.currentScript's xhr-test gates on status === 200, and responsetype's
        # DONE cases assert the body is non-empty — so serve a minimal non-empty listing. (…of its own hosts: one no
        # server has, `https://example.test/`, is no listing for a <script> to choke on)
        if WptRunner.served_host?(req.host) && (file == WptRunner::ROOT || file.start_with?(WptRunner::ROOT + '/')) && File.directory?(file)
          next [200, {'content-type' => 'text/html'}, ["<!doctype html>\n<title>Directory listing</title>\n"]]
        end
        unless file.start_with?(WptRunner::ROOT + '/') && File.file?(file)
          next [404, {'content-type' => 'text/plain'}, ['not found']]
        end

        # `.asis` files are raw HTTP responses, served verbatim (status line + the
        # listed headers, no Content-Type added) — the getAllResponseHeaders fixtures.
        next WptRunner.serve_asis(file, env) if path.end_with?('.asis')

        ct   = WptRunner::CONTENT_TYPES.fetch(File.extname(path).downcase, 'text/plain')
        body = File.binread(file)
        # (…a `.sub.` file's tokens substituted, as a file a `pipe=sub` asks it of is: eventsource accept.event_stream)
        sub  = File.basename(path).include?('.sub.') || req.GET['pipe'].to_s.split('|').any? {|fn| fn.strip.match?(/\Asub(\(|\z)/) }
        body = WptRunner.substitute(body, path, req.GET, host: req.host, scheme: req.scheme, headers: req.env) if sub
        resp_headers = {'content-type' => ct, **WptRunner.declared_headers(file, path, req)}
        # wptserve `?pipe=` response transforms: support the ones the corpus uses on a static
        # file — `header(name,value[,append])` (set a response header; the CORS tests inject
        # Access-Control-Allow-Origin this way), `status(code)`, and `trickle(...)`'s `d<seconds>`
        # delay components (the server's sleep, as an app's — an async XHR's response comes in that far
        # later: abort-after-timeout uses `trickle(d1)`; the chunk-size streaming components aren't modeled) — and `gzip`, the body
        # compressed. slice is ignored. Pipe functions are `|`-separated but a plain `header(a,b)header(c,d)` run also
        # occurs, so scan every `fn(args)`.
        status_code = 200
        req.GET['pipe'].to_s.scan(/(\w+)\(([^)]*)\)/) do |fn, args|
          case fn
          when 'trickle'
            delay = args.split(':').sum {|c| c =~ /\Ad([\d.]+)\z/ ? $1.to_f : 0.0 }
            Capybara::Simulated::SleepHook.slept(delay) if delay.positive?
          when 'header'
            return [500, {}, []] unless WptRunner.pipe_header(resp_headers, args)
          when 'status' then status_code = args.to_i if args.to_i.positive?
          end
        end
        if req.GET['pipe'].to_s.split('|').include?('gzip')
          body = Zlib.gzip(body)
          resp_headers.merge! 'content-encoding' => 'gzip', 'content-length' => body.bytesize.to_s
        end
        [status_code, resp_headers, [body]]
      }
    }.to_app
  end

  def session
    # The wptserve shim app serves EVERY host (www.example.com, the cross-origin
    # test hosts not-web-platform.test / www1.web-platform.test, the SUB_ORIGIN),
    # so every host is genuinely local here. Mark it so a cross-origin fixture is
    # served by @app.call, not looked up on the network (real apps leave this off).
    # The Browser caches this at construction, so set
    # the env ONLY while constructing the session and restore it immediately — a
    # process-global flag would otherwise leak into a later non-WPT Browser built
    # in the same rspec process (e.g. under `--order random`).
    @session ||= begin
      prev = ENV['CSIM_LOCAL_ALL_HOSTS']
      ENV['CSIM_LOCAL_ALL_HOSTS'] = '1'
      begin
        # (…its media elements allowed to play with no user activation, as wptrunner runs Chrome and Firefox)
        Capybara.register_driver(:simulated_wpt) {|a| Capybara::Simulated::Driver.new(a, autoplay: true) }
        Capybara::Session.new(:simulated_wpt, app)
      ensure
        if prev.nil? then ENV.delete('CSIM_LOCAL_ALL_HOSTS') else ENV['CSIM_LOCAL_ALL_HOSTS'] = prev end
      end
    end
    # The .py echo handlers (inspect-headers / echo-headers) replay request header
    # names verbatim, which needs the author casing the Rack env's HTTP_* keys lose —
    # opt the Browser into stashing them. WPT-only; real app traffic skips the alloc.
    Capybara::Simulated::Browser.capture_raw_request_headers = true
    @session
  end

  # Every real testharness test file under dom/ — i.e. one that pulls in
  # testharness.js. Reference / manual / support / resources files are not
  # tests and are skipped. Files on the skip list (driver crashers — see
  # `skip`) are excluded here so they neither run nor need an allowlist entry.
  # Top-level trees + the narrow html/ subtrees we vendor: the event-loop oracle
  # (timers + microtask-queuing) and the forms semantics surface (form
  # submission / constraint validation / input / select / textarea / labels —
  # the form-driven slice every app suite exercises) + custom-elements (the CE
  # lifecycle — define / upgrade / reactions / form-associated — that Turbo and Web
  # Component apps ride on), plus css/cssom (the pure-API
  # CSSOM object model, backed by our css-tree cascade engine — css/cssom-view is
  # the layout-dependent tree and is deliberately not vendored). css/css-logical is the
  # FLOW-RELATIVE property surface — which physical edge `margin-inline-start` and friends map to
  # under a `direction` / `writing-mode` — which the driver resolves for every box and nothing
  # measured. html/rendering is the UA
  # STYLESHEET section — default display, replaced-element sizing, widget rendering — three
  # quarters reftests, which is why it could only arrive once the gate could run one.
  # service-workers holds
  # the vendored service-worker tree (registration / lifecycle / messaging / fetch
  # interception against the real SW runtime) plus committed local `csim-*` fixtures
  # (vendor_wpt.mjs's cleanTree preserves the prefix). Keep this list in sync with the
  # vendor manifest in script/vendor_wpt.mjs.
  # (…the trees script/vendor_wpt.mjs vendored, as it recorded them in spec/wpt/WPT_VERSION: ONE list, so a tree newly
  # vendored is in the gate without being named here — hand-kept, this list once let a vendored tree run nothing)
  # (…and the single test files it vendored out of a directory not vendored whole, its `test files:` line)
  def self.vendored_list(label)
    File.readlines(File.join(ROOT, 'WPT_VERSION'), chomp: true).grep(/\A#{label}: /).first.to_s.delete_prefix("#{label}: ").split(', ')
  end
  VENDORED_TREES      = vendored_list('trees')
  VENDORED_TEST_FILES = vendored_list('test files')
  TREES               = "{#{VENDORED_TREES.join(',')}}"

  # (…each single test file a markup page outside every vendored tree: a `.any.js` one would be scanned as markup and
  # dropped without a word, one inside a tree run twice)
  VENDORED_TEST_FILES.each do |rel|
    raise "WPT_VERSION's test files name #{rel}, which is no markup page" unless rel.match?(/\.(html|htm|xhtml|xht|xml|svg)\z/)
    raise "WPT_VERSION's test files name #{rel}, which a vendored tree holds" if VENDORED_TREES.any? {|v| rel.start_with?("#{v}/") }
  end

  def test_files
    @test_files ||= (harness_files + js_files + reftest_files + crashtest_files).sort
  end

  # Every vendored document that could be a test: reference / manual / support
  # files and listed driver crashers are not. Split below by HOW each is judged —
  # a harness file reports its own subtests, a reftest is judged by its rendering, a
  # crashtest by getting there.
  def candidate_files
    @candidate_files ||= (Dir.glob("#{TREES}/**/*.{html,htm,xhtml,xht,xml,svg}", base: ROOT) + VENDORED_TEST_FILES).reject {|rel|
      # (…a `tools/` directory none either, as WPT's manifest has it: fetch/metadata's are its generator's templates)
      reference_or_manual?(rel) ||
        (rel.split('/') & %w[support resources reftest reference tools]).any? ||
        skipped?(rel)
    }
  end

  # WPT's own rule for "this document is not a test" (tools/manifest/sourcefile.py): a basename
  # holding a `ref` / `notref` component, or ending in `-manual`. Hand-listing the suffixes instead
  # missed 20 reference files — six of which then ran as harness tests — and let four `*-manual.htm`
  # files into the gate, which WPT never runs (they need a human).
  REFERENCE_NAME = /(\A|[-_])(not)?ref[0-9]*([-_]|\z)/

  # (…its type flag what comes after the basename's last `-`, up to the first `.` after that: `-manual.https.html` a manual
  # test, `2d.shadow.blur.high-manual.html` too — sourcefile.py's `type_flag`)
  def type_flag(rel)
    base = File.basename(rel, '.*')
    base.include?('-') ? base.rpartition('-').last.split('.').first : nil
  end

  def reference_or_manual?(rel)
    %w[manual ref notref].include?(type_flag(rel)) || File.basename(rel, '.*').match?(REFERENCE_NAME)
  end

  # Crashtests, by WPT's own rule (sourcefile.py `name_is_crashtest`): a markup document whose type flag is `crash`, or
  # one under a `crashtests/` directory. The NAME decides, before anything in the file is looked at — one that includes
  # testharness.js, or names a reference, is a crashtest all the same — and a `-crash.any.js` is none, but a harness test.
  def crashtest?(rel)
    !rel.end_with?('.js') && (type_flag(rel) == 'crash' || rel.split('/')[..-2].include?('crashtests'))
  end

  def crashtest_files
    @crashtest_files ||= candidate_files.select {|rel| crashtest?(rel) }
  end

  # Harness tests: they pull in testharness.js and report subtests of their own. WPT's manifest asks for a
  # `<script src="/resources/testharness.js">` ELEMENT (sourcefile.py `testharness_nodes`), not the text: a page
  # that only shows the tag (content-security-policy/README.html, as `&lt;script src=…`) is no test. In an XML document
  # — an `.svg` test's, an `.xhtml` one's — that is an XHTML `script` however its tag is prefixed (`<h:script …/>`, the
  # SVG tests' own spelling). The pattern script/vendor_wpt.mjs keeps a harness-only tree's tests by is this one: keep
  # the two alike.
  TESTHARNESS_SCRIPT = %r{<(?:[\w.-]+:)?script\b[^>]*\ssrc\s*=\s*["']?/resources/testharness\.js["'\s>]}in
  def harness_files
    @harness_files ||= (candidate_files - crashtest_files).select {|rel|
      File.binread(File.join(ROOT, rel)).match?(TESTHARNESS_SCRIPT)
    }
  end

  # `.any.js` / `.window.js` multi-global tests (run via the synthesized wrapper of each of their globals, see `app` /
  # `any_js_wrapper` / `any_js_worker_page`) and `.worker.js` dedicated-worker tests (`worker_js_page`).
  def js_files
    @js_files ||= Dir.glob("#{TREES}/**/*.{any,window,worker}.js", base: ROOT).reject {|rel|
      (rel.split('/') & %w[support resources tools]).any? || skipped?(rel)
    }
  end

  # Reference tests: a file that names a reference with `<link rel="match">` /
  # `<link rel="mismatch">` and is judged by RENDERING both and comparing the two
  # images — the way Chromium and Firefox run them, and what the painter made
  # possible here. The comparison is between two renderings by the SAME painter,
  # so this painter's coarseness largely CANCELS and what survives is the difference the
  # test isolates. A file carrying both a reference and testharness.js reports
  # subtests, so it stays a harness test and is not run twice.
  def reftest_files
    @reftest_files ||= (candidate_files - crashtest_files - harness_files).select {|rel| reftest_refs(rel).any? }
  end

  def reftest?(rel)
    @reftest_set ||= reftest_files.to_set
    @reftest_set.include?(rel)
  end

  # The globals a `.any.js` test runs in, by its `// META: global=…` — wptserve's default, without one, a window and a
  # dedicated worker; `worker` is every kind of worker. A `.window.js` test is a window's alone.
  def any_js_globals(js_rel)
    return %w[window] if js_rel.end_with?('.window.js')
    return %w[dedicatedworker] if worker_js?(js_rel)
    list = any_js_meta(js_rel, 'global').first
    return %w[window dedicatedworker] unless list
    list.split(',').flat_map {|g| g == 'worker' ? %w[dedicatedworker sharedworker serviceworker] : [g] }
  end

  # The pages a `.any.js` / `.window.js` / `.worker.js` test is run at, [global, page] each: the wrapper wptserve makes
  # for each of its globals that has one — a window's, a dedicated worker's, a service worker's (a shared worker has
  # none here). The first is the one its results are named by as they are; another's are named after its global
  # (`[dedicatedworker] …`), so the allowlists tell a subtest failing in a worker from the same one in a window. A
  # test whose globals have no wrapper is an error, not a window run it never asks for: a worker-only test run in a
  # window measured a context WPT never runs (`html/dom/idlharness.any.js` is a dedicated worker's IDL).
  WRAPPER_GLOBALS = {
    'window'               => 'html',
    'dedicatedworker'      => 'worker.html',
    'serviceworker'        => 'serviceworker.html',
    'serviceworker-module' => 'serviceworker-module.html'
  }.freeze
  # (…a `.tentative` test's first alone: out of scope, its results measured once are measured enough —
  # `regen_wpt_expected_failures.rb` routes them out — and a worker's run of each would only copy them)
  def any_js_pages(js_rel)
    return [['dedicatedworker', js_rel.sub(/\.js\z/, '.html')]] if worker_js?(js_rel)
    globals = any_js_globals(js_rel)
    pages = WRAPPER_GLOBALS.filter_map {|g, suffix| [g, js_rel.sub(/\.js\z/, ".#{suffix}")] if globals.include?(g) }
    raise "#{js_rel}: no wrapper for its globals (#{globals.join(', ')})" if pages.empty?
    tentative = js_rel.match?(%r{(?:\A|/)tentative/}) || js_rel.match?(/\.tentative\./)
    tentative ? pages.first(1) : pages
  end

  # Whether `rel` is a multi-global or a worker test (the JS source alone, which WPT wraps at serve time).
  def js_test?(rel)
    rel.end_with?('.any.js', '.window.js') || worker_js?(rel)
  end
  # …a `.worker.js` dedicated-worker test: a worker script of its own (its own importScripts of testharness, its own
  # `done()`), which wptserve runs from `X.worker.html` — not a `.any.js` test's generated worker script.
  def worker_js?(rel)
    rel.end_with?('.worker.js') && !rel.end_with?('.any.worker.js')
  end
  def worker_js_page(js_rel)
    <<~HTML
      <!doctype html><meta charset="utf-8">
      #{timeout_meta(js_rel)}
      <script src="/resources/testharness.js"></script>
      <script src="/resources/testharnessreport.js"></script>
      <div id=log></div>
      <script>
      fetch_tests_from_worker(new Worker(#{"/#{js_rel}".to_json} + location.search));
      </script>
    HTML
  end

  # The `<meta name=timeout>` of a JS test's wrapper, as wptserve writes one for its `// META: timeout=long` — read by
  # the window's harness as it loads (so ahead of it), whose timeout a worker's tests run under too.
  def timeout_meta(js_rel)
    any_js_meta(js_rel, 'timeout').first == 'long' ? '<meta name="timeout" content="long">' : ''
  end

  # A `.any.js` test's `// META: <key>=…` values, from its leading comment block.
  def any_js_meta(js_rel, key)
    File.read(File.join(ROOT, js_rel)).each_line.take_while {|l| l.start_with?('//') || l.strip.empty? }
        .filter_map {|l| l[%r{//\s*META:\s*#{key}=(\S+)}, 1] }
  end

  # …its `// META: script=…` dependencies, resolved relative to the test file, or absolute from the WPT root.
  def any_js_deps(js_rel)
    dir = File.dirname(js_rel)
    any_js_meta(js_rel, 'script').map {|d| d.start_with?('/') ? d : File.expand_path(d, '/' + dir) }
  end

  # The `GLOBAL` scope probe wptserve injects into every multi-global wrapper (tests branch on window vs worker by it).
  def global_probe(window)
    <<~JS
      self.GLOBAL = {
        isWindow:      function () { return #{window}; },
        isWorker:      function () { return #{!window}; },
        isShadowRealm: function () { return false; }
      };
    JS
  end

  # Synthesize the window-variant HTML wrapper for a `.any.js` / `.window.js`
  # test: testharness + report, the GLOBAL probe, each `// META: script=…`
  # dependency, then the test source itself. Mirrors what wptserve generates.
  def any_js_wrapper(js_rel)
    tags = any_js_deps(js_rel).map {|url| %{<script src="#{url}"></script>} }
    <<~HTML
      <!doctype html><meta charset="utf-8">
      #{timeout_meta(js_rel)}
      <script src="/resources/testharness.js"></script>
      <script src="/resources/testharnessreport.js"></script>
      <script>
      #{global_probe(true)}</script>
      #{tags.join("\n")}
      <div id=log></div>
      <script src="/#{js_rel}"></script>
    HTML
  end

  # …a worker variant's page (`global` a WRAPPER_GLOBALS key): it runs the worker script below in a dedicated worker,
  # or registers it as a service worker (classic or module), and fetches the worker's tests (`fetch_tests_from_worker`)
  # — the page's query handed on, as wptserve does, for a variant's subset.
  def any_js_worker_page(js_rel, global)
    script = "/#{js_rel.sub(/\.js\z/, global == 'serviceworker-module' ? '.worker-module.js' : '.worker.js')}"
    start  = if global == 'dedicatedworker'
      %{fetch_tests_from_worker(new Worker(#{script.to_json} + location.search));}
    else
      options = global == 'serviceworker-module' ? "{scope, type: 'module'}" : '{scope}'
      <<~JS
        (async () => {
          const scope = 'does/not/exist';
          const old = await navigator.serviceWorker.getRegistration(scope);
          if (old) await old.unregister();
          const reg = await navigator.serviceWorker.register(#{script.to_json} + location.search, #{options});
          fetch_tests_from_worker(reg.installing);
        })();
      JS
    end
    <<~HTML
      <!doctype html><meta charset="utf-8">
      #{timeout_meta(js_rel)}
      <script src="/resources/testharness.js"></script>
      <script src="/resources/testharnessreport.js"></script>
      <div id=log></div>
      <script>
      #{start}</script>
    HTML
  end

  # …and the worker script itself: the GLOBAL probe, testharness, the dependencies and the test, and `done()`. A
  # module worker imports them — the probe from a module of its own, as imports run before the importing module's
  # body (`WORKER_GLOBAL_PROBE`).
  WORKER_GLOBAL_PROBE = '/resources/csim-worker-global.js'
  def any_js_worker_script(js_rel, as_module:)
    urls = ['/resources/testharness.js', *any_js_deps(js_rel), "/#{js_rel}"]
    if as_module
      [WORKER_GLOBAL_PROBE, *urls].map {|u| "import #{u.to_json};\n" }.join + "done();\n"
    else
      global_probe(false) + urls.map {|u| "importScripts(#{u.to_json});\n" }.join + "done();\n"
    end
  end

  # Files excluded from the run entirely because they crash or pathologically
  # hang the driver (deep-recursion stack overflow, runaway dispatch, …) rather
  # than merely producing wrong subtest results. This is the driver-crasher
  # backlog, kept separate from the per-subtest allowlist (wrong-behaviour
  # backlog). Maps relpath => reason. Shrinking it means fixing a driver crash.
  def skip
    @skip ||= File.exist?(SKIP_PATH) ? (YAML.safe_load_file(SKIP_PATH) || {}) : {}
  end

  # Skip-list keys ending in `/` are directory prefixes — they skip a
  # whole subtree in one entry (used for structural non-goals like the
  # legacy multi-byte encoding trees, which are thousands of exhaustive
  # data-driven subtests we deliberately don't decode).
  def skip_prefixes
    @skip_prefixes ||= skip.keys.select {|k| k.end_with?('/') }
  end

  def skipped?(rel)
    skip.key?(rel) || skip_prefixes.any? {|p| rel.start_with?(p) }
  end

  # Run a test file. Returns a Hash:
  #   { completed: true,  failing: ["subtest name", …] }   # harness finished
  #   { completed: false, error: "…" | nil }               # never completed
  #
  # A file declaring `<meta name=variant>` / `// META: variant=` is run ONCE PER
  # VARIANT (the way WPT itself executes it), with each variant's query string
  # appended to the URL; the subtest results are MERGED under the bare `rel` key
  # so the allowlists stay keyed by file, not by variant. A variant query either
  # PARTITIONS a data-driven test's cases (?include= / ?exclude= / ?N-M — the
  # union equals the no-query run) or SELECTS a mode (?mode=open) the no-query run
  # would otherwise miss. A file with no variants runs once (the no-query URL).
  # If any variant fails to complete, the whole file is reported not-completed.
  #
  # A REFTEST has no harness to report subtests, so it is judged by rendering (see
  # `run_reftest`) and reports its reference comparisons in the same shape — which
  # is what lets the gate, the allowlists and wpt_diag treat it like any other file.
  # The tests that ask a script's clipboard access with no user activation and no `test_driver.set_permission`, of an
  # implementation "configured to allow this" (Clipboard API §5.3.3) as WPT's own runners are.
  CLIPBOARD_GRANTED = {
    'input-events/input-events-exec-command.html' => %w[clipboard-read clipboard-write]
  }.freeze

  # (…each page's realms naming their engine ops `__dom`, which resources/testdriver.js reaches the engine by — an
  # injection of the driver's own, which no page-visible path of the host's serves yet: engine_global.rb)
  def run(rel)
    result = EngineGlobal.within { run_variants(rel) }
    failures = arena_verify_failures
    failures ? {completed: false, error: "arena verify: #{failures}"} : result
  end

  # Under CSIM_ARENA_VERIFY=1, the differences the file's pages left between a tree and its arena copy — or nil.
  def arena_verify_failures
    return unless ENV['CSIM_ARENA_VERIFY'] == '1' && @session

    failures = @session.driver.browser.take_arena_verify_failures
    failures.empty? ? nil : failures.uniq.join('; ')
  rescue StandardError
    nil
  end

  # (…and a JS test in each of its globals, every variant in each: the first global's results named as they are,
  # another's after it — `any_js_pages`)
  def run_variants(rel)
    return run_crashtest(rel) if crashtest?(rel)
    return run_reftest(rel) if reftest?(rel)
    queries = variant_queries(rel)
    queries = [''] if queries.empty?
    pages   = js_test?(rel) ? any_js_pages(rel) : [[nil, rel]]
    merged       = []
    merged_tests = []
    pages.each_with_index do |(global, page), i|
      name = i.zero? ? ->(n) { n } : ->(n) { "[#{global}] #{n}" }
      queries.each do |q|
        r = run_one(rel, q, page)
        unless r[:completed]
          # (…a later global's run that never completed is a failing pseudo-subtest of its own, and the first's
          # results stand — a worker's harness error hid every regression of the window's run of the file)
          return {completed: false, error: r[:error]} if i.zero?
          merged << name.(HARNESS_ERROR)
          merged_tests << {'name' => name.(HARNESS_ERROR), 'status' => 1, 'message' => r[:error]}
          next
        end
        merged.concat(r[:failing].map(&name))
        merged_tests.concat(r[:tests].map {|t| t.merge('name' => name.(t['name'])) })
      end
    end
    {completed: true, failing: merged, tests: merged_tests}
  end

  # A test file's source, for the `<meta>` / `<link>` declarations the runner reads out of it.
  # Read WHOLE, not a head window: 29 vendored documents carry more than 64 KB before their
  # `<link rel=match>`, and a window that cut one off would drop it from `reftest_files` — no test,
  # no allowlist entry, no red. `test_files` already reads every candidate file in full anyway.
  def source_of(rel)
    path = File.join(ROOT, rel)
    return '' unless File.file?(path) && File.size(path).positive?
    # `.scrub`: the encoding/ tree ships files that are deliberately not valid UTF-8, and a
    # metadata scan over one would otherwise raise mid-discovery.
    File.read(path).to_s.scrub
  rescue StandardError
    ''
  end

  # A file's declared variant query strings: `<meta name=variant content="?…">`
  # (HTML) or `// META: variant=?…` (a JS test's). Empty → no variants.
  # (…but the WebSocket tests' over HTTP/3, which wptserve has no server for unless it is started with `--websocket-h3`:
  # the driver's transport is the same under every variant, so it would run the wss one's again)
  def variant_queries(rel)
    head = source_of(rel)
    return [] if head.empty?
    qs = if js_test?(rel)
      head.scan(%r{^\s*//\s*META:\s*variant=(\S+)}).flatten
    else
      # (…its content quoted or not: `<meta name=variant content=?test1>` is popover-focus-2's — and what else is between
      # the two an attribute of no meaning: content-encoding's `<meta name="variant" , content="?pipe=gzip">`)
      head.scan(/<meta\s+name=["']?variant["']?\s+(?:,\s+)?content=(?:["']([^"']*)["']|([^\s"'>]+))/i).flatten.compact
    end
    qs.map(&:strip).reject {|q| q.empty? || q == '?wpt_flags=websocket-h3' }
  rescue StandardError
    []
  end

  # The origin a file has to be served at, or nil for the default www.example.com.
  # `.sub.` files are served with wptserve `{{…}}` substitution and visited at the
  # canonical wptserve origin so their substituted host:port matches the document
  # origin (resolved-URL assertions depend on it); `.https.` files at the canonical
  # HTTPS origin (see SUB_HTTPS_ORIGIN). A `?wpt_flags=https` (or h2 — TLS-only)
  # VARIANT asks for the https origin the same way the filename suffix does:
  # websockets/cookies/006's wss variant sets a Secure cookie via document.cookie,
  # which a non-secure page may not store.
  #
  # Both cross origin off the default, and crossing origins on the shared session
  # leaves the NEXT file unable to complete — so a run at one of these origins is
  # isolated behind a fresh session on each side. Cheap: a handful of files.
  # (…a `.any.js` test's page for a service worker `page`: a secure context's alone, which WPT's manifest gives it — a
  # test of the `serviceworker` flag is served over TLS, whatever its name)
  def origin_for(rel, query = '', page = rel)
    base = File.basename(rel)
    # (…a `.https.sub.` file at the HTTPS one: wptserve serves `.https.` over TLS alone, its substitution or not)
    return SUB_HTTPS_ORIGIN if base.include?('.https.') || query.include?('wpt_flags=https') || query.include?('wpt_flags=h2')
    return SUB_HTTPS_ORIGIN if page.end_with?('.serviceworker.html', '.serviceworker-module.html')
    return SUB_ORIGIN if base.include?('.sub.') || SUB_ORIGIN_FILES.include?(rel)
    nil
  end
  # …the files that need wptserve's origin with no substitution to say so: two take `http://www.example.com` for an origin
  # that is not their own, and five their URL — or one their worker's script compares — for one that names a port, and one
  # has its server put a port to the host of its Origin.
  SUB_ORIGIN_FILES = %w[
    content-security-policy/securitypolicyviolation/inside-dedicated-worker.html
    content-security-policy/securitypolicyviolation/inside-shared-worker.html
    html/browsers/history/the-history-interface/001.html
    html/browsers/history/the-history-interface/002.html
    html/browsers/history/the-location-interface/location_port.html
    navigation-timing/nav2-test-attributes-values.html
    navigation-timing/nav2-test-instance-accessors.html
    resource-timing/TAO-port-mismatch-means-crossorigin.html
  ].freeze

  # Full per-file reset — what Capybara runs between tests, which this long-lived
  # WPT session bypasses (it memoizes ONE session for the whole suite). It gives each
  # file the fresh browsing context real WPT's per-file isolation provides, two parts
  # of which are load-bearing here:
  #   - History clearing — otherwise a test that calls `history.back()`
  #     (select-restore-invalid-option's bfcache round-trip, the selectedcontent-
  #     restore files, …) traverses the SHARED history back into the PREVIOUS file's
  #     document, re-runs its testharness, and reports THAT file's results, making the
  #     gate depend on visit order.
  #   - Thread teardown — browser.reset! KILLS the web worker / SSE / websocket
  #     threads a file spawned, and reset_windows! disposes its aux windows. Left
  #     running, each file's background V8 isolates pile into V8Runtime's process-wide
  #     @@live and are only reclaimed by the at_exit hook; on a 1900-file suite that
  #     means disposing hundreds of thread-confined isolates at once and deadlocking,
  #     so the process takes MINUTES to exit after the last example.
  # …and a cold HTTP cache, which `reset!` keeps as a browser profile does: a response — a font's, a script's — a
  # previous file stored would answer this one's request, its result then that of the files run before it.
  # The visit that follows rebuilds the page either way.
  def prepare_session!
    session.driver.reset!
    session.driver.clear_http_cache
    # The dispatcher message bus is the one cross-file channel; clear it per file so a
    # message left queued by a prior file's contexts can't leak into this one (uuids
    # are random so a collision is unreachable today, but this keeps the same
    # run-order independence the history/session resets enforce, and bounds the map).
    DISPATCHER_LOCK.synchronize { DISPATCHER_STASH.clear }
    # Per-file reset of the file-backed server.stash (same run-order independence).
    FileUtils.rm_f(Dir.glob(File.join(stash_dir, '*')))
  end

  Drain = Struct.new(:ms)

  # Run a SINGLE (rel, variant-query) pair. `query` is '' for a no-variant file.
  # (`page` the one it is visited at — a JS test's wrapper for one of its globals)
  def run_one(rel, query = '', page = js_test?(rel) ? any_js_pages(rel).first.last : rel)
    origin  = origin_for(rel, query, page)
    cross   = !origin.nil?
    drop_session! if cross
    prepare_session!
    # (…how far the run has taken the page's clock, for a handler that answers by it: `report_handler`)
    @drain = Drain.new(0)
    s = session
    # A variant query (if any) is appended to the visited URL.
    visit = "#{page}#{query}"
    # (…its `load`, which testharness completes its sync tests off, the task its parse queued: the page's event loop
    # runs it as the visit ends, or later where its images or frames delay it — the steps below)
    s.driver.grant_permissions(*CLIPBOARD_GRANTED[rel]) if CLIPBOARD_GRANTED.key?(rel)
    s.visit(origin ? "#{origin}/#{visit}" : "/#{visit}")

    res = nil
    idle = 0
    # `steps` counts CLOCK-ADVANCING frames toward DRAIN_MAX_STEPS, so the cap
    # keeps bounding VIRTUAL time (≈ 10.2 s, just past the normal harness
    # timeout) rather than frame iterations: a frame spent purely WAITING on
    # cross-thread worker work advances no virtual time and consumes no budget
    # (see the wait-hold branch below).
    steps        = 0
    advance      = true
    wait_started = nil   # start of the current uninterrupted hold stretch
    hold_last    = nil   # previous held frame's timestamp (per-frame charge)
    hold_spent   = 0.0   # cumulative real seconds this file has held the clock
    hold_warned  = false
    # (…six times that for a test that asks for testharness's long timeout, 60 s to its 10: coep-navigate-popup's popups
    # each wait 2 s to be fully loaded, and a cap at 10 s made them timeouts of the runner's)
    max_steps = source_of(rel).match?(LONG_TIMEOUT) ? DRAIN_MAX_STEPS * 6 : DRAIN_MAX_STEPS
    while steps < max_steps
      # Advance the page one real-cadence event-loop frame (quiescence at the
      # current instant, then one frame interval). Advancing the clock by one frame
      # — not the ~100 ms-per-evaluate_script poll tick the old loop incurred three
      # times per frame — keeps virtual time at a real browser's cadence (see
      # FRAME_MS / Browser#run_event_loop_frame). Then check OUR completion sentinel
      # (the reporter's `__wptResults`) with a clock-free `peek_script`, so polling
      # it each frame doesn't perturb the cadence the loop maintains.
      frame  = s.driver.run_event_loop_frame(advance ? FRAME_MS : 0)
      steps += 1 if advance
      @drain.ms = steps * FRAME_MS
      # Read OUR completion sentinel (the reporter's `__wptResults`) with the same
      # clock-free `peek_script` — returns the results object once set, nil before —
      # so polling it each frame doesn't perturb the cadence the loop maintains.
      res = s.driver.peek_script('globalThis.__wptResults')
      break unless res.nil?
      # Progress = this frame did work, or an rAF / async channel is still in
      # flight (a freshly-spawned worker that hasn't posted yet, SSE, a hijacked
      # fetch), or a near-future timer is parked (a `step_timeout`-style wait the
      # test is sitting on — see DRAIN_PENDING_TIMER_HORIZON_MS). No progress for
      # DRAIN_IDLE_BAIL consecutive frames → idle → stop and let the force-timeout
      # below fire it. (`next_timer` is always a Float; -1 means no timer queued.)
      nt = frame['next_timer']
      pending_timer = nt >= 0 && nt <= DRAIN_PENDING_TIMER_HORIZON_MS
      active = frame['progressed'] || frame['raf'] || pending_timer
      if active || frame['async']
        idle = 0
        # An async channel in flight is usually a WORKER thread. The drain loop
        # otherwise spins holding the GVL, starving that thread; yield briefly so
        # it makes progress deterministically (otherwise its first postMessage
        # lands non-deterministically — a flaky SharedWorker connect, etc.).
        Capybara::Simulated.pause 0.001 if frame['async']
        if active
          advance      = true
          wait_started = nil
          hold_last    = nil
        elsif s.driver.worker_drive_under_way? || s.driver.browser.image_fetches_pending? || @reports_read
          # Async-only frame with worker cross-thread work in flight (an SW
          # round-trip, a worker mid-boot / mid-message, the report handler a
          # held request asks (`report_handler`) — in ANY window; the
          # driver aggregate matches the merged `async` above): the page is
          # WAITING on another thread's wall time, not on virtual time. (Not
          # where every worker is parked on its empty inbox: a `respondWith`
          # waiting on a timer of the worker's own, or never settling, comes
          # only as the clock moves — held, it waited out the whole stretch.)
          # HOLD the clock — run 0-advance frames that still pump deliveries at the
          # current instant — until the work surfaces as real progress.
          # Advancing here charges virtual time for OS scheduling: on a loaded
          # runner (CI) the worker threads run slower while the clock races
          # ahead at 16 ms/frame, the DRAIN_MAX_STEPS budget exhausts mid-file
          # and the force-jump TIMEOUTs every remaining subtest
          # (worker-interception-redirect's tail cases — the recurring "SW
          # flake" this hold removes). Same model as `hold_for_sw_fetch`, one
          # frame up. Real-time-bounded — per stretch and cumulatively per file
          # — so a wedged pending counter degrades to the old advancing
          # behavior instead of hanging the gate.
          now           = Process.clock_gettime(Process::CLOCK_MONOTONIC)
          hold_spent   += now - hold_last if hold_last && !advance
          hold_last     = now
          wait_started ||= now
          advance = now - wait_started > DRAIN_WORKER_WAIT_MAX_S || hold_spent > DRAIN_WORKER_WAIT_FILE_MAX_S
          if advance && !hold_warned
            hold_warned = true
            warn "wpt_runner: worker clock-hold budget expired on #{rel} " \
                 "(stretch #{(now - wait_started).round(1)} s, file total #{hold_spent.round(1)} s) — " \
                 'resuming virtual-clock advance (wedged worker pending?)'
          end
        else
          # Async from a non-worker channel (WS reader, an in-flight page fetch):
          # keep the clock moving, as before — their completions don't consume
          # frame budget at worker-poll cadence.
          advance      = true
          wait_started = nil
          hold_last    = nil
        end
      else
        advance      = true
        wait_started = nil
        hold_last    = nil
        idle += 1
        if idle >= DRAIN_IDLE_BAIL
          # Grace window before declaring the page dead: real cross-thread work (a
          # worker isolate mid-flow, an SW round-trip between counters) can be
          # momentarily invisible to every pending signal. Give it bounded REAL
          # time — a few 10 ms sleeps, one frame each — and resume the normal loop
          # on any sign of life (a completion landing during the window is honored
          # too). Gated on a live cross-thread ACTOR: only a worker / WS reader
          # thread can revive a lifeless page, so the plain-DOM majority pays
          # nothing; a stalled worker file pays ~200 ms before the force-timeout.
          revived = false
          grace_worthy = s.driver.browser.cross_thread_actors?
          DRAIN_GRACE_ROUNDS.times do
            break unless grace_worthy
            Capybara::Simulated.pause 0.01
            frame = s.driver.run_event_loop_frame(FRAME_MS)
            res   = s.driver.peek_script('globalThis.__wptResults')
            break if res
            nt2 = frame['next_timer']
            if frame['progressed'] || frame['raf'] || frame['async'] || (nt2 >= 0 && nt2 <= DRAIN_PENDING_TIMER_HORIZON_MS)
              revived = true
              break
            end
          end
          break if res
          break unless revived
          idle = 0
        end
      end
    end

    if res.nil?
      # Still-pending test(s): jump the virtual clock past testharness's harness
      # timeout so its internal `setTimeout(tests.timeout, …)` fires, marking
      # every pending subtest TIMEOUT and completing the file. Two cumulative
      # jumps cover the 10 s normal and 60 s `<meta name=timeout content=long>`
      # horizons; we stop at the first one that completes.
      [FORCE_TIMEOUT_MS, LONG_TIMEOUT_MS].each do |jump|
        s.evaluate_script("RustyRacer.steps.drainTimers(#{jump}, #{FORCE_DRAIN_ITER})")
        res = s.evaluate_script('globalThis.__wptResults')
        break unless res.nil?
      end
      # Let a completion that chains through a final microtask / timer hop land.
      POST_TIMEOUT_STEPS.times do
        break unless res.nil?
        s.evaluate_script("RustyRacer.steps.drainTimers(#{POST_TIMEOUT_STEP_MS}, #{DRAIN_ITER})")
        res = s.evaluate_script('globalThis.__wptResults')
      end
    end

    return {completed: false, error: nil} if res.nil?

    # Full per-subtest detail (name / status / message) is kept on `tests`; the
    # gate only consumes `failing` (the non-PASS names), but `wpt_diag` and any
    # other diagnostic surfaces the messages the gate discards — the pseudo-subtests'
    # too, a harness error's message the one thing that says what went wrong.
    tests  = res['tests']
    status = HARNESS_STATUSES[res.dig('harness', 'status').to_i]
    pseudo = []
    pseudo << {'name' => "[harness] #{status}", 'status' => 1, 'message' => res.dig('harness', 'message')} if status
    pseudo << {'name' => NO_SUBTESTS, 'status' => 1, 'message' => nil} if tests.empty?
    tests += pseudo
    {completed: true, failing: tests.reject {|t| t['status'].to_i.zero? }.map {|t| t['name'] }, tests: tests}
  rescue StandardError => e
    # A file that errored may have left the shared session in a bad state;
    # rebuild it so the next file (and the result) doesn't depend on run order.
    drop_session!
    {completed: false, error: e.message}
  ensure
    # Drop the cross-origin session so the next (default-origin) file starts fresh
    # on www.example.com — see the `cross` isolation note above. `drop_session!`
    # fully disposes it (aux windows AND the primary isolate): a dropped session is
    # never reset_windows!'d by the next file, so otherwise its isolates + threads
    # leak to at_exit — one primary V8 isolate per cross-origin file, hundreds over
    # the suite, which on canvas's pixel-buffer-heavy isolates is GBs of RSS.
    drop_session! if cross
  end

  # Drop the memoized session, fully disposing its driver first (aux windows +
  # primary V8 isolate) so nothing leaks into V8Runtime's process-wide `@@live`.
  def drop_session!
    (@session.driver.dispose rescue nil) if @session
    @session = nil
  end

  # --- Reference tests -------------------------------------------------------

  # Frames a `class="reftest-wait"` page gets to clear the class before it is
  # captured anyway (the class is a reftest saying "not ready to capture yet").
  # ~2 s of virtual time — far above any legitimate in-page wait, and a page that
  # never clears it is a driver gap the comparison should then expose, not hang on.
  REFTEST_WAIT_FRAMES = 120
  # …and the frames it gets before each look at it: wptrunner's `wait_paints` (see `await_ready`).
  REFTEST_SETTLE_FRAMES = 2

  # A `==` comparison whose two renderings are both the BLANK page PROVES NOTHING: two empty pages
  # match whatever the test was about, so the painter passes it by drawing neither side. That is not
  # hypothetical — a third of the form-widget reftests (range tick marks, the customizable
  # `<select>` fallback popovers, `<meter>`) sat in exactly that state, and every canvas reftest did
  # until the painter learned to draw a canvas. Such a comparison is reported as a FAILURE carrying
  # this suffix, so it lands in the allowlist as the gap it is instead of inflating the pass count.
  # It self-heals: once the painter draws the thing, the test either passes for real (the line goes)
  # or fails for real (the name changes, the gate reds, someone looks).
  #
  # "Blank" is deliberately the narrow reading — every pixel white, i.e. the page a painter that
  # drew NOTHING leaves behind. A flat non-white page is a real rendering (`css/cssom/
  # insertRule-from-script` correctly paints solid black on both sides) and must not be flagged.
  # The one case this can't separate is a test whose correct rendering really is a blank white page;
  # that belongs in wpt_out_of_scope.yml, with "the correct rendering IS blank" as its reason.
  REFTEST_BLANK_SUFFIX  = '(both renderings blank)'
  REFTEST_BLANK_MESSAGE = 'both renderings are a blank white page, so the comparison holds ' \
                          'whatever the test was about — nothing it depends on was painted'
  # The blank check catches the case where NEITHER side was painted at all. It cannot catch the
  # other vacuity class, which is per-FEATURE: both sides render real content, and render it
  # identically, because the one property under test is something the painter ignores — a `filter`
  # on a box of no `<svg>`, say, declared on both sides.
  #
  # These are left passing deliberately. The pass is INERT — it hides no regression in anything we
  # do model — and the day the painter learns the property, those greens go red where they should and
  # get re-audited, which is this project's standard tripwire (the same one the WICG-drift check
  # provides), as they did when it learned `outline`. What it does mean is that a reftest pass count is an upper bound: quote it with
  # this caveat, and don't read a green reftest as proof the feature works.
  # A reference the vendor manifest doesn't ship can't be compared against. It rides in the NAME,
  # not just the message, so it can't hide in the allowlist looking like an ordinary rendering gap.
  REFTEST_MISSING_SUFFIX = '(reference not vendored)'
  # …and the page `about:blank` names, which the manifest already ships for the tests that link it
  # by path.
  BLANK_REFERENCE = 'css/reference/blank.html'
  # A page that never clears `reftest-wait` was never READY to be captured, so whatever it looks
  # like says nothing about the property under test. wptrunner reports that as TIMEOUT and compares
  # nothing; so does this. Capturing anyway and reporting a pixel verdict is worse than useless — it
  # was measured at six tests PASSING off a never-ready capture and sixty-two failing with a message
  # blaming the painter for a promise chain that never resolved.
  REFTEST_TIMEOUT_SUFFIX  = '(never ready to capture)'
  REFTEST_TIMEOUT_MESSAGE = 'the page still had `class=reftest-wait` after the frame budget, so it ' \
                            'was never ready to be captured — the rendering says nothing'
  # The frame every reftest is authored against — WPT's own runners screenshot at 800x600, so a
  # test's wrap points, percentage widths and "is it below the fold" all assume it. The driver's
  # default viewport is wider, which would make these verdicts incomparable with Chromium's.
  REFTEST_VIEWPORT = [800, 600].freeze

  # Run a reference test: render the test and each reference it names, and compare
  # the images. Reported in the SAME shape as a harness file, with one pseudo-subtest
  # per reference named the way WPT itself writes a reftest — `== ref` / `!= ref` —
  # so the allowlists, the gate's multiset diff and wpt_diag need to know nothing
  # about reftests. The pixel magnitude rides on the subtest MESSAGE (which wpt_diag
  # prints), never on the name, so a rendering change that shifts the magnitude
  # can't churn the allowlist.
  #
  # Several references are an OR (WPT's own rule): the test passes if any one of them
  # holds, and reports the first one's comparison when none does.
  def run_reftest(rel)
    refs = reftest_refs(rel)
    raise "#{rel} names no <link rel=match|mismatch>, so it is not a reftest" if refs.empty?

    fuzzy = reftest_fuzzy(rel)
    test  = render_page(rel)
    # Reported against the first reference, since a never-ready TEST page is judged against none.
    return pseudo_result("#{refs.first.join(' ')} #{REFTEST_TIMEOUT_SUFFIX}", REFTEST_TIMEOUT_MESSAGE) unless test[:ready]

    attempts = []
    refs.each do |op, ref_rel|
      name = "#{op} #{ref_rel}"
      # `about:blank` is a real reference — WPT compares against an empty page, and a test that
      # MISmatches it is asserting that it drew SOMETHING.
      unless ref_rel == 'about:blank' || File.file?(File.join(ROOT, ref_path(ref_rel)))
        attempts << ["#{name} #{REFTEST_MISSING_SUFFIX}",
                     'the reference is not vendored — extend the manifest in script/vendor_wpt.mjs']
        next
      end
      ref = render_page(ref_rel)
      unless ref[:ready]
        attempts << ["#{name} #{REFTEST_TIMEOUT_SUFFIX}", REFTEST_TIMEOUT_MESSAGE]
        next
      end
      message = reftest_mismatch(test[:png], ref[:png], op, fuzzy)
      blank   = message.nil? && op == '==' && blank_render?(test[:png])
      return pseudo_result(name, nil) if message.nil? && !blank

      reftest_dump(rel, ref_rel, test[:png], ref[:png])
      attempts << (blank ? ["#{name} #{REFTEST_BLANK_SUFFIX}", REFTEST_BLANK_MESSAGE] : [name, message])
    end
    pseudo_result(*attempts.first)
  rescue StandardError => e
    # Same contract as run_one: a file that errored may have left the shared
    # session in a bad state, so rebuild it rather than let the next file inherit it.
    drop_session!
    {completed: false, error: e.message}
  end

  # One verdict the runner reached itself — a reference comparison, a crashtest — in the harness result shape the gate
  # consumes: failed with `message`, passed with none.
  def pseudo_result(name, message)
    {
      completed: true,
      failing:   message ? [name] : [],
      tests:     [{'name' => name, 'status' => message ? 1 : 0, 'message' => message}]
    }
  end

  # nil when the comparison HOLDS, else why it doesn't. `==` asks for the two
  # renderings to be the same within the test's own fuzz; `!=` asks for them to differ.
  def reftest_mismatch(test_png, ref_png, op, fuzzy)
    diff = image_difference(test_png, ref_png)
    if diff[:sizes]
      # Two different-sized renderings ARE different, which is all a `!=` asks for.
      return nil if op == '!='
      return "the renderings differ in SIZE: #{diff[:sizes].join(' vs ')}"
    end

    return nil if fuzzy_equal?(diff, fuzzy) == (op == '==')

    if op == '=='
      "the renderings differ beyond the test's own fuzz (allowed " \
      "maxDifference=#{fuzzy[:max_difference].join('-')}, totalPixels=#{fuzzy[:total_pixels].join('-')}): " \
      "maxDifference=#{diff[:max_difference]}, totalPixels=#{diff[:differing_pixels]}"
    else
      'the renderings are the same, but the test requires them to DIFFER'
    end
  end

  # wptrunner's own equality test (tools/wptrunner/wptrunner/executors/base.py), reproduced rather
  # than approximated: each count must fall INSIDE its declared range — a rendering closer to the
  # reference than the floor is not automatically a pass — plus the two escapes that keep an exactly
  # identical rendering passing whatever the floors say. Both ranges default to 0-0, so a test
  # declaring no fuzz demands pixel identity, as it does upstream.
  def fuzzy_equal?(diff, fuzzy)
    difference, pixels = fuzzy[:max_difference], fuzzy[:total_pixels]
    return true if diff[:differing_pixels].zero? && pixels.first.zero?
    return true if diff[:max_difference].zero?  && difference.first.zero?

    diff[:max_difference].between?(*difference) && diff[:differing_pixels].between?(*pixels)
  end

  # How two renderings differ: the largest per-channel difference and how many pixels differ at all
  # — exactly the pair a `fuzzy` annotation is written against (`Raster#difference`).
  def image_difference(test_png, ref_png)
    a = Raster.new(test_png)
    b = Raster.new(ref_png)
    return {sizes: [a, b].map {|img| "#{img.width}x#{img.height}" }} if a.width != b.width || a.height != b.height

    a.difference(b)
  end

  # Whether a rendering is the BLANK page: every pixel white, which is what a painter that drew
  # nothing leaves behind. See REFTEST_BLANK_SUFFIX for why that makes a `==` comparison
  # meaningless — and why a flat NON-white page is a real rendering, not a blank one.
  def blank_render?(png)
    Raster.new(png).white?
  end

  # Render one document the way a reftest is captured: a fresh browsing context at the size WPT's
  # runners screenshot at, stepped until the page is ready (`await_ready`). Returns the PNG and
  # whether the page ever became READY: one still holding reftest-wait when the budget runs out is
  # captured (the bytes still help a dump) but its rendering means nothing — see
  # REFTEST_TIMEOUT_SUFFIX.
  def render_page(rel)
    # `about:blank` is a page in its own right — the empty one a `mismatch` against it asserts the
    # test does NOT look like. WPT's own blank reference is vendored, and rendering that puts both
    # sides of the comparison through the same painter.
    rel = BLANK_REFERENCE if rel == 'about:blank'
    visit_page(rel) do |s|
      ready = await_ready(s, 'reftest-wait', REFTEST_WAIT_FRAMES) == :ready
      {png: painted(s, rel), ready: ready}
    end
  end

  # The page `rel` visited in a fresh browsing context of the reftest viewport, for the block to look at.
  def visit_page(rel)
    origin = origin_for(rel)
    drop_session! if origin
    prepare_session!
    s = session
    s.current_window.resize_to(*REFTEST_VIEWPORT)
    s.visit(origin ? "#{origin}/#{rel}" : "/#{rel}")
    yield s
  ensure
    drop_session! if origin
  end

  def painted(s, rel)
    s.driver.browser.screenshot_png(full: false) || raise("the painter produced no rendering for #{rel}")
  end

  # Step the page's event loop until it is ready to be looked at, `frames` of them at most: loaded, and its root without
  # the class `wait` that says "not yet" — what wptrunner's own wait does (tools/wptrunner/wptrunner/executors/test-wait.js
  # at web-platform-tests/wpt 864e30c49c13). Two animation frames before each look (`wait_paints`; its
  # `document.fonts.ready` wait is the one after `load`), and a `TestRendered` event at the root the first time the class
  # is still there: what a test waits for to change what has been painted. Answers :ready, or what it was still at —
  # :loading, :waiting.
  # (…those frames matter to a face first used by what the page drew last: cdata-001's Ahem, set on a container filled
  # only as `fonts.ready` fulfils, begins loading at the first of those renderings, and is otherwise captured in its
  # fallback.)
  def await_ready(s, wait, frames)
    told = false
    at   = :loading
    frames.times do
      frame = s.driver.run_event_loop_frame(FRAME_MS)
      # (…a worker's or a fetch's thread given the time to run: `run_one`)
      Capybara::Simulated.pause 0.001 if frame['async']
      at = page_at(s, wait)
      next if at == :loading || (told && at == :waiting)
      paint_frames s
      at = page_at(s, wait)
      return at if at == :ready
      next if told
      told = true
      s.driver.peek_script("document.documentElement.dispatchEvent(new Event('TestRendered', {bubbles: true})), null")
    end
    at
  end

  # (…a test may REMOVE documentElement, Document-documentElement-remove-clears-content: no root, nothing to wait for)
  def page_at(s, wait)
    s.driver.peek_script(<<~JS).to_sym
      document.readyState !== 'complete' ? 'loading' : document.documentElement?.classList.contains('#{wait}') ? 'waiting' : 'ready'
    JS
  end

  # (…each a rendering of the page, which lays it out: the driver lays out only as something reads)
  def paint_frames(s)
    REFTEST_SETTLE_FRAMES.times do
      s.driver.peek_script('document.documentElement && document.documentElement.offsetHeight')
      s.driver.run_event_loop_frame(FRAME_MS)
    end
  end

  # --- Crashtests --------------------------------------------------------------

  # Why a crashtest failed, each the name of its one pseudo-subtest. (An engine crash V8 or Rust cannot be caught at ends
  # the process, and the run with it; a driver exception is the file's HARNESS_ERROR, as any other test's.)
  CRASHTEST_FAILURES = {
    loading:  '[crashtest] never loaded',
    waiting:  '[crashtest] never dropped test-wait',
    panicked: '[crashtest] engine panicked',
    declined: '[crashtest] layout declined'
  }.freeze

  # Run a crashtest: "The test passes if the load event is reached, and the browser finishes painting, without
  # terminating" — once the root has dropped `class=test-wait`, where it has it
  # (https://web-platform-tests.org/writing-tests/crashtest.html). What the page itself says — an uncaught error, a
  # harness it includes — is no part of it. A panic the engine caught is a crash, and so is a page the walk declines,
  # which is not laid out at all.
  def run_crashtest(rel)
    panics  = Capybara::Simulated::Native.panics
    failure = visit_page(rel) {|s|
      # (…the test's own page, not an error's in its place, which would load as well)
      raise "answered #{s.status_code}" unless s.status_code == 200
      at = await_ready(s, 'test-wait', source_of(rel).match?(LONG_TIMEOUT) ? DRAIN_MAX_STEPS * 6 : DRAIN_MAX_STEPS)
      painted s, rel if at == :ready
      declines = LayoutDeclines.of(s.driver)
      if    Capybara::Simulated::Native.panics > panics then [:panicked, 'its message is on stderr']
      elsif at != :ready                                then [at, "still #{at} after the frame budget"]
      elsif declines                                    then [:declined, declines]
      end
    }
    failure ? pseudo_result(CRASHTEST_FAILURES.fetch(failure[0]), failure[1]) : pseudo_result('[crashtest]', nil)
  rescue StandardError => e
    # (…as in run_one: the session may be in a bad state)
    drop_session!
    {completed: false, error: e.message}
  end

  # Set CSIM_REFTEST_DUMP=<dir> to write the two renderings of every failing
  # comparison, plus their pixel difference — the reftest counterpart of the
  # assertion message a harness test prints, and the only way to SEE what the gate
  # saw. Off by default, so an ordinary run writes nothing.
  def reftest_dump(rel, ref_rel, test_png, ref_png)
    dir = ENV['CSIM_REFTEST_DUMP'].to_s
    return if dir.empty?
    FileUtils.mkdir_p(dir)
    base = File.join(dir, "#{rel.tr('/', '_').sub(/\.\w+\z/, '')}--#{File.basename(ref_rel, '.*')}")
    File.binwrite("#{base}.test.png", test_png)
    File.binwrite("#{base}.ref.png", ref_png)
    a = Raster.new(test_png)
    b = Raster.new(ref_png)
    return unless a.width == b.width && a.height == b.height
    File.binwrite("#{base}.diff.png", a.difference_png(b))
  end

  # `<link rel="match|mismatch" href>` — the references this test is judged against,
  # as (operator, root-relative path) pairs in document order.
  def reftest_refs(rel)
    parse_reftest_refs(source_of(rel), File.dirname(rel))
  end

  # The `<link>` grammar itself, over the head text and the test's directory (hrefs
  # are relative to it). Kept separate from the file read so spec/wpt_reftest_spec.rb
  # can pin the parse without a vendored file standing behind every case. An XML
  # document's link is an XHTML one however its tag is prefixed (`<h:link …/>` in an
  # SVG reftest), as TESTHARNESS_SCRIPT's script is.
  def parse_reftest_refs(head, dir)
    strip_html_comments(head).scan(/<(?:[\w.-]+:)?link\b([^>]*\brel\s*=\s*["']?(?:match|mismatch)\b[^>]*)>/i).flatten.filter_map {|attrs|
      href = attr_value(attrs, 'href')
      next if href.nil?
      op = attrs.match?(/\brel\s*=\s*["']?mismatch\b/i) ? '!=' : '=='
      # A QUERY is part of the reference — eight of the transform-interpolation tests point at one
      # reference with `?rotate` / `?scale` / … and the page draws a different list for each. It
      # rides along with the path (the runner serves it, and `ref_path` strips it to find the file).
      next [op, href] if href == 'about:blank'
      path, _, query = href.partition('?')
      [op, File.expand_path(path, File.join('/', dir)).delete_prefix('/') + (query.empty? ? '' : "?#{query}")]
    }
  end

  # A `<link rel=match>` inside a COMMENT is not a link — one vendored test carries its reference
  # that way, and reading it made a file WPT does not treat as a reftest into a permanently failing
  # one.
  def strip_html_comments(text)
    text.gsub(/<!--.*?-->/m, '')
  end

  # The FILE a reference names, without the query that selects what it draws.
  def ref_path(ref_rel)
    ref_rel.split('?', 2).first
  end

  # One HTML attribute's value, written the way tests actually write it —
  # double-quoted, single-quoted, or bare. Bare is common in a reftest head
  # (`<link rel=match href=foo-ref.html>`), and reading it as absent would leave
  # the test silently unmeasured.
  def attr_value(text, name)
    m = text.match(/\b#{name}\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))/i)
    m && (m[1] || m[2] || m[3])
  end

  # `<meta name="fuzzy" content="maxDifference=0-2;totalPixels=0-100">` — the anti-aliasing-level
  # noise the test itself declares acceptable, as an inclusive RANGE per bound. Parsed the way
  # WPT parses it (tools/manifest/sourcefile.py): a bound may be NAMED or positional
  # (`content="0-5;0-245"` is maxDifference then totalPixels — six vendored files write it that
  # way), and a bare number is the degenerate range N-N, not 0-N.
  #
  # A `ref.html:` prefix scopes the fuzz to one reference. We take the bounds and drop the scope,
  # which is exact for the whole corpus: no vendored file carries more than one `<meta name=fuzzy>`
  # and none of them scopes it. With two scoped annotations it would be wrong in both directions,
  # so revisit here if one ever appears.
  def reftest_fuzzy(rel)
    parse_reftest_fuzzy(source_of(rel))
  end

  def parse_reftest_fuzzy(head)
    meta = head[/<meta\b[^>]*\bname\s*=\s*["']?fuzzy\b[^>]*>/i]
    raw  = meta && attr_value(meta, 'content')
    # `rpartition`, like WPT's `rsplit(":", 1)`: everything before the last colon is the reference
    # the annotation is scoped to.
    spec       = raw.to_s.rpartition(':').last
    positional = %w[maxDifference totalPixels]
    bounds     = {'maxDifference' => [0, 0], 'totalPixels' => [0, 0]}
    spec.split(';').each do |part|
      name, sep, value = part.partition('=')
      if sep.empty?
        value = name
        name  = positional.shift
      else
        name = name.strip
        positional.delete(name)
      end
      next unless bounds.key?(name)
      low, dash, high = value.strip.partition('-')
      bounds[name] = dash.empty? ? [low.to_i, low.to_i] : [low.to_i, high.to_i]
    end
    {max_difference: bounds['maxDifference'], total_pixels: bounds['totalPixels']}
  end

  # The behavioural-conformance allowlist is split across two files: the in-scope
  # backlog (wpt_expected_failures.yml — bare name lists, the roadmap) and the
  # earned out-of-scope failures (wpt_out_of_scope.yml — {name, reason} lists, a
  # deliberate non-goal per CLAUDE.md rule 1). The gate is symmetric over the
  # UNION: a non-PASS subtest listed in NEITHER turns red, and a listed subtest
  # that now passes turns red regardless of which file it's in. `expected` returns
  # that merged view per file — a name multiset, or the HARNESS_ERROR sentinel.
  def expected
    @expected ||= begin
      in_map  = load_yaml_map(EXPECTED_PATH)
      out_map = out_of_scope
      (in_map.keys | out_map.keys).each_with_object({}) do |rel, merged|
        iv = in_map[rel]
        out_names = out_subtest_names(rel)
        # HARNESS_ERROR is a whole-file sentinel (the harness never completed). It
        # may be listed in EITHER file — in-scope (a gap to fix) or out-of-scope
        # (an earned non-goal, e.g. a target=_blank test that hangs without a real
        # multi-window model), the latter as a single {name: HARNESS_ERROR} entry.
        merged[rel] = (iv == HARNESS_ERROR || out_names.include?(HARNESS_ERROR)) ? HARNESS_ERROR : Array(iv) + out_names
      end
    end
  end

  # Raw out-of-scope map: rel => [{ 'name' =>, 'reason' => }, …]. Exposed so the
  # regen script can preserve each kept entry's reason across regenerations.
  def out_of_scope
    @out_of_scope ||= load_yaml_map(OUT_OF_SCOPE_PATH)
  end

  # Out-of-scope subtest names for a file, with multiplicity (reasons dropped).
  def out_subtest_names(rel)
    Array(out_of_scope[rel]).map {|e| e.is_a?(Hash) ? e['name'] : e }
  end

  # Reason tag marking a WICG / pre-standard out-of-scope entry. Such an entry is
  # excused like a `.tentative` test, but its path carries no ratification signal.
  WICG_REASON_TAG = '[WICG]'

  # WICG out-of-scope entries that may have STANDARDIZED. A `.tentative` test signals
  # ratification by losing its suffix (the path changes → it re-enters as a fresh
  # in-scope failure); a WICG-tagged entry with an ordinary filename can't. So judge by
  # the test's own `<link rel=help>`: when none of its help links reference WICG anymore,
  # the proposal has likely moved to a standards body — surface it for re-audit (the
  # self-healing analogue). A test with no such link (an `.any.js`) goes by the `spec:` of its
  # directory's META.yml (`directory_specs`). Returns rel => [hrefs] for each drifted entry.
  def wicg_drift
    out_of_scope.each_with_object({}) do |(rel, entries), drift|
      next unless Array(entries).any? {|e| e.is_a?(Hash) && e['reason'].to_s.include?(WICG_REASON_TAG) }
      path = File.join(ROOT, rel)
      next unless File.exist?(path)
      helps = File.read(path).scan(/<link\b[^>]*>/i)
                  .select {|tag| tag.match?(/\brel\s*=\s*["']?[^"'>]*\bhelp\b/i) }
                  .filter_map {|tag| tag[/\bhref\s*=\s*["']([^"']+)["']/i, 1] }
      helps = directory_specs(File.dirname(rel)) if helps.empty?
      next if helps.empty?                          # nothing to judge by — leave it
      next if helps.any? {|h| h.match?(/wicg/i) }   # still references WICG → still pre-standard
      drift[rel] = helps
    end
  end

  # The spec the META.yml of a directory, or the nearest above it, names: [href], or none — a suite's own (`IndexedDB/`)
  # not asked, which is of the whole of it and says nothing of a proposal tested among the rest.
  def directory_specs(dir)
    @directory_specs ||= {}
    @directory_specs[dir] ||= if dir.include?('/')
      Array(load_yaml_map(File.join(ROOT, dir, 'META.yml'))['spec'] || directory_specs(File.dirname(dir)))
    else
      []
    end
  end

  def load_yaml_map(path)
    File.exist?(path) ? (YAML.safe_load_file(path) || {}) : {}
  end

  # Multiset difference: the elements of `a` left over after removing one
  # occurrence per element of `b`. Used so duplicate subtest names (WPT loop /
  # generated tests reuse names) are compared with multiplicity — `Array#-`
  # would collapse `["X","X"] - ["X"]` to `[]` and hide a second same-named
  # failure.
  def multiset_minus(a, b)
    counts = b.tally
    a.reject {|x| counts[x].to_i.positive? && counts[x] -= 1 }
  end
end
