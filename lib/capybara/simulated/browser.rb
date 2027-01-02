# frozen_string_literal: true

require 'date'
require 'fileutils'
require 'json'
require 'net/http'
require 'openssl'
require 'rack/mock'
require 'set'
require 'socket'
require 'thread'
require 'time'
require 'uri'
require 'zlib'
require_relative 'bytes_lru'
require_relative 'errors'
require_relative 'report_delivery'
require_relative 'stack_resolver'
require_relative 'trace'
require_relative 'v8_runtime'
require_relative 'webauthn'
require_relative 'env'

module Capybara
  module Simulated
    # The driver's own pauses — a thread of its own yielded to, a poll between two steps it takes itself — are no time
    # of the page's: `Kernel#sleep` as it was before the hook a test's sleep passes through (`SleepHook`, driver.rb).
    WALL_SLEEP = Kernel.instance_method(:sleep)
    def self.pause(seconds) = WALL_SLEEP.bind_call(self, seconds)

    # A script that did not finish in the time it has — an asynchronous one that never called its callback, one whose promise
    # never settled — as Selenium's and Cuprite's ScriptTimeoutError say of one.
    class ScriptTimeoutError < StandardError; end

    class Browser
      # Fallback origin for `visit('/foo')` and friends when no current
      # page is loaded yet. Track Capybara's idea of the test server
      # (`app_host` if set, else explicitly-configured `server_host` /
      # `server_port`) so the host header reaching the Rack app matches
      # what host-specific helpers expect — Discourse's
      # `setup_system_test` sets `SiteSetting.force_hostname =
      # Capybara.server_host` / `port = Capybara.server_port`, and the
      # request-tracker specs assert `event[:url] ==
      # Discourse.base_url_no_prefix + path`, which derives from the
      # same SiteSetting pair. We only consult `server_host` when it
      # was *explicitly* set: Capybara's getter returns `'127.0.0.1'`
      # when unset, but Rack::Test's hardcoded default origin is
      # `www.example.com` and capybara's own shared specs hard-code
      # that literal — fall back to it when no suite-side configuration
      # is in play.
      # (…the stand-in for the app's own server on 127.0.0.1, a secure context as that is: url_ops.rs `LOOPBACK_STAND_IN`)
      def self.default_host_stands_in? = !::Capybara.app_host && ::Capybara.server_host == '127.0.0.1'
      def self.default_host
        return ::Capybara.app_host if ::Capybara.app_host
        host = ::Capybara.server_host
        return 'http://www.example.com' if host == '127.0.0.1'
        # (…an IPv6 address bracketed, as a URL's host is)
        host = "[#{host}]" if host.to_s.include?(':') && !host.to_s.start_with?('[')
        port = ::Capybara.server_port.to_i
        port > 0 ? "http://#{host}:#{port}" : "http://#{host}"
      end

      # The font files made of fetched fonts' bytes, by their digest — content-addressed, so every session's, for the
      # process (http_cache.rs `FontFiles`).
      @@font_files = Native::FontFiles.new

      # Opt-in: capture each request's author header names verbatim on the Rack env
      # (`csim.raw_request_headers`) so the WPT .py-handler harness can replay them with
      # exact casing / token chars (inspect-headers / echo-headers). OFF for real app
      # traffic — nothing there consumes the list, so it would only allocate per request.
      @@capture_raw_request_headers = false
      def self.capture_raw_request_headers
        @@capture_raw_request_headers
      end
      def self.capture_raw_request_headers=(v)
        @@capture_raw_request_headers = v
      end

      attr_writer :timers_active

      # The Driver's handle for the window this Browser backs (set right after
      # construction). Lets host fns name the source window of a cross-window
      # `postMessage` / `window.open` so the Driver can route to the target.
      attr_accessor :window_handle

      # Sticky window after timers finish: keep polling? true so a
      # setTimeout firing mid-loop doesn't drop Capybara's synchronize
      # before its own default_max_wait_time kicks in. Counted in poll
      # calls (not wall time) for determinism under GC/load pressure.
      # 1000 polls × Capybara's default 0.01 s retry_interval ≈ 10 s.
      POLLING_GRACE_POLLS = 1000
      # When `@timers_active` is true but `@runtime.settle_gen` hasn't
      # bumped in this many consecutive polls, treat the page as
      # observably idle and let Capybara's per-find timer give up. See
      # `polling?` for the full rationale. 300 polls ≈ 3 s at
      # Capybara's default 10 ms retry interval — long enough to ride
      # through brief async idle windows during Discourse's
      # ProseMirror editor boot (which sometimes pauses ~1 s mid-load
      # while a webpack chunk + Glimmer reconcile complete) while
      # still cutting the full 4 s wait on tests destined to fail.
      IDLE_SETTLE_POLLS = 300
      # Brief window after a Ruby-side navigate (context rebuild) so
      # Capybara's outer synchronize gets one retry against the new
      # context.
      POST_NAV_POLL_GRACE_POLLS = 10
      # How far, in ms, the page's clock may get ahead of the real one while something real is awaited (`outside_awaited?`)
      # before a wait's retries keep to it (`keep_to_real_time`). A second lets what an action set off — a debounce, the
      # nearest timer (`FF_HORIZON_MS`) — come at once all the same, and stays well within what a client allows its server's
      # heartbeat (Action Cable's: a ping each 3 s, the connection stale after 6).
      OUTSIDE_LEAD_MS = 1000
      # Deterministic virtual-clock model (replaces the old wall-sync, where each
      # tick advanced by REAL wall-elapsed and so coupled virtual time to JS/Ruby/GC
      # speed — a faster `visible_text` shifted WHEN debounces fired, e.g. Avo
      # actions_spec:464). Now each poll advances by a FIXED step; near-future
      # timers on an otherwise-idle page are fast-forwarded to (horizon-gated).
      #
      # 100 ms is empirically the floor that lets a "commit debounce scheduled
      # between two user actions" fire before the next action (Avo actions_spec:464's
      # ~50-75 ms field-commit flips at step 10/50, fixed at >=75). Group-A
      # transient-catch observability does NOT depend on this step — a find takes
      # none of it before it looks, only its round trip's few ms (`query_round_trip`),
      # so the pre-debounce state is observed regardless of step size, and a larger
      # step completes Group-B without losing Group-A. Clamped >=1 so a
      # `CSIM_POLL_TICK_STEP_MS=0` misconfig can't freeze the fixed-step path.
      POLL_TICK_STEP_MS = [(ENV['CSIM_POLL_TICK_STEP_MS'] || '100').to_i, 1].max
      # One animation frame (~60 Hz, whole ms — `run_loop_step` truncates). When a
      # poll advances the clock while the page has work runnable NOW (a rAF chain or
      # a timer burst), `tick_real_time` runs the advance in chunks this size so the
      # page's rendering runs at real-browser cadence (one render phase per frame),
      # not one `POLL_TICK_STEP_MS` super-frame — the same model the WPT drain uses.
      FRAME_STEP_MS = 16
      # Per-poll task-iteration cap, mirroring `RuntimeShared#run_loop_step`'s own
      # default — shared across the frame chunks of one poll so sub-stepping keeps
      # the same per-poll ceiling the single-step path had.
      RUN_LOOP_MAX_ITER = 10_000
      # The response an about:blank document reports: it came of none — HTML makes it with no fetch — so 200 and no
      # header, whichever way it was made: the window's first (one before any visit, a reset's, a new window's initial
      # one), a navigation's to it, the one a navigation that made no document leaves, a window `window.open` made.
      ABOUT_BLANK_RESPONSE = [200, {}.freeze].freeze
      # …and its URL, the one the page is at before any visit and after a reset (V8Runtime#init_page_realm), which no
      # navigation's commit recorded.
      ABOUT_BLANK_URL = 'about:blank'
      # Horizon-gated fast-forward: when the page is observably idle (no timer due
      # now, no background IO) but a timer is parked within this horizon, jump the
      # virtual clock straight to it instead of waiting ~delay/step polls. A timer
      # farther out (ahoy 1000 ms, session-timeout, analytics) is LEFT parked. 600
      # clears every legit must-fire wait (Backburner/DTextField 500, refetch/chart
      # <=200, image-grid 64) while staying BELOW ahoy's 1000. `=0` disables FF →
      # pure deterministic fixed-step (the fallback model).
      FF_HORIZON_MS = (ENV['CSIM_FF_HORIZON_MS'] || '600').to_i
      # Transient guard: hold the page pre-debounce for this many consecutive idle
      # polls before allowing a fast-forward, so "catch the DOM before the 200 ms
      # debounce fires" tests (Discourse refetchForSearch / doubled-filter, Avo
      # filters) still observe the intermediate state across several polls.
      FF_TRANSIENT_GUARD_POLLS = (ENV['CSIM_FF_TRANSIENT_GUARD_POLLS'] || '6').to_i
      # The display the window lives on — the engine's (viewport.rs `SCREEN`), the page's `screen` and
      # its window's first `innerWidth` / `innerHeight`: the window starts filling it, `resize_to` moves
      # the viewport off it, and `maximize` / `fullscreen` restore it.
      SCREEN_SIZE = Native.screen_size.freeze
      SETTLE_DRAIN_MS = 32
      SETTLE_MAX_ITER = 10
      # How far a visit will step the virtual clock for its document's load (see await_document_load) — and how long it
      # will wait in real time for the image fetches its load waits on, a hung server left to a later drain.
      VISIT_LOAD_BUDGET_MS = 10_000
      VISIT_IMAGE_WAIT_S = 30
      # …and how many steps of nothing due later it takes before it lets go — work due now that the event loop does not
      # run: one held for the host, a testdriver action, a frame's response not yet in.
      VISIT_LOAD_STALLED_STEPS = 3
      # How long a session boundary (reset! / dispose) will wait for background
      # app-request threads to finish before abandoning them (see
      # drain_app_request_threads). Generous vs the normal ms-scale request.
      APP_REQUEST_DRAIN_BUDGET_S = 10
      # Per-`run_loop_step` task cap (its `maxIter`). Bounds a self-rescheduling
      # timer/microtask storm so one settle iter returns to Ruby; large enough
      # for the heaviest legit chain (Mastodon hydrate, Turbo stream batch).
      SETTLE_MAX_ITER_TASKS = 256
      # Backstop for the post-boot deferred-external-script drain: a dynamically
      # inserted external <script> runs async (setTimeout 0), so an app's chunk
      # loader chains many of them at boot. We pump only ALREADY-due tasks until the
      # pending count hits 0; this caps a pathological self-injecting loader.
      BOOT_SCRIPT_DRAIN_MAX_ITER = 300
      # Post-user-action virtual-clock advance. Default 0 — the
      # clock moves by the steps Capybara's outer poll loop and the
      # page's own waits take (the fixed-step clock: `POLL_TICK_STEP_MS`,
      # fast-forwarded across idle gaps), so debounced chains complete
      # naturally during polling without being pre-emptively flushed
      # past the transient window real-browser tests rely on.
      #
      # `CSIM_USER_ACTION_DRAIN_MS=600` restores the old burst
      # behaviour: post-action, drain everything due in the next
      # 600 ms of virtual time before returning. Costs that transient-
      # state observability; recovers the ~5-10 % wall on action-heavy
      # suites where Capybara would otherwise poll N times to catch a
      # single debounce.
      USER_ACTION_DRAIN_MS = (ENV['CSIM_USER_ACTION_DRAIN_MS'] || '0').to_i
      # Sent on every driver-originated Rack call — the engine's (navigator.rs `USER_AGENT`), the page's
      # `navigator.userAgent` too: it leads with `Mozilla/5.0` so server-side bot detectors (ahoy_matey's
      # `Browser.new(ua).bot?`) treat us as a real client. `REMOTE_ADDR` has to be a non-empty, parseable
      # IP — Devise's `trackable` mixin runs `IPAddr.new(request.remote_ip)` during `set_user`/sign-in,
      # and an empty string trips `IPAddr::AddressFamilyError`.
      USER_AGENT = Native.user_agent.freeze
      # Approximate Chrome's resolution: when connecting to `localhost`,
      # Linux glibc returns IPv6 (::1) first and the server sees the
      # client at `::1`; for any literal IP (or a non-localhost name),
      # the server keeps IPv4. Match that so Discourse system specs
      # (`expect(event[:ip_address]).to eq('::1')`) line up with what
      # they would see under selenium.
      REMOTE_ADDR_IPV4 = '127.0.0.1'
      REMOTE_ADDR_IPV6 = '::1'
      def self.remote_addr_for(host)
        bare = host.to_s.downcase.sub(/:\d+\z/, '').sub(/\A\[(.+)\]\z/, '\1')
        bare == 'localhost' ? REMOTE_ADDR_IPV6 : REMOTE_ADDR_IPV4
      end

      def mime_type_for_path(path)
        Rack::Mime.mime_type(File.extname(path.to_s), '')
      end

      def initialize(app, driver: nil, cookie_jar: nil, auth_cache: nil, local_storage: nil, session_partition: nil, sw_partition: nil, all_hosts_local: nil,
                     external_network: false, client_space: '', window_number: 0, http_cache: Native::HttpCache.new)
        @app                          = app
        # The HTTP cache (RFC 9111) `rack_fetch` stores in and answers from: the session's, every window's — a browser
        # profile's, which keeps it across `reset!` as Chrome and Firefox keep theirs across Capybara's (Driver#http_cache).
        @http_cache                   = http_cache
        @driver                       = driver
        @all_hosts_local_override     = all_hosts_local
        # Whether a request of a host the app does not serve goes to the network — off by default, a network error — or of
        # which hosts (`host` or `host:port`, downcased): the driver's `external_network:`, `network_refused?`.
        @external_network             = external_network.is_a?(Array) ? self.class.external_network_hosts(external_network) : external_network == true
        @browsing_context_group       = Native::BrowsingContextGroup.new
        # (…the thread the window's isolate is driven on: a worker's thread waiting on another worker touches nothing of
        # the window's — `await_worker_reply`)
        @main_thread                  = Thread.current
        # The page's joint session history, its frames' with it, and what a replay of each entry sends and restores
        # (session_history.rs) — made before the runtime, whose realms are told it.
        @session_history              = Native::SessionHistory.new
        @runtime                      = V8Runtime.new(self)
        # The wall-sync escape hatch, cached at construction (CLAUDE.md rule 3 — the env is fixed
        # for the session).
        @clock_wall                   = Simulated.env_flag?('CSIM_CLOCK_WALL')
        # Real browsers yield control between asynchronous URL
        # transitions (XHR-driven model loads, then `replaceWith` to a
        # child route), so Capybara polls catch the intermediate URL —
        # e.g. Discourse's `/wizard` → `/wizard/steps/setup` flow holds
        # at `/wizard` while `Wizard.load()` runs. Our env drains
        # microtasks synchronously and only the final URL is reachable
        # by the time Ruby regains control. Queue URLs we transitioned
        # through (`note_url_changes`); `current_url` shifts one out per
        # call so a polling `assert_current_path` walks the same set the
        # real browser would have observed.
        @recent_urls                  = []
        @recent_urls_last_push_at     = nil
        # The URL the page was at when the current user-action drain began.
        # It's the *starting point* of the action, not an intermediate the
        # action transitioned through, so a pushState/replaceState back to a
        # fresh URL during the drain (a Turbo Drive Visit triggered by the
        # action) must NOT queue it into `@recent_urls` — otherwise a one-shot
        # `current_url` read after the action returns the pre-action URL
        # instead of the navigated-to one (Avo filter `encoded_filters`).
        @action_url_baseline          = nil
        @held_back                    = nil
        # Cookies are origin-shared in real browsers — the Driver injects
        # the jars so aux windows (per-window VMs) see the same auth state
        # as the primary. Tests without a Driver (gem-internal callers)
        # get fresh jars. (localStorage's shed likewise, below.)
        @cookie_jar                   = cookie_jar    || Native.cookie_jar_new
        # HTTP Basic authentication entries (http_auth.rs), by origin: once credentials authenticate an origin, the UA
        # sends them pre-emptively for later credentialed requests to it (RFC 7617 §2.2), so a Basic-auth resource loads
        # without re-challenging. Session-scoped (cleared on reset) and Driver-injected like the cookie jar, so
        # target=_blank aux windows share one session's auth state (a real browser shares it across a session's tabs).
        @auth_cache                   = auth_cache     || Native.http_auth_new
        # localStorage and sessionStorage: storage sheds in the engine (storage_areas.rs), an area per storage key
        # (origin and top-level site) — the session's (the Driver's, every window's) and this top-level browsing context's own.
        @local_storage                = local_storage || Native.storage_partition_new
        @local_storage_owned          = local_storage.nil?
        # IndexedDB, Cache Storage and the system clipboard are the session's too: its partition of the engine's
        # registries (idb_databases.rs, cache_storage.rs, system_clipboard.rs), every window's and worker's.
        @session_partition            = session_partition || Native.session_partition_new
        @session_partition_owned      = session_partition.nil?
        # …and the space this window's environment ids are minted in (worker_host.rs `client_id`): '' for the session's
        # first window, `w<n>-` for each one after — a context's id unique in the session, whose lock
        # managers (web_locks.rs) every window's realms share.
        @client_space                 = client_space
        # …and its number in the session (the driver's: Driver#browser_of_window), which the session's number for each
        # of its realms carries (`sw_realm_key`) — 0 the session's first window's.
        @window_number                = window_number
        @session_storage              = Native.storage_partition_new
        @session_history.session_storage = @session_storage
        @sticky_headers               = {}
        # (…the response its first document — an about:blank before any visit — reports)
        record_response(*ABOUT_BLANK_RESPONSE)
        @timers_active                = false
        # The WPT runner serves EVERY host through one in-process Rack app (the
        # wptserve catch-all), so cross-origin test fixtures are genuinely local
        # there. Setting this makes `reaches_app?` true for all hosts, so a
        # cross-origin request is served by @app.call directly (no failing
        # net_http_fetch). Apps leave it off: another host's request goes to the
        # network first. The Driver captures this at session-construction time (when the
        # WPT runner has the env set) and passes it to EVERY window it builds, so an aux
        # window opened LATER — after the runner restored the env — still inherits it.
        # nil override (a stand-alone Browser) falls back to the live env check.
        @all_hosts_local              = @all_hosts_local_override.nil? ? Simulated.env_flag?('CSIM_LOCAL_ALL_HOSTS') : @all_hosts_local_override
        loopback_stand_in?
        # Handle IDs are per-Context integer sequences: a handle from
        # a pre-rebuild context could collide with a fresh node's id
        # in the new context. Node captures this on construction;
        # `check_stale` rejects on mismatch.
        @context_gen                  = 0
        # A document booted whose load-time navigations no driver action's end has taken yet (`take_load_navigations`).
        @load_navigations_due         = false
        @taking_load_navigations      = false
        @find_cache_dirty             = true
        @find_cache_kind              = nil
        @find_cache_arg               = nil
        @find_cache_ctx               = nil
        @find_cache_realm             = nil
        @find_cache_value             = nil
        @document_handle              = 0
        # `within_frame` state. `@current_realm_id` is the V8 context id of the
        # active frame realm (nil = the main document); `@frame_stack` records
        # the enclosing realms so `switch_to_frame(:parent)` can pop one level,
        # each with its frame's navigable, which the scope follows to the realm
        # a navigation replaced it with (`follow_frame_scope`).
        # DOM / node / query ops route through `dom_call`, which dispatches to
        # this realm. nil is the steady state, so the routing is one nil-check.
        @current_realm_id             = nil
        @frame_stack                  = []
        # …and the top-level traversable they are rooted in: the page (nil), or a window `window.open` made in this isolate
        # whose realm the driver addresses (`in_window`, RealmWindow) — `switch_to_frame(:top)` back to its document.
        @top_realm_id                 = nil
        # …and the scopes `in_window` / `in_top_context` set aside while another runs, `[top, current, frames]` each.
        @saved_scopes                 = []
        @read_owes_tick               = false
        # (…and the time the reads since the last query took: `read_round_trip`)
        @round_trips_owed_ms          = 0
        # (…and a matcher's sleep before its next try, where one is to come — `:owed` the page a step, or `:free`: `retry_wait?`)
        @retry_sleep                  = nil
        # (…and what a pass of the plan queue left: `take_planned`)
        @plans_left                   = false
        @last_read_handle             = nil
        @last_state_read_handle       = nil
        @last_state_reader            = nil
        @polling_grace                = nil
        # (…the settle generation a wait last sampled, by the realm whose document it was of: `polling?`)
        @last_polled_gens             = {}
        @idle_settle_polls            = 0
        # (…the requests the page's scripts made, how many a wait last saw, and, since the last action or navigation, when
        # each was last made and how long after the time before, and until when the page counts as polling: `note_asked`)
        @asks                         = 0
        @asks_polled                  = 0
        @asked                        = {}
        @polls_until                  = 0.0
        # (…and the page's clock and the real one where the first was last level with the second: `keep_to_real_time`)
        @level_clock                  = 0.0
        @level_real                   = 0.0
        # (…and the clock as a matcher last looked at the page or slept: `retry_wait?`)
        @clock_at_look                = nil
        @ticking                      = false
        @event_loop_running           = false
        @cors_preflight_cache         = Native.cors_preflight_cache_new
        # Per-test action trace. `@trace` is the live recorder; `reset!`
        # moves it to `@pending_trace` so an after-hook running after
        # session reset still has access. `@trace_mode` is cached at
        # construction so `record_action`'s hot path doesn't pay an
        # ENV lookup.
        #
        # `CSIM_TRACE=off|on-failure|full` (default `on-failure`):
        # - `off`       — no recording at all; `record_action` early-exits.
        # - `on-failure` — record kind/url/console/network in-memory;
        #                  snapshot `dom_after` only on action error.
        # - `full`      — record + snapshot DOM after every action
        #                 (debug-heavy).
        # File output is orthogonal — `CSIM_TRACE_DIR=path` makes the
        # test-runner hook persist the trace JSON there; unset means
        # in-memory only (no files written without explicit opt-in).
        @trace            = nil
        @pending_trace    = nil
        @recording_action = false
        @trace_mode       = parse_trace_mode(ENV['CSIM_TRACE'])
        # EventSource (SSE) — per-Browser handle counter, background
        # reader threads, and a thread-safe Queue of parsed events
        # awaiting delivery into the VM. Threads do the long-lived
        # HTTP read; the main thread polls the Queue in `settle` and
        # dispatches via `deliverEventSourceEvents`.
        # A worker's source rides the same machinery from its own thread, its reader's events into the worker's inbox
        # (WorkerSink) — so the id counter and the registries are taken under `@event_source_lock`.
        @event_source_seq     = 0
        @event_source_threads = {}
        @event_source_workers = {}   # id → the handle of the worker that opened it (none: the window's)
        @event_source_realms  = {}   # id → the realm whose source opened it (a window's: 0 the page's; main thread)
        @event_source_lock    = Mutex.new
        @event_source_queue   = Thread::Queue.new
        # WebSocket — per-Browser handle counter, background frame-reader
        # threads, the csim-side socket end of each connection (for writing
        # client→server frames), and a Queue of lifecycle / message events
        # awaiting delivery into the VM. Same model as SSE: the reader thread
        # does the blocking socket read; the main thread drains the Queue in
        # `settle` and dispatches via `deliverWebSocketEvents`. The
        # connection rides the in-process `rack.hijack` socket Action Cable
        # (and any Rack WebSocket middleware) takes over.
        # A worker's WebSocket rides the same machinery from its own thread, its reader's events into the worker's inbox
        # (WorkerSink) — so the id counter and the registries below are taken under `@websocket_lock`.
        @websocket_seq        = 0
        @websocket_threads    = {}
        @websocket_sockets    = {}   # id → csim's end of the connection (WsEnd)
        @websocket_app_sockets = {}  # id → the app's hijack end (closed on reset where the app left it open)
        @websocket_workers    = {}   # id → the handle of the worker that opened it (none: the window's)
        @websocket_realms     = {}   # id → the realm whose document opened it (a window's: 0 the page's)
        @websocket_lock       = Mutex.new
        @websocket_queue      = Thread::Queue.new
        @websocket_queue_head = nil   # one-slot buffer for an event hold_for_ws_close parked ahead of the queue
        # In-flight `ws.close()` handshakes: hold the virtual clock until the reader surfaces the
        # server's echoed close frame (a `__close` event) so a test awaiting `onclose` can't have
        # its virtual-timeout outrun that real off-thread reply. The sockets whose close is in flight, by id: added in
        # ws_close, removed as deliver_websocket_events delivers each one's terminal event — and as a navigation of the
        # page drops its document's sockets, those of the windows it keeps still held. See hold_for_ws_close (its budget
        # `ClockHolds::SOCKET_CLOSE`).
        @ws_closing           = Set.new
        # Hijacked-XHR delivery — per-Browser handle counter,
        # background threads, and a Queue of completed responses for
        # Rack calls where the middleware used `rack.hijack` to hold
        # the connection open (the contract `message_bus`'s long-poll
        # uses to push publishes immediately rather than waiting for
        # the next client poll). Same shape as SSE: the thread reads
        # the hijacked pipe; main settle drains the Queue and
        # dispatches via `deliverHijackedFetches`.
        @hijack_fetch_seq     = 0
        @server_slept         = 0.0
        @hijack_fetch_threads = {}
        @hijack_fetch_queue   = Thread::Queue.new
        # (…each hijacked fetch's URL, credentials mode, cookie context and realm, which its delivery answers by)
        @hijack_fetch_contexts = {}
        # Web Workers — per-Browser handle counter, per-worker
        # {thread, inbox} pair, and a shared outbox the main settle
        # drains via `deliverWorkerMessages`. Each worker
        # thread owns its own V8 Context (real isolate);
        # cross-isolate messaging is JSON-marshalled.
        @worker_seq    = 0
        @workers       = {}
        # (…the network it emulates: online, its uploads let through — #online=, #slow_uploads=)
        @offline       = false
        @uploads_held  = false
        # …and what of a service worker job a worker's thread leaves to the main one (`run_sw_job_events`), in a queue of its
        # own: a window waiting in place for that worker's answer takes it, and none of what the outbox holds, which waits
        # for the window's next step.
        @sw_job_events = Thread::Queue.new
        # …and, while a window waits so, nothing of its realms able to run, what they are told meanwhile (`sw_tell_realms`).
        @sw_waiting_in_place = false
        @sw_realm_tells = []
        # What the workers owe this window and what it streams, races, awaits and holds its clock for across their threads
        # — the engine's (worker_host.rs `WorkerHost`), counted with no lock: the plain messages posted to a worker that it
        # may answer (`POSTED`: `polling?` stays true while one is outstanding, so long-running compute isn't starved by the
        # settle_gen idle gate), a BroadcastChannel post's `bcack` (`BROADCAST`: kept apart from those, a listen-only worker
        # never answering a broadcast), a client's message's `swack` (`MESSAGE`: a service worker answers a postMessage with
        # no reply of its own), a controlled fetch's response or its stream's last frame (`FETCH`), a worker still running
        # its first script (`BOOTING`) or a message's handler (`BUSY`); the streamed responses still open, by the worker that
        # streams each; a race-network-and-fetch-handler route's network legs; the replies a thread waits for in place (a
        # controlled worker's main script's fetch, a navigation's); the clock holds' budgets; and the client ids this
        # window's realms adopted.
        @worker_host = Native::WorkerHost.new(@client_space)
        # …and how long the event loop holds its clock for a reply in flight its JavaScript cannot see — a fetch's from a
        # service worker, a message's ack, a socket's echoed close — a budget per kind spent once across its steps: the
        # engine's (clock_holds.rs).
        @clock_holds = Native::ClockHolds.new
        # SW navigation-interception state. The session's registrations and service workers live in
        # the engine's registry (sw_registry.rs), partition `@sw_partition`: each registration's
        # versions (which every realm's registration objects read), whether a Register job made it
        # (clients.claim()'s longest-registration-wins check runs against registrations, not
        # workers: a longer scope merely REGISTERED, its first worker still installing, must
        # already shield a client from a shorter scope's claim — claim-not-using-registration
        # "longer-matched"), the worker activating it (Handle Fetch PARKS a functional event
        # against such a registration until activation completes — fetch-waits-for-activate: a
        # frame navigation defers its whole build, see frame_navigation_fetch /
        # swRetryDeferredNavs, a subresource fetch queues on the worker record, see
        # service_worker_controller_fetch / flush_sw_deferred_fetches), the one serving it (so a
        # navigation fetched Ruby-side — before the destination realm's JS exists — finds its
        # controlling SW), its updateViaCache mode and navigation preload state; and each worker's
        # script URL, type and state.
        # A navigation fetch is awaited SYNCHRONOUSLY (`WorkerHost#await_navigation`), off the
        # general outbox, keyed by a NEGATIVE id so it never mixes with client-fetch replies.
        # (…the session's partition, every window's: its registrations, jobs and clients each of a storage key, which a
        # window of the key reads wherever its page is; the workers the session's host's — `sw_host`)
        @sw_partition = sw_partition || Native.sw_partition_new
        # (The registry also holds, sw_registry.rs:
        # - the jobs: whose run is queued, what one running waits for (`run_job`);
        # - each version's lifecycle: whose next step is queued, what a step it took waits for (`step`);
        # - the registrations unregistered whose Clear Registration waits (`unregister`);
        # - whether a frame navigation waits on an activating registration (`retry_navs`).)
        # keepalive_start machinery: this window's session of the requests under way (keepalive.rs), and the answers
        # come for a realm's, `[id, realm, answer]`, until the window delivers them (`deliver_keepalives`). Survives
        # per-visit rebuilds by design.
        @keepalive_done    = []
        @keepalive_lock    = Mutex.new
        @keepalive_session = Native.keepalive_session_new
        # Images' fetches (`image_fetch_start`): made on threads of their own, a page's all at once as a browser makes them,
        # each one's result kept by number until its realm takes it (`deliver_image_fetches`) — `@image_fetch_done`
        # signalled as one finishes, which a visit whose load waits on them blocks on (`await_document_load`).
        @image_fetch_seq     = 0
        @image_fetch_results = {}
        @image_fetch_flights = {}
        @image_fetch_latest  = {}
        @image_fetch_lock    = Mutex.new
        @image_fetch_done    = ConditionVariable.new
        # Scripts' fetches (`script_fetch_start`): each one's slot, by number, until its realm takes it.
        @script_fetches     = {}
        # The last texts of classic scripts this window answered by number (`held_text_answer`).
        @held_texts         = {}
        # The memory cache of its documents, and the fetches of their requests under way (http_cache.rs `DocumentMemos`):
        # `asset_document_started`.
        @asset_memos        = Native::DocumentMemos.new
        # The timing of the module each thread has just taken for this window, until its realm files it
        # (`note_module_timing`).
        @module_timings     = {}.compare_by_identity
        # EVERY background thread that runs a Rack request into the host app (async
        # <img> loads, keepalive fetches) registers here via spawn_app_request_thread;
        # drain_app_request_threads joins them at the session boundary — see reset!
        # for the wedge this prevents.
        @app_request_threads = {}
        @app_request_lock    = Mutex.new
        # …the pages' reports to where their Content Security Policy says among them.
        @reports = ReportDelivery.new(spawn: method(:spawn_app_request_thread), send: method(:rack_fetch_request))
        # The navigations parked on an activating worker (navigate.rs `defer`), and those due to go on — each the
        # engine's navigation where it stands, with what its host steps read (`run_navigation`).
        @sw_deferred_navigations = []
        @sw_navigations_due      = []
        # …and those of frames whose response is yet to come in (`AwaitedNavigation`).
        @awaited_navigations     = []
        @requests_alone          = false
        @navigation_overtaken    = false
        @step_ends_at_plan       = false
        @step_cut                = false
        @documents_made          = 0
        # (The service-worker clients — every frame/window and worker client, what a service
        # worker's Clients and an opaque child's inherited controller read — are the engine's
        # registry's, partition `@sw_partition`: sw_note_client. Forgotten when the last worker exits.)
        # (`BOOTING` counts the workers whose initial script hasn't finished running yet: a worker that posts immediately
        # on spawn would leave `POSTED` at none, so `worker_pending?` would be false in the gap between spawn and that
        # first post, and settle would stop waiting before the message lands. `BUSY` counts the worker threads actively
        # PROCESSING a plain postMessage: one request yields MANY replies (progress updates and the final resolve), so
        # `POSTED` under-counts to none mid-handshake and settle would abandon a multi-round protocol — Tesseract's
        # createWorker load→loadLanguage→initialize→recognize, each a round-trip gated on a slow synchronous WASM step.)
        # The worker handle counter and the copy-on-write `@workers` are taken under this lock: a nested worker is made and
        # terminated on its parent's thread.
        @worker_init_lock = Mutex.new
        # This window's blob URL registry, the engine's (blob_registry.rs): what the blob URLs its contexts — its realms,
        # its workers' isolates, which see none of the page isolate's store (blob_urls.rs) — made resolve to, each
        # revoked as the context that made it goes; and the copies of a blob: document's booted here.
        @blob_window = Native.blob_window_new(@session_partition)
        # The byte store between the host and the page: a decoded image's bitmaps and a painted canvas's file cross as a
        # Ruby-side byte ID rather than a JSON base64 string, so peak JS heap stays flat.
        @transfer_buffer_lock = Mutex.new
        @transfer_buffers     = {}
        @transfer_buffer_seq  = 0
        # What the session's other windows post to a BroadcastChannel or change in localStorage, and this window's
        # workers post, for this window's documents — the engine's (window_mail.rs), which its isolate takes as tasks
        # of its event loop (`deliver_window_messages`).
        @mailbox              = Native::WindowMailbox.new(@session_partition, @local_storage)
      end

      # What the workers owe a window, the engine's (`@worker_host`) — asked of it by kind, a bit each — and the clock holds
      # (`@clock_holds`), each kind's budget CLOCK_HOLD_BUDGET of real time.
      WorkerHost               = Native::WorkerHost
      # How long a worker's thread waits on its inbox before it catches its clock up to the window's, and a window waits for
      # a worker's post at a time — the engine's (worker_records.rs POLL_INTERVAL).
      WORKER_POLL_INTERVAL     = WorkerHost::POLL_INTERVAL
      ClockHolds               = Native::ClockHolds
      OWED_FETCH               = 1 << WorkerHost::FETCH
      OWED_MESSAGES            = (1 << WorkerHost::BROADCAST) | (1 << WorkerHost::MESSAGE)
      OWED_REPLIES             = OWED_MESSAGES | OWED_FETCH
      OWED_WORK                = (1 << WorkerHost::BOOTING) | (1 << WorkerHost::BUSY)
      OWED_ANY                 = OWED_REPLIES | OWED_WORK | (1 << WorkerHost::POSTED)
      SW_REALM_TOKEN_BASE      = 1 << 40
      # Max wall time settle blocks on a worker thread's outbox per call while it processes an
      # inbound message / fetch (releasing the GVL so it runs). Bounded so a genuinely stuck worker
      # can't hang settle — the outer poll loop re-drives across calls. (…the lockstep's too: worker_records.rs)
      WORKER_ROUND_TRIP_BUDGET = WorkerHost::ROUND_TRIP_BUDGET
      # …and the time a worker's clock reads past its origin as its script begins: what starting it took — its agent made,
      # its script fetched, its global set up — the same every run, as no real time of the host's start of it is the
      # worker's (`run_worker`). A millisecond, under a browser's: a blob: worker's first `performance.now()` reads
      # 1.1-1.9 ms in Chrome, 2-3 ms in Firefox (measured 2026-12-21). What it posts first lands on its maker's clock no
      # earlier than its start, so a worker made on its predecessor's message has a time origin that far on: one step of
      # `now()`'s resolution, the value this was, put two workers made back to back one 0.1 ms tick apart, a difference a
      # double of epoch magnitude can read as 0.09985 (hr-time/clamped-time-origin.html, `current - prev > 0.1`).
      WORKER_START_MS = 1
      # (…and how long a worker still BOOTING is waited for, the engine's: worker_records.rs BOOT_GUARD)
      # …and how long a request awaited in place (a navigation's; `sw_direct_reply`: a sync XHR, a worker's main script or
      # import, a document's script) waits for its service worker's answer. Only a hang reaches this, the worker then ended:
      # `sw_direct_reply`'s request a network error — the worker's once asked, it may have fetched it already, or done what a
      # POST does — a navigation's the network's, as Chrome and Firefox have one given up on.
      # (…and how far, in the worker's own time, it lets it run on is the engine's: worker_records.rs ANSWER_VIRTUAL_MS)
      WORKER_ANSWER_GUARD      = 10.0
      # Max wall time an event-loop step holds the virtual clock for a reply its JavaScript cannot see — a fetch's from a
      # service worker, a message's ack, a socket's echoed close (`@clock_holds`) — spent once across the steps.
      CLOCK_HOLD_BUDGET        = 1.0
      # How long a navigation waits for an activating worker to activate in place (`sw_activation_awaited`), in the
      # session's virtual time — past it, the navigation is deferred until the worker activates — and, a hang guard
      # alone, in wall seconds: a worker's real work (a fetch its `activate` waitUntil awaits) takes wall time.
      SW_ACTIVATION_VIRTUAL_MS = 600_000
      SW_ACTIVATION_HANG_GUARD = 60.0
      WORKER_TERMINATE_GRACE   = 0.05
      # Max rounds `drive_worker_to_quiescence` runs before yielding back to the poll loop.
      # A message handler's async bring-up (Emscripten WASM init) settles in a handful of
      # microtask / 0 ms timer rounds; the cap only bites a worker that keeps rescheduling
      # a due timer, which the poll loop then continues to advance.
      WORKER_QUIESCE_MAX_ROUNDS = 256
      # Per-frame GVL yield (run_event_loop_frame) while a worker thread is alive, so it gets a clean
      # slice for cross-isolate work (message replies) instead of being starved by the
      # phase-1 spin. 0.3ms is the empirical floor for a deterministic cross-isolate transfer reply;
      # 0.5ms adds margin for machine variance while staying cheap (only paid on worker/SW files).
      WORKER_GVL_YIELD         = 0.0005
      # Client-realm handler for each streaming respondWith frame kind (see deliver_worker_messages
      # + sw-client.js). `fr_start` builds a ReadableStream-backed Response; `fr_chunk` enqueues;
      # `fr_close` / `fr_error` close / error the body stream.
      STREAM_FRAME_FNS = {
        fr_start: 'swFetchStreamStart',
        fr_chunk: 'swFetchStreamChunk',
        fr_close: 'swFetchStreamClose',
        fr_error: 'swFetchStreamError'
      }.freeze
      private_constant :WORKER_POLL_INTERVAL, :WORKER_ROUND_TRIP_BUDGET, :WORKER_START_MS, :WORKER_TERMINATE_GRACE, :WORKER_GVL_YIELD, :WORKER_QUIESCE_MAX_ROUNDS, :STREAM_FRAME_FNS

      # ── Capybara DSL surface ────────────────────────────────────

      # Address-bar navigation: no Referer, and relative paths resolve
      # against the host root (not the current page's directory).
      # `initiator:` is the document that caused this top-level navigation (the
      # one whose script planned another window's: Browser#navigation_initiator, session_history.rs `Initiator`) —
      # its site the navigation's Sec-Fetch-Site and its cookies' SameSite gate
      # measure from. A plain
      # driver-initiated visit has none (address-bar semantics, site 'none').
      # (…`user_activated` its source snapshot's transient activation: true for one no document began — the address bar's,
      # HTML's source snapshot params of no source document — and a window's opener's as it opened it otherwise; `replace`
      # its history handling "replace", another window's `location.replace()`'s)
      def visit(url, referer: nil, referrer_policy: nil, initiator: nil, user_activated: initiator.nil?, replace: false)
        @held_back = nil
        # (…no Referer for a driver-initiated visit — address-bar semantics, site 'none' — one of no `referer` but an
        # `initiator` referred as that document refers: navigate.rs `Machine::new`)
        # (…one to a fragment of the page's document navigated in it, no request made — HTML "navigate", the realm's to say:
        # location_navigation.rs `navigateToFragment`)
        # (…a document's navigation of an absolute URL as it is: a `mailto:` one is no path)
        url = resolve_visit_url(url) unless initiator
        # (…and the user's to the URL the page is at replaces its entry: `replaces_entry?`)
        if window_has_document?
          return if in_top_context { @runtime.call('fragmentNavigate', url, replace, initiator.nil?) } == true

          replace ||= initiator.nil? && replaces_entry?(nil, 0, url)
        end

        navigate(
          url,
          referer:          referer,
          referrer_policy:  referrer_policy,
          initiator:        initiator,
          user_activated:   user_activated,
          history_handling: replace ? 'replace' : 'push'
        )
        # The native state of what earlier pages left unreachable freed, as a settle frees it (see the pump there): a
        # suite that only visits and reads never settles. A page's own FinalizationRegistry callbacks run here too, as a
        # browser runs them as tasks — and they may change the page.
        @runtime.pump_message_loop
        @find_cache_dirty = true
      end

      # The navigation of the page or of a frame a document planned as it loaded — its location set, a form submitted, a
      # link followed, by its parse, its `load` handlers or the tasks its load ran — taken as the driver's action that loaded it ends (a
      # visit, a click, a submit, a refresh, a traversal: `RecordedActions`), as a browser starts it then: a matcher that
      # reads only the URL or the text (`have_current_path`, `has_text?`) takes none, and an auto-submitting page (an
      # OAuth `form_post`) stayed put. Due where a document booted since (`@load_navigations_due`), the one it navigates
      # to booting the next; bounded as a load handler's chain is. (A `window.open` of the load opened its window as the
      # load ran; a link's or a form's to a new window is opened here as any of its plans is.)
      # A page whose `load` handler navigates gets another document, which owes another load — legitimate, and finite in
      # every real page. This caps the chain.
      # (…a page's own reload taken here an action within the driver's, whose document's navigations this goes on to: a page
      # that reloads itself as it loads, without end, nests no deeper)
      WINDOW_LOAD_CHAIN_MAX = 8
      def take_load_navigations
        return if @taking_load_navigations

        begin
          @taking_load_navigations = true
          WINDOW_LOAD_CHAIN_MAX.times do
            break unless @load_navigations_due

            @load_navigations_due = false
            # (…a traversal the turn made due ahead of the navigations it made due with it, then what it made due, in order)
            run_navigation_turn
            consume_planned_traversal
            take_planned
          end
        ensure
          @taking_load_navigations = false
        end
      end

      def resolve_visit_url(url, current = page_url)
        s = url.to_s
        # `about:blank` (and other authority-less schemes) have no `//`, so the
        # `scheme://` test below would treat them as relative paths and prepend
        # the host root. `navigate` handles `about:blank` specially — pass it
        # through untouched (open_new_window opens an about:blank tab).
        # A `data:` URL the same: its own document, which the address bar navigates to (navigation_fetch.rs
        # `data_navigation`) — and a `blob:` one, the document of the blob a page of this session made it for.
        return s if s.match?(/\A(?:about|data):/i)
        return parse_url(s)&.fetch(:href) || s if s.match?(/\Ablob:/i)

        # (…a fragment alone the current URL's, with that fragment)
        return parse_url(s, current.to_s)&.fetch(:href) || s if s.start_with?('#') && !current.to_s.empty?
        unless s =~ %r{\A[a-z]+://}i
          # Strip path/query/fragment off the current URL to get the origin
          # root. An opaque or host-less current URL (e.g. `about:blank` in a
          # freshly-opened window) can't yield an origin — fall back to the
          # default host so a subsequent relative `visit` still resolves.
          current   = parse_url(current.to_s)
          host_root = current && !current[:host].empty? ? url_root(current) : default_host.sub(/\/+$/, '')
          s = "/#{s}" unless s.start_with?('/')
          s = "#{host_root}#{s}"
        end
        # …parsed as the page parses a URL (the URL Standard's parser, url_ops.rs): what it percent-encodes is what that
        # URL's position takes — a space in a path, not a `|` in a query, which an RFC 3986 escape had encoded
        # (`?include=(Document|Window)` reached the page as `(Document%7CWindow)`). A URL it does not parse is left
        # as written, for the navigation to fail on.
        parse_url(s)&.fetch(:href) || s
      end

      URL_PARTS = %i[href protocol username password host hostname port pathname search hash origin].freeze
      def parse_url(input, base = nil)
        parts = Native.url_parts(url_text(input), base && url_text(base))
        parts && URL_PARTS.zip(parts).to_h
      end

      # A URL string as the parser takes it, text: one handed over as bytes (a Location header's, binary-tagged or no
      # UTF-8) its UTF-8 where it is that, else each byte past ASCII percent-encoded as itself — what Chrome makes of a
      # Location that is no UTF-8 (`\xFF` → `%FF`: fetch/api/redirect/redirect-location-escape).
      def url_text(s)
        return s unless s.is_a?(String) && !(s.encoding == Encoding::UTF_8 && s.valid_encoding?)

        utf8 = s.b.force_encoding(Encoding::UTF_8)
        return utf8 if utf8.valid_encoding?

        s.b.gsub(/[\x80-\xFF]/n) {|byte| format('%%%02X', byte.ord) }.force_encoding(Encoding::UTF_8)
      end

      # A URL's scheme, credentials and host — what a path is resolved under.
      def url_root(url)
        credentials = url[:username].empty? ? '' : "#{url[:username]}#{":#{url[:password]}" unless url[:password].empty?}@"
        "#{url[:protocol]}//#{credentials}#{url[:host]}"
      end

      # A URL string split at its fragment: the URL before it, and the fragment (nil where it has none, '' where it is
      # empty — `x#` is not `x`).
      def split_fragment(url)
        base, fragment = url.split('#', 2)
        [base, fragment]
      end

      # A URL's request target, split off it: [its scheme and host, its path, its query] — what a request line names,
      # the path and query as the URL has them, its credentials and fragment no part of it (nil for a URL with no `//`
      # authority).
      REQUEST_TARGET = %r{\A([^:/?#]+://)(?:[^/?#]*@)?([^/?#]*)([^?#]*)(?:\?([^#]*))?}
      def request_target(url)
        m = REQUEST_TARGET.match(url.to_s) or return
        ["#{m[1]}#{m[2]}", m[3].empty? ? '/' : m[3], m[4].to_s]
      end

      # …a Rack env's, as its request line sends it.
      def env_request_target(env)
        query = env['QUERY_STRING'].to_s
        query.empty? ? env['PATH_INFO'] : "#{env['PATH_INFO']}?#{query}"
      end

      # A Ruby URI of a URL's scheme and host — what a socket is opened to (EventSource, a real host's fetch), the request
      # target sent as `request_target` has it. Ruby's parser refuses some of what the URL Standard keeps (a `[` in a path,
      # a `|`, a `{` in a host), and takes a URI-legal copy of the host alone.
      def uri_for(url)
        URI.parse(uri_legal(request_target(url)&.first || url.to_s.sub(/#.*/m, '')))
      end

      # A URI-legal copy of a URL Ruby's URI parser would refuse: each byte outside its set escaped, and each `%` that begins
      # no escape.
      URI_ILLEGAL = %r{[^!*'();:@&=+$,/?\[\]A-Za-z0-9\-._~%]}n
      def uri_legal(url)
        url.b.gsub(URI_ILLEGAL) {|c| format('%%%02X', c.ord) }.gsub(/%(?![0-9A-Fa-f]{2})/n, '%25')
      end

      # Queued URLs older than this (real wall clock) are treated as
      # stale and dropped on the next `current_url` read. Capybara's
      # default polling interval is 50 ms, so a `have_current_path`
      # walk runs through its iterations well under this threshold;
      # a `page.current_url` read between unrelated user actions
      # arrives long after the prior action's settle pushed
      # intermediates, falls past the cutoff, and surfaces the
      # current URL directly. The window is generous because the age
      # it measures includes the gap between the action's own drain
      # (which pushes the entries) and the matcher's FIRST read —
      # under full-suite load that gap blew past a 250 ms window and
      # a `have_current_path` right after a save-click missed the
      # committed intermediate it was asserting on. The primary
      # staleness signal is the next user action, which clears the
      # queue outright (`mark_action_baseline`); this age is the
      # backstop for action-less reads long after the fact.
      RECENT_URLS_STALE_AGE_MS = 2000

      # The last committed top-level URL with NO event-loop tick — `current_url`
      # pumps `tick_real_time`, so calling it re-entrantly from inside a host-fn
      # callback (the driver building an aux window mid-`window.open`) corrupts
      # the caller's parse/event-loop state. Use this for identity reads.
      def raw_current_url = page_url || ABOUT_BLANK_URL

      def current_url
        tick_real_time
        # `tick_real_time` may have queued URL transitions via
        # `note_url_changes`. A polling matcher
        # (`have_current_path`) calls here once per ~50 ms iteration
        # and shifts one entry per call so it walks the same
        # intermediate-URL chain a real browser would have observed
        # before microtasks all collapsed onto the final URL — the
        # finish_installation_spec wizard chain depends on this for
        # the `/wizard` step before the JS replaceWith to
        # `/wizard/steps/setup` lands. A non-polling read
        # (`topic_url = page.current_url` long after the prior
        # action's settle) just wants the current URL; drop entries
        # older than the polling-cadence window so they don't leak
        # into an unrelated call (tags_spec:221's composer-submit
        # leaves `/new-topic` queued, and the read happens minutes
        # of test wall-clock later).
        if @recent_urls_last_push_at && @recent_urls.any?
          age_ms = Process.clock_gettime(Process::CLOCK_MONOTONIC, :millisecond) - @recent_urls_last_push_at
          @recent_urls.clear if age_ms > RECENT_URLS_STALE_AGE_MS
        end
        return @recent_urls.shift if @recent_urls.any?
        page_url || ABOUT_BLANK_URL
      end

      # The URLs the page's document's own history updates (pushState / replaceState / a fragment navigation) moved it
      # from while the driver ran the page ahead of Capybara — a load, a poll's tick, or any event-loop step it runs (an
      # action's settle, the timers it drains: `running_event_loop`) — which its traversable notes while one runs, and
      # only then (session_history.rs `Traversable::passed`) — each queued for surface-via-`current_url` so a polling
      # matcher walks the intermediate chain; from now on noted where one runs (called as `@ticking`, `@navigating` and
      # `@event_loop_running` change). Out-of-band JS-driven pushStates
      # (`execute_script("history.pushState(...)")`) bypass the queue —
      # they have no chain of microtask-driven transitions to walk,
      # and the caller expects to read the new URL one-shot. Bounded
      # to size 8 to guard against runaway chains; `current_url`'s
      # staleness check drops the rest on any read past the polling-
      # cadence window. Without the queue the finish_installation
      # wizard chain's intermediate `/wizard` would be invisible:
      # the JS-side `replaceWith` to `/wizard/steps/setup` lands
      # during a tick, so by the time Capybara polls the page's URL
      # is already the final URL.
      private def note_url_changes
        passed = @session_history.note_url_changes(@ticking || @navigating || @event_loop_running)
        # The URL the action started from is the starting point, not an
        # intermediate it walked through — don't surface it to a polling
        # (or one-shot) `current_url` as a step. Genuine mid-action
        # intermediates (a load to /wizard, *then* a replaceState to
        # /wizard/steps/setup) differ from the baseline and still queue.
        passed.delete(@action_url_baseline.to_s) if @action_url_baseline
        return if passed.empty?

        # (…their age, which `current_url`'s staleness check reads, counted from as the host takes them: as the tick or the
        # load they were made in ends)
        @recent_urls.concat(passed)
        @recent_urls.shift while @recent_urls.size > 8
        @recent_urls_last_push_at = Process.clock_gettime(Process::CLOCK_MONOTONIC, :millisecond)
      end

      # …around an event-loop step the runtime runs of the page (V8Runtime#run_loop_step, #drain_timers): its tasks are the
      # page running ahead of Capybara wherever the driver runs them — a tick, an action's settle and the timers it drains.
      def running_event_loop
        return yield if @event_loop_running

        begin
          @event_loop_running = true
          note_url_changes
          yield
        ensure
          @event_loop_running = false
          note_url_changes
        end
      end

      # The URL of the document the page is at — its traversable's (session_history.rs `Traversable::url`), which a
      # navigation sets as it commits a document and that document's own history updates move — nil before the first.
      private def page_url = @session_history.document_url
      private def page_url=(url)
        @session_history.document_url = url
      end

      attr_reader :current_realm_id

      # DOM / node / query host-fn dispatch. Inside a `within_frame` block it
      # routes to the active frame realm's context; otherwise straight to the
      # main context. Handle integers are per-realm (each realm is a full
      # bridge with its own registry), so an op on a frame node must run in the
      # realm the handle came from — which, per Capybara's within_frame
      # contract, is the current realm for the block's duration. Hot path:
      # `@current_realm_id` is nil outside frames, so this is one nil-check over
      # a direct `@runtime.call`.
      def dom_call(name, *args)
        # (…the page addressed again since a matcher's try failed: no sleep to come is that matcher's — `retry_wait?`)
        @retry_sleep = nil
        return @runtime.call(name, *args) if @current_realm_id.nil?
        # The active frame's realm was torn down mid-block (the iframe was
        # removed or re-navigated). Surface a stale element so Capybara
        # retries / reports, rather than letting realm_call fall back to the
        # main context where this frame handle would mis-resolve.
        unless @runtime.frame_realm_alive?(@current_realm_id) || follow_frame_scope
          raise Capybara::Simulated::StaleElement,
            "frame browsing context #{@current_realm_id} was torn down (frame removed or re-navigated)"
        end
        @runtime.realm_call(@current_realm_id, name, *args)
      end
      # The entered frames' scope following each frame to the document its navigable shows now, where a navigation
      # replaced the one it was entered at — however it was made: the host's fetch, the container's own path, a task —
      # as a user's view of a frame follows it: whether the frame the scope is at has one (a frame removed, or one whose
      # parent's document went, has none).
      private def follow_frame_scope
        return false if @frame_stack.empty?

        @frame_stack.each do |entry|
          next if @runtime.frame_realm_alive?(entry[:realm_id])

          realm = entry[:nav] && navigable_realm(entry[:nav]) or return false
          entry[:realm_id] = realm
        end
        @current_realm_id = @frame_stack.last[:realm_id]
        invalidate_find_cache
        true
      end

      # Root for a context-less find: the active frame's document (handle 0 ⇒
      # the realm's own `globalThis.document`) when in a frame, else the main
      # document handle.
      def current_document_handle
        @current_realm_id ? 0 : @document_handle
      end

      # Capybara `switch_to_frame`. `target` is an `<iframe>` handle in the
      # CURRENT realm, or `:parent` / `:top`. Entering builds (or reuses) the
      # frame's V8 realm and routes subsequent DOM ops there; `:parent` pops one
      # level, `:top` returns to the main document. Frame switches invalidate
      # the find cache (its keys aren't realm-qualified, and a switch is rare).
      #
      # Scope: finds, reads, interactions (click/fill_in/…), evaluate_script,
      # and navigation (a link / form submit whose default action loads a new
      # document) all route into the frame — the target frame's realm is rebuilt
      # from the fetched document, leaving the top page untouched (see
      # `navigate_frame_realm`; the engine chooses the navigable a target names). A
      # `_parent`-targeted link or form from a frame nested ≥2 levels rebuilds
      # the intermediate parent frame; `_top` (and a one-level `_parent`, whose
      # parent is the top context) navigate the main page. Cross-origin frame
      # locality is resolved against the main page's origin.
      def switch_to_frame(target)
        invalidate_find_cache
        case target
        when :parent
          @frame_stack.pop
          @current_realm_id = @frame_stack.last&.fetch(:realm_id) || @top_realm_id
        when :top
          reset_frame_scope
        else
          tick_real_time
          # (…and a navigation of it the host is to make made first: the document the user switching to the frame waits for)
          run_navigation_turn
          rid = dom_call('ensureFrameRealm', target.to_i).to_i
          if rid.zero?
            raise Capybara::Simulated::StaleElement,
              "could not enter frame ##{target} (not a frame element, or its document failed to load)"
          end
          # (…and the navigable it is of, whose next document the scope follows: `follow_frame_scope`)
          @frame_stack.push({realm_id: rid, nav: frame_navigable(rid)&.first})
          @current_realm_id = rid
          # Let the freshly built realm's inline scripts / load handlers settle
          # so a find immediately inside the block sees the loaded document.
          settle
        end
      end

      # Return DOM-op routing to the main document and drop any frame stack.
      # Called by `switch_to_frame(:top)`, per-test `reset!`, and every full
      # page (re)build (which disposes all frame realms) — anything that
      # invalidates the active `within_frame` scope.
      def reset_frame_scope
        @current_realm_id = @top_realm_id
        @frame_stack = []
      end
      # …the page's, whichever scope is active: a full page (re)build disposes the page's frame realms, never those of a
      # window `window.open` made in this isolate, whose scope — active or set aside — keeps its frames.
      def reset_page_scope
        reset_frame_scope if @top_realm_id.nil?
        @saved_scopes.each do |scope|
          scope[1, 2] = [nil, []] if scope[0].nil?
        end
      end

      # `yield`ed with the driver's commands addressing `window`, a window `window.open` made in this isolate (RealmWindow)
      # — its document's realm the root of their scope, the frames it entered its own (`RealmWindow#frame_stack`) — and the
      # scope back as it was after: the page's, or another window's this one was called in. (Its document replaced as they
      # ran, the scope follows it: `retarget_scope`.)
      def in_window(window)
        realm = window.realm or raise Capybara::WindowError, "Window #{window.window_handle} is closed; switch to another window"
        @saved_scopes.push([@top_realm_id, @current_realm_id, @frame_stack])
        @top_realm_id = realm
        # (…none of the frames it entered once a document of it was replaced since: they were that one's)
        frames = window.frame_stack
        @frame_stack      = frames.map(&:dup)
        @current_realm_id = @frame_stack.last&.fetch(:realm_id) || realm
        # (…following each frame to the document its navigable shows now: `follow_frame_scope` — none where one is gone)
        unless @frame_stack.all? {|entry| @runtime.frame_realm_alive?(entry[:realm_id]) } || follow_frame_scope
          @frame_stack      = []
          @current_realm_id = realm
        end
        begin
          yield
        ensure
          window.frame_stack = @frame_stack.dup
          @top_realm_id, @current_realm_id, @frame_stack = @saved_scopes.pop
        end
      end
      # The window realm `from` replaced by `to`, its next document's (`reload_window_realm`): the scope rooted in it, or
      # at it, following it.
      # (…the frames it had entered gone with the document they were in, as a page's are: `reset_frame_scope`)
      # (…a document loaded into the window's own realm, `reuse_window_realm`, whose frames are gone all the same)
      private def retarget_scope(from, to)
        if @top_realm_id == from
          @top_realm_id = to
          reset_frame_scope
        elsif @current_realm_id == from
          @current_realm_id = to
        end
      end

      # `yield`ed as the main document's, whichever frame a `within_frame` has entered — a step of its own that the
      # scope would route to the frame (the top document's form serialized in its realm, its target resolved from the
      # top) — and the scope back as it was, unless a full page build dropped it meanwhile.
      def in_top_context
        return yield if @current_realm_id.nil? && @frame_stack.empty?

        @saved_scopes.push([@top_realm_id, @current_realm_id, @frame_stack])
        @top_realm_id, @current_realm_id, @frame_stack = nil, nil, []
        begin
          yield
        ensure
          @top_realm_id, @current_realm_id, @frame_stack = @saved_scopes.pop
        end
      end

      # The active browsing context's own URL: the frame document's URL inside
      # a `within_frame` block, else the main page URL. Used to resolve a
      # frame-relative navigation and to set its request referrer, so
      # `resolve_against_current` works the same whether the navigation
      # originates in the main page or a frame.
      # (…the page's while the entered frame's realm is gone: its rebuild, `reload_frame_realm_by_id`, whose new document's
      # loads — its scripts, sheets and images, each URL resolved already — ask as it is built, before the scope follows
      # it)
      def current_browsing_context_url
        return page_url unless @current_realm_id && @runtime.frame_realm_alive?(@current_realm_id)
        href = @runtime.realm_url(@current_realm_id)
        href.empty? ? page_url : href
      end

      # Public entry for the Driver to resolve a `window.open` / cross-window
      # `location` URL against THIS window's document (the internal resolver is
      # private). Honours `<base href>` like the page's own links do.
      def resolve_document_url(url)
        resolve_against_current(url, use_base: true)
      end

      def find_css(css, context_handle = nil)
        s = css.to_s
        return find_xpath(s, context_handle) if xpath_shaped?(s)
        find_with_timer_fallback(:css, s, context_handle) do
          found(dom_call('query', context_handle || current_document_handle, s))
        end
      end

      # A find's answer: the handles it found — or, where its selector is none, the words of the exception a page would
      # get for it (host-queries.js `query`, `evaluateXPath`), raised as InvalidSelector, where an empty answer would pass
      # every negative assertion and blame the page for a typo.
      private def found(answer)
        raise Capybara::Simulated::InvalidSelector, "invalid selector: #{answer}" if answer.is_a?(String)

        answer.to_a
      end

      def xpath_shaped?(s)
        # Cheap probe: anything starting with `/` (absolute or relative
        # XPath), `(` (grouped XPath like `(//a)[1]`), or `./` /
        # `..` (XPath current-node + step) is XPath. We can't treat a
        # bare leading `.` as XPath because CSS class selectors look
        # exactly like that (`.contextual`); only the `./` form is
        # unambiguous.
        !!(s =~ %r{\A\s*(?:/|\(\s*/|\./|\.\.)})
      end

      # XPath is evaluated natively over the arena (xpath.rs, through
      # `document.evaluate`). One IPC per `find_xpath` — no serialise + reparse
      # round-trip.
      def find_xpath(xpath, context_handle = nil)
        xpath_str = xpath.to_s
        find_with_timer_fallback(:xpath, xpath_str, context_handle) do
          found(dom_call('evaluateXPath', xpath_str, context_handle || 0))
        end
      end

      def find_with_timer_fallback(kind, arg, ctx)
        # A read since the last query owes the clock a step — pay it here, where
        # moving the clock can't strand a snapshot mid-walk (`tick_for_read`) — or
        # else the query its round trip's time, which the step covers.
        @read_owes_tick ? tick_real_time : query_round_trip
        # (…and the navigations a pass of the plan queue left made, before a query of the document they replace — any
        # find, the first of a wait or one whose page has its match: `take_plans_left`)
        take_plans_left
        # (…the page's time as the matcher looks, the query there, whatever this find goes on to move — and no sleep of
        # a matcher's that never came still to come: `retry_wait?`)
        @clock_at_look = @runtime.clock
        @retry_sleep   = nil
        # (…and no read of its results one made again: `read_round_trip`)
        @last_state_read_handle = nil
        result = cached_find(kind, arg, ctx) { yield }
        # An empty result is the wait-for-it case: Capybara is retrying for
        # an element that hasn't appeared yet. Re-tick so the next poll
        # observes anything an active timer OR a background-IO channel
        # (Worker / EventSource / a held long-poll publish) is about to
        # deliver. Gating on `@timers_active` alone misses the held-poll
        # case — a MessageBus subscription waiting on a cross-session
        # publish has NO pending JS timer (the re-poll only schedules after
        # the current poll returns), so `@timers_active` is false while
        # `hijack_fetch_pending?` is true. Without `async_io_pending?` here
        # the delivered message never reaches the DOM during find-polling
        # (only `evaluate_script`, which ticks unconditionally, would see
        # it). Non-empty results keep the fast path — no extra tick.
        return result unless empty_find_result?(result) && (timers_pending? || async_io_pending? || background_steps_pending?)

        tick_real_time
        return result unless @find_cache_dirty

        cached_find(kind, arg, ctx) { yield }
      end

      def empty_find_result?(result)
        result.nil? || (result.respond_to?(:empty?) && result.empty?)
      end

      # What a command costs the page: the time of its round trip, which a browser's page lives through while a driver's
      # request travels to it and its answer back — the same every run, no clock of the test's read. Selenium's with
      # headless Chrome, medians over Redmine's system suite (2026-12-18, 122 tests): a find 2.3–4.5 ms (`find_css` 2.3,
      # an element's 3.3, `find_xpath` 4.5, an element's 3.1), a read of an element 1.1–1.8 (`visible?` 1.5, an
      # attribute 1.6, `disabled?` 1.4, its text 1.1–1.8; `value` 3.1). In whole ms, as the event loop steps.
      #
      # It is what lets a test that never waits see a page move at all: one that looks again and again without a matcher
      # (Avo's `sleep(0.01) until page.find('body')[:class].include?(…)`) finds each look that much later, a timer due
      # by then run. The wall clock used to stand in for it — a find stepped the page a whole poll step once 50 ms of the
      # test's own time had passed, so what a test read depended on how fast its Ruby ran.
      FIND_ROUND_TRIP_MS = 3
      READ_ROUND_TRIP_MS = 2

      # A query's round trip (a find's), taken before it looks, with what the reads since the last one owe — while the
      # page has work a step could run; an idle page's clock is left where it is, at no cost.
      def query_round_trip
        if timers_pending? || background_steps_pending?
          tick_real_time(step_ms: FIND_ROUND_TRIP_MS)
        else
          @round_trips_owed_ms = 0
        end
      end

      # A read's (an element's state: its visibility, an attribute, its value, whether it is disabled or selected), owed:
      # the reads of one query's results are of one moment of the page (`tick_for_read`), so the time they took passes
      # with the next step of known length — the next query's, a test's `sleep`, a server's (`tick_real_time`). Not its
      # tag name, which a driver asks an element once.
      #
      # …unless it is the same read of the same element again with no query between: a test polling it (`nil until
      # el[:class] == 'done'`), not a walk, which no query or sleep may ever follow — so it takes what is owed itself,
      # and the page it polls moves a round trip per read.
      def read_round_trip(handle, reader)
        again                   = @last_state_read_handle == handle && @last_state_reader == reader
        @last_state_read_handle = handle
        @last_state_reader      = reader
        @round_trips_owed_ms   += READ_ROUND_TRIP_MS
        return unless again

        if timers_pending? || background_steps_pending?
          tick_real_time(step_ms: 0)
        else
          @round_trips_owed_ms = 0
        end
      end

      # What a READ (`text` on an already-found node) does to the clock.
      #
      # It can't advance it on every read. `all(…).map(&:text)` walks N elements of
      # ONE query, back to back — in a browser no page time passes between them — and
      # a step per read walked the clock into the re-render those reads were racing,
      # detaching the rest of the snapshot. Capybara can't recover from that: `all`
      # hands back elements with `allow_reload: false`, so its retry re-reads the same
      # dead nodes (Discourse `tags_spec:221`).
      #
      # It can't stop advancing it either. A read is the driver's heartbeat while a
      # matcher polls: `assert_text` re-reads its node without going back through
      # `find`, and for a node that can't be reloaded — anything from `all` / `first`,
      # or any node when `Capybara.automatic_reload` is off — no find will ever run,
      # so the page would sit still until the wait expired.
      #
      # The two are told apart by WHICH node is read:
      #
      #   the same handle again  → a matcher polling its node → advance now
      #   a different handle     → the next element of a walk → owe it, and let the
      #                            next query pay (`find_with_timer_fallback`), where moving
      #                            the clock can't strand a snapshot mid-walk
      #
      # (The page's own `setTimeout(0)` init doesn't depend on a read at all —
      # `flush_page_init` runs it with the load, which is where a browser runs it.)
      def tick_for_read(handle)
        repeat            = @last_read_handle == handle
        @last_read_handle = handle
        return tick_real_time if repeat

        @read_owes_tick = true
      end

      # Cheap O(1) gate: is there any non-timer async channel with traffic
      # that `tick_real_time` would drain? `tick_real_time` itself runs
      # exactly when this (plus `@timers_active`) holds, and each of these
      # predicates is a single `.empty?` / counter check. Reusing them
      # here lets an attribute poll whose value is delivered only by a
      # Worker / SSE / hijacked-fetch message (with no active timer) still
      # drain that channel, without paying an unconditional drain on
      # timer-driven runloop pages.
      def async_io_pending?
        worker_pending? || event_source_pending? || hijack_fetch_pending? || keepalive_pending? || window_message_pending? || websocket_pending? ||
          image_fetches_pending? || window_tasks_takeable? || agent_notices_pending? || sw_host_work_pending?
      end
      # …of those of this window's own, the ones that are work under way, which its own step delivers whichever window is
      # the active one (`steps_pending?`): its workers' at work (`worker_drive_pending?` — not a message posted to one that
      # may never answer), what its event streams and its hijacked fetches have read (not a long poll still open), its
      # cross-window inboxes, its WebSockets', its images'.
      def own_work_pending?
        worker_drive_pending? || event_source_pending? || !@hijack_fetch_queue.empty? || !@keepalive_done.empty? || window_message_pending? ||
          websocket_pending? || image_fetches_pending?
      end

      # The engine registries' notices (agents.rs — IndexedDB's, Web Locks') for this window's realms, taken — each realm
      # its own, as its next event loop step would — and for the session's other windows: an auxiliary window's event loop
      # runs only as the active window's does, and a `versionchange` it never fires would hold every other window's
      # upgrade, a lock it is never granted every request queued after it.
      def deliver_agent_notices
        return 0 unless Native.agent_notices_pending(@session_partition)

        session_windows.sum {|b| b.deliver_own_agent_notices(background: !b.equal?(self)) }
      end

      # …and, for a window that is not the active one, the tasks they queue that are due — a lock granted it, whose
      # callback is a task of its own — run here (`maxMs: 0`), as a background tab's would: what its callback releases
      # reaches the window waiting for it, which the active window's loop does not otherwise step.
      def deliver_own_agent_notices(background: false)
        return 0 unless @runtime.call('agentsPending')

        @runtime.call('agentDeliver')
        @runtime.frame_realm_ids.each {|rid| @runtime.realm_call(rid, 'agentDeliver') }
        if background
          r = @runtime.run_loop_step(0, SETTLE_MAX_ITER_TASKS, yield_on_gen: false)
          @find_cache_dirty = true if r['dirtied'] || r['fired'].to_i > 0
        end
        1
      end

      # Whether a registry owes a realm of one of the session's windows a notice another realm's or a worker's call caused
      # (engine-notices.js `deliver`). The session's check first, which costs no V8 call.
      def agent_notices_pending? = Native.agent_notices_pending(@session_partition) && session_windows.any? {|b| b.runtime_agent_notices_pending? }

      def runtime_agent_notices_pending? = @runtime.call('agentsPending') == true

      # The session's service workers' work, which their host's event loop runs (`sw_host`) — a job's run or a lifecycle
      # step queued there, a worker's answer to deliver: stepped by each delivery of this window's
      # (`ASYNC_CHANNEL_DELIVERIES`), where it is another window's, as a page here waits on what it asked of them (a
      # register()'s job, a fetch's response). (…none in a window of the host's, whose own deliveries run it, nor while the
      # host is busy: `window_busy?`)
      private def sw_host_work_pending? = !sw_host? && sw_registered? && sw_host.sw_work_pending?
      private def deliver_sw_host_work = sw_host_work_pending? ? sw_host.step_sw_work : 0
      private def sw_task_queued? = !Native.sw_queued_jobs(@sw_partition).empty? || !Native.sw_queued_steps(@sw_partition).empty?
      def sw_work_pending?
        worker_drive_pending? || sw_task_queued?
      end
      # (…none while the host is busy, nor while it is mid-poll: that poll's own step runs its event loop, which a
      # background window's drain reaching it from inside that poll would run again — `tick_real_time`)
      def step_sw_work
        return 0 if window_busy? || @ticking

        taking_window_tasks do
          # (…the host's tasks run among them: one may have told the asking window's realms something, a task of its own now)
          deliver_worker_messages + @runtime.run_loop_step(0)['fired'].to_i + deliver_worker_messages
        end
      end

      # The session's windows: this one first, then its others.
      private def session_windows = @driver.respond_to?(:window_browsers) ? [self, *@driver.window_browsers.reject {|b| b.equal?(self) }] : [self]
      # …its others, none in a session of one window (the common one, which pays a Driver predicate).
      private def background_windows = @driver.respond_to?(:several_windows?) && @driver.several_windows? ? session_windows.drop(1) : []

      # Whether another window of the session has work of its own to run, which each poll of this one steps
      # (`step_background_windows`): what that window does as it runs is what a wait may be for (an OAuth or payment
      # pop-up reporting back to its opener) — waited on under the idle gate this window's own timers are (`polling?`),
      # keyed on THIS window's settle generation alone: no matcher of its sees another window's document, and what
      # crosses to it from one (a message, a storage event) changes this one's as it is delivered — a pop-up's clock
      # redrawing its own DOM keeps no failing matcher here waiting out its wait.
      def background_steps_pending? = background_windows.any?(&:steps_pending?)
      # …this window's: its timers — a `load` its document still owes among its tasks, one its images in flight delay
      # queued as they land (a pop-up's, whose opener's listeners wait on it); a navigation a service worker asked of a client of
      # its, or one deferred on its activation, due (`consume_pending_sw_client_nav`, `consume_sw_deferred_navigations`);
      # and the work its own channels have under way — a BroadcastChannel post or a `storage` event another window sent, a
      # worker's answer, a socket's frame (`own_work_pending?`) — and its workers' timers, a service worker's among them,
      # which fall due on this window's clock (a worker waiting `setTimeout(400)` to post to its clients never posted
      # while the only polls were in a window that is not its host's): every window's event loop runs, a background one's with no
      # command sent to it, as a browser's does — but not on what is open-ended: a worker that only listens, which nothing but a
      # window tells anything, or a connection left open, silent, which has no step to run (`polling?` asks for it apart).
      def steps_pending?
        @timers_active == true || worker_timers_pending? || !@sw_navigations_due.empty? || own_work_pending? ||
          (sw_registered? && Native.sw_client_navs_queued(@sw_partition, @window_number))
      end

      # A poll's advance of `ms` run in the session's other windows too (`step_in_background`): every window's event loop
      # runs as the active one's is polled, as `Driver#run_event_loop_frame` steps them all a frame.
      private def step_background_windows(ms)
        ask_of_page_plan if window_tasks_takeable?
        background_windows.each {|b| b.step_in_background(ms) }
      end

      # …this window's, one not the active window: its timers due within `ms`, what was asked of it, what they leave to
      # do — its load among it, once nothing holds it (`drain_task_intents`) — none while it is busy, nor from within it
      # (`taking_window_tasks`), which the session's windows' steps may reach again.
      def step_in_background(ms)
        return if window_busy? || !(steps_pending? || async_io_pending?)

        taking_window_tasks do
          step_in_passes(ms, whole: true) {|left, ends|
            passed = ending_at_page_plan(ends) { run_for(left, framed: false) }
            drain_async_channels
            take_window_tasks!
            [passed, left] unless discard_due?
          }
        end
      end

      # Single-slot cache for the most recent find_xpath / find_css
      # result. Capybara's `synchronize` retry loop
      # re-issues the same find on every poll while waiting for an
      # element to appear or disappear; if no DOM-mutating event has
      # happened since the last call (no timer fired, no click / set /
      # navigate), the result is guaranteed identical and we can skip
      # the V8 round-trip + the XPath evaluation. (…in the realm it was found in: the page's, a frame's, a window's this
      # isolate's page opened — `in_window` — whose handles are its own)
      def cached_find(kind, arg, ctx)
        if !@find_cache_dirty &&
           @find_cache_kind  == kind &&
           @find_cache_ctx   == ctx &&
           @find_cache_arg   == arg &&
           @find_cache_realm == @current_realm_id
          return @find_cache_value
        end
        result = yield
        @find_cache_kind  = kind
        @find_cache_arg   = arg
        @find_cache_ctx   = ctx
        @find_cache_realm = @current_realm_id
        @find_cache_value = result
        @find_cache_dirty = false
        result
      end

      # Any operation that may have mutated the DOM (click, set,
      # send_keys, navigate, hover, …) must call this so the next find
      # falls through to a fresh V8 query. Timer drains that fire any
      # callbacks also dirty (see `tick_real_time`).
      def invalidate_find_cache
        @find_cache_dirty = true
      end

      def text(handle)        = dom_call('text', handle).to_s
      def tag(handle)         = dom_call('tag', handle).to_s
      def attr(handle, name)  = dom_call('attr', handle, name.to_s)
      def inner_html(handle)  = dom_call('innerHTML', handle).to_s
      def outer_html(handle)  = dom_call('outerHTML', handle).to_s
      def file_input?(handle)
        tag(handle) == 'input' && attr(handle, 'type').to_s.downcase == 'file'
      end
      def visible?(handle)    = dom_call('visible', handle) ? true : false
      # `obscured?` — the click-point occlusion test (hit_test.rs `obscured`). Non-visible / out-of-viewport /
      # click-point-lands-on-another-element → obscured.
      def obscured?(handle)   = dom_call('obscured', handle) ? true : false
      # `rect` — the element's border box from the box layout (layout.js `rectOf`), as the full 8-field box.
      # Two key styles on purpose: Capybara's spatial `Rectangle` reads STRING keys
      # (`position['top']`); Discourse's `wait_for_animation` reads the SYMBOL key (`rect[:x]`).
      def rect(handle)
        r = dom_call('rect', handle)
        x = (r['x'] || 0).to_f
        y = (r['y'] || 0).to_f
        w = (r['width'] || 0).to_f
        h = (r['height'] || 0).to_f
        {
          x:, y:, width: w, height: h, top: y, left: x, bottom: y + h, right: x + w,
          'x' => x, 'y' => y, 'width' => w, 'height' => h, 'top' => y, 'left' => x, 'bottom' => y + h, 'right' => x + w
        }
      end
      # `scroll_to` — drive a real scroll offset in the layout engine. `target`
      # is a target element's handle (or nil); `pos` a keyword (`:top`/`:bottom`/`:center`); `x`/`y`
      # an explicit coordinate. Symbols are stringified for the JS side.
      def scroll_to(handle, target = nil, pos = nil, x = nil, y = nil)
        dom_call('scrollTo', handle, target, pos&.to_s, x, y)
        nil
      end

      # Capybara's `scroll_to(:current, offset: [dx, dy])` routes here — a scroll relative to the
      # element's current offset, clamped to its scrollable range like a browser does.
      def scroll_by(handle, dx, dy)
        tick_real_time
        ensure_alive_after_tick(handle)
        dom_call('scrollBy', handle, dx.to_f, dy.to_f)
        settle
      end

      # Capybara::Driver::Node surface — Node calls `check_stale`
      # before each read, and that advances the virtual clock.
      def all_text(handle)     = text(handle)
      def visible_text(handle) = dom_call('visibleText', handle).to_s
      # …each of a node still alive, nil of one that is not, whose stale check is then the caller's (`Node#read_alive`)
      def all_text_if_alive(handle)     = dom_call('textIfAlive', handle)
      def visible_text_if_alive(handle) = dom_call('visibleTextIfAlive', handle)
      def tag_name(handle)     = tag(handle)
      def value(handle)        = dom_call('value', handle)
      def disabled?(handle)    = dom_call('disabled', handle)
      # HTML spec: `<option>.selected` IDL is true when the `selected`
      # *attribute* is set OR when no sibling option has `selected` and
      # this is the first non-disabled option of a single-select
      # `<select>` (implicit default). Capybara's `have_select(selected:
      # "Choose an option")` filter calls `selected?` on each option;
      # without the implicit-default branch, a select with no explicit
      # `<option selected>` reports no selected options and the matcher
      # fails even though the first option *is* the currently chosen
      # one in real browsers.
      def option_selected?(h)  = !!dom_call('optionSelected', h)
      def shadow_root_handle(handle)
        h = dom_call('shadowRoot', handle).to_i
        h.zero? ? nil : h
      end
      def computed_style(handle, names)
        tick_real_time
        result = dom_call('computedStyle', handle, names.map(&:to_s))
        return names.to_h {|n| [n, ''] } unless result.is_a?(Hash)
        result.transform_keys(&:to_s)
      end
      def node_path(handle)    = dom_call('nodePath', handle).to_s

      def lookup_node(handle)
        handle if dom_call('alive', handle)
      end
      # …whether each of `handles` is alive, asked at once: a find's results as Capybara makes its nodes of them
      # (Driver#nodes_of) — for as many as one call for them all costs less than a call each, a node's own lookup: 1 handle
      # 1.6 µs a call against 2.1 µs at once, 2 handles 3.1 against 2.3
      ALIVE_BATCH_MIN = 2
      def alive_among(handles) = dom_call('aliveAmong', handles)

      def check_stale(handle, initial, gen = nil)
        return if initial && (gen.nil? || gen == @context_gen) && dom_call('alive', handle)

        tick_real_time
        return if initial && (gen.nil? || gen == @context_gen) && dom_call('alive', handle)

        raise_stale handle
      end

      # `tick_real_time` may have rebuilt the DOM (Ember route hydration
      # finishing on its first idle tick replaces server-rendered nodes
      # with fresh ones). `Node` ran check_stale before calling here,
      # but that was BEFORE the tick — re-verify after so Capybara
      # catches the now-stale handle and retries the find. Otherwise
      # the steps' node lookups would return null and the operation would
      # silently no-op (or, in the case of `clickResolve`,
      # dispatch on a detached node whose listeners no longer matter).
      def ensure_alive_after_tick(handle)
        return if dom_call('alive', handle)
        raise_stale handle
      end
      private def raise_stale(handle)
        raise Capybara::Simulated::StaleElement, "Element with handle #{handle} is no longer attached to the document"
      end

      def click(handle, keys = [], **opts)
        mark_action_baseline
        tick_real_time
        invalidate_find_cache
        ensure_alive_after_tick(handle)
        init  = click_event_init(handle, keys, opts)
        delay = opts[:delay].to_f
        # (…Selenium's element click, or its action chain where the click says anything of its own)
        resolve = {'interceptCheck' => true, 'actions' => Array(keys).any? || delay > 0 || !(opts[:x] || opts[:y]).nil?}
        action =
          if delay > 0
            # Wall-sleep between mousedown and mouseup so click handlers
            # reading `Date.now()` see the elapsed gap (selenium parity).
            init['mouseDownOnly'] = true
            partial = dom_call('clickResolve', handle, init, resolve)
            # An intercepted click never dispatched its mousedown — surface it
            # here rather than letting clickFinish fire the up/click half against
            # the covered target.
            # (…and the release is the press's own: the page holds what it pressed, `clickFinish`)
            if !partial.is_a?(Hash) || partial['kind'] != 'partial'
              partial
            else
              sleep delay
              dom_call('clickFinish')
            end
          else
            dom_call('clickResolve', handle, init, resolve)
          end
        unless action.is_a?(Hash)
          settle
          # Drain the download intent the click chain may have queued.
          # Avo's action-download path: form submit → Turbo applies a
          # turbo-stream → `StreamActions.download` → file-saver's
          # `saveAs` → `setTimeout(() => click(<a download>), 0)` →
          # our dispatchEvent default-action sets
          # its planned download (navigation_plan.rs). Settle bails on the first
          # observable change (the stream-render mutation), so the
          # await-chain inside the stream's `connectedCallback`
          # (`await nextRepaint(); await performAction()` →
          # `setTimeout(click(a), 0)`) hasn't reached saveAs yet —
          # nudge it forward with a few alternating microtask /
          # timer drain rounds, then consume directly. (Can't route
          # via `tick_real_time`: post-drain `@timers_active` is
          # false and it bails before its own consume_pending_*
          # drains.)
          drain_click_work
          # …and what those left to do, inside the click action: Discourse's `lib/click-track.js` preventDefaults link
          # clicks and routes navigation through `DiscourseURL.redirectTo → window.location = href` (an attachment's
          # download), and a timer may follow a link or submit a form.
          drain_task_intents
          return
        end
        case action['kind']
        when 'intercepted', 'not_interactable', 'stale'
          raise_if_refused action, handle
        when 'follow'
          # (…a frame's own link navigates within it, and a link whose target chose a new window had it made as it was
          # followed, each routed by its realm: dom-nodes.js `anchorActivateNavigate`, navigables.rs `linkRoute`)
          drain_task_intents
        when 'submit'
          # Drain any work the click handler queued before the form
          # submission. Mastodon's logout flow: submit-button click
          # fires the form handler, which kicks off an axios DELETE for
          # `/auth/sign_out`; the response sets
          # `window.location.href = '/auth/sign_in'`. Without the
          # drain, we'd submit the form (no `action` attr → current
          # URL, e.g. `/start`) before the XHR resolves, landing on
          # the wrong page.
          drain_click_work(PAGE_DEPARTURES & ~PAGE_SUBMISSIONS)
          # (…then what the page planned taken, in the plan's order: a navigation planned since — a `location`'s, a
          # reload — superseded the submission as it was planned, HTML "navigate" aborting the one ongoing
          # (navigation_plan.rs `supersede`) — a reload, a traversal, a hyperlink's, whatever it planned taken, in the order
          # it was planned — and one that landed meanwhile took the page's plan with its document)
          drain_pending_navigation
        end
      end

      # The work a click's handlers queued run, some rounds of it. Most clicks don't queue any timers; bail as soon as a
      # round drains nothing rather than burning the full 8 engine round-trips — Profile (Avo actions_spec / V8): the
      # unconditional loop cost ~7.7 % of wall time — or once the page goes on to another document (`ending_at_page_plan`): by a plan
      # of `departures`, a submitting click's by none of a form's, the submission its rounds run ahead of.
      private def drain_click_work(departures = PAGE_DEPARTURES)
        8.times do
          break if step_cut?

          @runtime.drain_microtasks
          break if @runtime.drain_timers(50).to_i.zero? || page_goes_on?(departures)
        end
      end

      # A hyperlink's download of the document of realm `realm` — the frame whose link it is — which Chrome and Firefox make
      # a navigation's request, Sec-Fetch-Mode `navigate` with its credentials included, where HTML "download the hyperlink"
      # makes "a new request whose URL is urlString, client is entry settings object, initiator is 'download', destination
      # is the empty string", its mode so "no-cors". Its Sec-Fetch-Dest is that `empty` one (Chrome; Firefox's is
      # `document`), and its Referer the document's under the link's referrer policy (`link_policy`: its `rel=noreferrer` /
      # `referrerpolicy`, '' none; Chrome refers through `rel=noreferrer`). Of the document's own origin, or none
      # (navigables.rs `follow_hyperlink`) — and where a redirect leads it to another, that document navigated there instead,
      # whatever navigable the link's target names and for good though a later hop comes back (Chrome 159 and Firefox 162
      # both; HTML goes on to save what it leads to).
      def download_link(url, filename_hint, realm, link_policy)
        client    = client_for(realm, link_policy)
        origin    = url_origin(url)
        elsewhere = nil
        result = rack_fetch(
          'GET',
          url,
          '',
          {},
          'follow',
          'navigate',
          credentials:     'include',
          referrer_policy: client[:policy],
          referrer:        client[:referrer],
          client_url:      client[:url],
          client_origin:   client[:origin],
          client_realm:    client[:realm],
          csp:             client[:csp],
          dest:            '',
          body_raw:        true
        ) {|hop|
          elsewhere = hop unless url_origin(hop) == origin
          elsewhere.nil?
        }
        if elsewhere
          @runtime.realm_call(realm, 'navigateFrom', elsewhere, realm, link_policy)
          return drain_pending_navigation
        end
        return unless result && result['status'].to_i == 200

        # (…named by the link's `download` value where its Content-Disposition names nothing, else by its response's URL:
        # HTML "get the suggested filename", the last one its redirects led to)
        save_downloaded_response(result['url'], result['headers'] || {}, [result['body_raw'].to_s], hint: filename_hint)
      end

      def set_value_with_events(handle, value)
        mark_action_baseline
        tick_real_time
        invalidate_find_cache
        ensure_alive_after_tick(handle)
        # `attach_file` hands us a Pathname (or Array of Pathnames);
        # the marshaller rejects non-primitive types. Coerce to a path-list
        # form V8 can hold — the actual multipart upload happens later
        # in `form_request` during form submission.
        coerced = coerce_set_value(value)
        # For date/time-shaped inputs we need the type-specific
        # string. Probe the handle's `type` and re-format Date / Time
        # accordingly — `Date.today` → `2026-05-13` (date input) is
        # already right via to_s, but `Time` needs the input-type-
        # specific format.
        coerced = format_temporal_value(value, handle) if value.is_a?(Date) || value.is_a?(Time)
        # Capybara `attach_file` calls `Node#set` with a Pathname; some
        # callers pass a String path through directly. When the target
        # IS a file input, promote either form into the file-list path
        # so `.files` reflects the chosen file.
        coerced = [coerced.to_s] if value.is_a?(Pathname)
        if !coerced.is_a?(Array) && coerced.is_a?(String) && file_input?(handle)
          coerced = [coerced]
        end
        # (…a file input takes its files whatever it looks like: nothing asked)
        unless coerced.is_a?(Array)
          raise_if_refused dom_call('setRefusal', handle, coerced, value.is_a?(Date) || value.is_a?(Time))
        end
        if coerced.is_a?(Array)
          paths = coerced.reject(&:empty?)
          # Hand the picked files to the JS side BEFORE setting the
          # value: setValue fires input + change synchronously,
          # and Redmine's onchange="addInputFiles(this)" reads
          # `inputEl.files` — if we set files after, the handler sees
          # an empty FileList and tears down the input.
          dom_call('setFiles', handle, paths.map {|p| picked_file(p) })
          # Mirror real browser: <input type=file>.value reflects only
          # the filename of the first chosen file (security-faked path).
          # setValue dispatches input + change synchronously.
          js_value = paths.first ? picked_file_name(paths.first) : ''
          play_keys('setValue', handle, js_value)
        else
          play_keys('setValue', handle, coerced)
        end
        drain_after_user_action
      end

      def coerce_set_value(v)
        case v
        when Pathname then v.to_s
        when Array    then v.map {|x| x.is_a?(Pathname) ? x.to_s : x.to_s }
        else v
        end
      end

      def format_temporal_value(v, handle)
        type = attr(handle, 'type').to_s.downcase
        case type
        when 'date'           then v.respond_to?(:strftime) ? v.strftime('%Y-%m-%d') : v.to_s
        when 'time'           then v.respond_to?(:strftime) ? v.strftime('%H:%M') : v.to_s
        when 'datetime-local' then v.respond_to?(:strftime) ? v.strftime('%Y-%m-%dT%H:%M') : v.to_s
        when 'month'          then v.respond_to?(:strftime) ? v.strftime('%Y-%m')  : v.to_s
        when 'week'           then v.respond_to?(:strftime) ? v.strftime('%G-W%V') : v.to_s
        else
          v.is_a?(Date) ? v.strftime('%Y-%m-%d') : v.to_s
        end
      end

      # WebDriver's obscured-click refusal, shared by the click chains that don't
      # route through `clickResolve`.
      private def raise_if_click_intercepted(handle, init)
        raise_if_refused dom_call('clickInterceptedAt', handle, init)
      end

      # A click, a `set` or typing refused before anything was dispatched — nil or anything else where it is not: the
      # point covered by an unrelated element, or the element of no size or clipped away there, not displayed, inert or
      # disabled (WebDriver "element click intercepted" / "element not interactable"). Retryable
      # (invalid_element_errors): Capybara re-finds and does it again until the overlay goes or the element shows, as
      # with a real driver.
      private def raise_if_refused(r, handle = nil)
        case r.is_a?(Hash) && r['kind']
        when 'stale'
          raise_stale handle
        when 'intercepted'
          raise Capybara::Simulated::ClickIntercepted,
                "element click intercepted: #{r['target']} is not clickable at point " \
                "(#{r['x']}, #{r['y']}); other element would receive the click: #{r['other']}"
        when 'not_interactable'
          raise Capybara::Simulated::ElementNotInteractable, "element not interactable: #{r['target']} #{r['why']}"
        end
      end

      def right_click(handle, keys = [], **opts)
        mark_action_baseline
        tick_real_time
        invalidate_find_cache
        ensure_alive_after_tick(handle)
        init = click_event_init(handle, keys, opts)
        raise_if_click_intercepted(handle, init)
        # The press retargets to what the point hits, in a frame too; the
        # release is over the same element.
        raise_if_refused dom_call('contextPress', handle, init), handle
        sleep opts[:delay].to_f if opts[:delay].to_f > 0
        dom_call('contextRelease')
      end

      # A file the user picked from disk, as the JS side builds its File:
      # name, size, type and modification time — and where it is, the
      # path's own bytes (a file system's names are bytes, no text), which
      # the engine reads its bytes from when a script or a submission asks
      # for them (blob_data.rs `blobFile`).
      def picked_file(path)
        stat = (File.stat(path) rescue nil)
        {
          'path'         => path.to_s.b,
          'name'         => picked_file_name(path),
          'size'         => stat ? stat.size : 0,
          # Real browsers tag the File with the MIME type they
          # sniffed from the path / disk header. Uppy's image-type
          # filter rejects files whose `type` is empty, so without
          # this even a `logo.png` `attach_file` finishes uploading
          # 0 bytes through the validator and the composer's
          # `#file-uploading` flag stays set forever. Use the OS's
          # extension-based guess (matches what selenium / Chromium
          # do on these paths) and fall back to empty when the
          # extension is unknown.
          'type'         => mime_type_for_path(path),
          'lastModified' => stat ? (stat.mtime.to_f * 1000).to_i : 0
        }
      end

      # …its name, text: a path of raw bytes read as the UTF-8 a file system
      # names it in, a byte that is none (or a path's in another encoding that
      # does not convert) a U+FFFD.
      def picked_file_name(path)
        name = File.basename(path)
        name = name.force_encoding('UTF-8') if name.encoding == Encoding::BINARY
        name.encode('UTF-8', invalid: :replace, undef: :replace)
      end

      # Capybara routes `Element#drop` here with a flat list of paths /
      # Pathnames / Hashes: a drag from outside the page released over the
      # element. Its files are the user's from disk, as an `attach_file`'s are.
      def drop(handle, args)
        tick_real_time
        invalidate_find_cache
        ensure_alive_after_tick(handle)
        items = args.flat_map {|arg| drop_items(arg) }
        released = false
        begin
          dom_call('dropOnto', handle, items)
          released = true
        ensure
          abandon_drag unless released
        end
      end

      # Element-to-element drag: Capybara's `Element#drag_to(target,
      # drop_modifiers:, html5:, delay:)` — the mouse pointer's own gesture: a
      # press on the source, a first small move, the pointer brought over the
      # target, a release. Whether that is HTML's drag and drop or the page's
      # own pointer handling is the engine's to tell from the press
      # (pointer.rs, drag_and_drop.rs); `html5:` says where the caller knows
      # better. The page is settled between the parts, as it is between a
      # user's — a real drag spans several frames, and libraries use the gaps
      # (SortableJS applies its ghost class from a `setTimeout` scheduled in
      # `dragstart`, and never reaches its reorder logic if `dragover` lands in
      # the same turn) — and `delay:` seconds of the page's time pass after the
      # press, and again before the release, as Capybara's Selenium driver
      # sleeps them (SortableJS's fallback polls the pointer on an interval).
      # `drop_modifiers` are the keys held from the approach on.
      def drag_to(source_handle, target_handle, html5: nil, drop_modifiers: [], delay: 0, **_opts)
        mark_action_baseline
        tick_real_time
        invalidate_find_cache
        ensure_alive_after_tick(source_handle)
        ensure_alive_after_tick(target_handle)
        mods  = modifier_flags(drop_modifiers)
        pause = lambda do
          settle
          advance_virtual_clock_ms((delay.to_f * 1000).round) if delay.to_f.positive?
        end
        at = dom_call('dragPress', source_handle, html5)
        if at
          released = false
          begin
            pause.call
            at = dom_call('dragNudge', source_handle, *at) || [*at, false]
            settle
            at = dom_call('dragOver', target_handle, *at, mods) || at
            pause.call
            dom_call('dragRelease', target_handle, *at.first(2), mods)
            released = true
          ensure
            abandon_drag unless released
          end
        end
        drain_after_user_action
      end

      # A `drag_to` or a `drop` that failed part-way holds no button from
      # then on, and a drag it was making is canceled (pointer.rs `ABANDON`)
      # — where its page can still be told: one that is gone ends its drag
      # itself (`end_stale_drag`).
      private def abandon_drag
        dom_call('dragAbandon')
      rescue StandardError
        nil
      end

      def drop_items(arg)
        case arg
        when Hash
          arg.map {|type, value| {'kind' => 'string', 'type' => type.to_s, 'value' => value.to_s} }
        when ->(x) { x.respond_to?(:to_path) }
          [dropped_file(arg.to_path)]
        when String
          [dropped_file(arg)]
        else
          []
        end
      end
      # (…a file there is none of refused before anything is dragged, as `attach_file` refuses one: the user can drag
      # only what is on disk)
      private def dropped_file(path)
        raise Capybara::FileNotFound, "cannot drop file, #{path} does not exist" unless File.exist?(path)

        {'kind' => 'file', 'file' => picked_file(path)}
      end

      def double_click(handle, keys = [], **opts)
        mark_action_baseline
        tick_real_time
        invalidate_find_cache
        ensure_alive_after_tick(handle)
        init = click_event_init(handle, keys, opts)
        raise_if_click_intercepted(handle, init)
        # UI Events: two full mousedown→mouseup→click chains, the second's count
        # 2 — whose press selects the word, and whose release ends in the
        # `dblclick` (pointer.rs `MousePointer`). Jspreadsheet (table-builder's
        # `.jss_worksheet`) enters edit mode on the inner mousedown; ProseMirror
        # reads the word selected as the `dblclick` fires.
        # (…refused before the first alone: a listener of it that hides the
        # element's frame leaves it a click made, no error in Chrome, one in Firefox)
        raise_if_refused dom_call('clickResolve', handle, init.merge('detail' => 1)), handle
        dom_call('clickResolve', handle, init.merge('detail' => 2))
        settle
      end

      # The modifier flags of a click's or a drop's keys (`[:shift, :alt]`), the engine's names (keys.rs `modifier`).
      def modifier_flags(keys)
        names = Array(keys).map(&:to_s)
        names.empty? ? {} : dom_call('keyModifiers', names)
      end

      # Resolve the click point against the element's laid-out box — the
      # same geometry `rect` / `obscured?` / `drag_to` and the page's own
      # `getBoundingClientRect` read, so a click lands where the page
      # believes the element is. `opts[:offset] == :center` means x/y are
      # relative to the element's centre (Capybara's w3c_click_offset
      # semantics); otherwise they're relative to its top-left, so the
      # point is the element's own origin plus the offset — including the
      # 8px body margin a real page has (confirmed in Chrome).
      #
      # This is exactly what the unified geometry buys: Capybara's own
      # click-offset fixture logs `event.clientX - this.getBoundingClientRect()
      # .left`, which only comes back as the requested offset when the
      # pointer we synthesize and the rect the page measures come from the
      # same layout. They are not the same BOX, though: WebDriver measures
      # its in-view centre point on the element's first client rect, which
      # for an inline that wrapped is its first fragment, not its bounding
      # box — whose centre is the paragraph text between its two lines.
      def click_event_init(handle, keys, opts)
        out = modifier_flags(keys)
        has_xy = opts[:x] || opts[:y]
        center = opts[:offset] == :center || !has_xy
        if has_xy || center
          rect = dom_call('pointerRect', handle)
          base_x = rect['x'].to_f + (center ? rect['width'].to_f  / 2.0 : 0.0)
          base_y = rect['y'].to_f + (center ? rect['height'].to_f / 2.0 : 0.0)
          # (WebDriver's in-view centre point, floored: "Let x be floor((left + right) ÷ 2.0)" — no driver's click is at a
          # fraction of a pixel)
          out['clientX'] = (base_x + opts[:x].to_f).floor
          out['clientY'] = (base_y + opts[:y].to_f).floor
        end
        out
      end

      def hover(handle)
        mark_action_baseline
        tick_real_time
        invalidate_find_cache
        ensure_alive_after_tick(handle)
        # The pointer moved over the element (`setHover`): the document's
        # hovered element — what `:hover` matches (Redmine's gantt tooltips
        # and context-menu submenus rely on it) — and the boundary events and
        # moves, as the engine sequences them (pointer.rs `MousePointer`).
        dom_call('setHover', handle)
      end

      def dispatch_event(handle, type, init = {})
        tick_real_time
        invalidate_find_cache
        ensure_alive_after_tick(handle)
        dom_call('dispatchEvent', handle, type.to_s, init)
      end

      # Capybara's `send_keys`, as Selenium sends its arguments: a String typed a character at a time; a Symbol a key by
      # its name (`:enter`, `:f5`) — a modifier's held for every key after it, to the end or `:null` (Selenium's
      # `send_keys(:shift, 'a', 'b')` types `AB`); an Array a chord, its parts pressed in turn and every modifier then
      # released. Each is handed over as an atom; the engine presses them (keys.rs `KeyGesture`) and refuses a name that
      # names no key, which raises here as Selenium raises. One gesture for them all: a microtask checkpoint follows each
      # listener and the event loop runs at each key's task boundary (`play_keys`), so an editor that reconciles its view
      # as each key lands (ProseMirror, Trix) sees them one at a time, as in a browser.
      def send_keys(handle, keys)
        mark_action_baseline
        tick_real_time
        invalidate_find_cache
        unless handle.zero?
          ensure_alive_after_tick(handle)
          raise_if_refused dom_call('keysRefusal', handle)
        end
        play_keys('sendKeys', handle, keys.map {|k| key_atom(k) })
        drain_after_user_action
      end

      # A gesture of the keyboard's (keys.rs `KeyGesture`) played, the event loop run at each of its task boundaries as far
      # as what is due by now — the tasks a keydown queued (a 0 ms timer, a `select` event) running before its keyup, and
      # a key's before the next key's, as Chrome and Firefox run them — and on to the next rendering opportunity where a
      # rendering update is owed (timers.rs `turn_until`). A boundary a navigation turn cut short (`'turn'`) has the turn
      # taken here, then the rest of the gesture asked for (`keyResume`), from that boundary on. A gesture left by a raise
      # is dropped, so the next one is not played under it.
      def play_keys(step, *args)
        realm = @current_realm_id
        answer = dom_call(step, *args, true)
        while answer == 'turn'
          paused = true
          @runtime.run_loop_step(0, SETTLE_MAX_ITER_TASKS)
          paused = false
          answer = keyboard_call('keyResume', realm)
        end
        raise ArgumentError, answer if answer.is_a?(String) && answer.start_with?('unknown key: ')

        answer
      ensure
        # (…a raise that left it under way drops it — never masking what was raised)
        begin
          keyboard_call('keyAbort', realm) if paused
        rescue StandardError
          nil
        end
      end

      # A call to the keyboard of a gesture begun in realm `realm` (nil: the page's): its realm's bindings, which go on
      # with it — or, the realm gone (a frame removed in the middle of it), the page's, the engine ending it
      # (keys.rs `answer_next`): no stale element, as there is none the gesture still acts on.
      private def keyboard_call(name, realm)
        return @runtime.call(name) if realm.nil? || !@runtime.frame_realm_alive?(realm)

        @runtime.realm_call(realm, name)
      end

      # The atom of one of `send_keys`' arguments (`send_keys`).
      private def key_atom(key)
        case key
        when Symbol then {'kind' => 'key', 'name' => key.to_s}
        when Array  then {'kind' => 'chord', 'parts' => key.map {|k| key_atom(k) }}
        else {'kind' => 'text', 'value' => key.to_s}
        end
      end

      def select_option(handle)
        mark_action_baseline
        tick_real_time
        invalidate_find_cache
        ensure_alive_after_tick(handle)
        dom_call('selectOption', handle)
        tick_real_time
        drain_after_user_action
      end

      def unselect_option(handle)
        mark_action_baseline
        tick_real_time
        invalidate_find_cache
        ensure_alive_after_tick(handle)
        # Single-select <select>s can't have a selection cleared per
        # HTML — Capybara surfaces this as `UnselectNotAllowed`. Ask
        # the JS side whether the option's parent select is `multiple`
        # before issuing the unselect; the answer doubles as the
        # "found the right ancestor" check.
        info = dom_call('optionContext', handle)
        if info.is_a?(Hash) && info['hasSelect'] && !info['multiple']
          raise Capybara::UnselectNotAllowed, 'Cannot unselect option from single select box.'
        end
        dom_call('unselectOption', handle)
        tick_real_time
        drain_after_user_action
      end

      # Take the form submission a `form.submit()` / `form.requestSubmit()`
      # planned (navigation_plan.rs `takeSubmission`). Called by user-action
      # entry points (click is the primary, but a `<select onchange="$
      # ('#form').submit()">` pattern reaches here through
      # select_option). Without this hop the planned submission (navigation_plan.rs)
      # is never taken and the form never actually navigates / POSTs.
      def consume_pending_form_submit
        pending = @runtime.call('takePendingFormSubmit')
        return unless pending.is_a?(Hash)
        # (…the main document's plan, which a frame's submission is routed past: its form submitted as that document's)
        in_top_context { submit_form_spec(pending) }
      end
      # Pin the URL the page is at as a user action BEGINS — the FIRST line of
      # every action entry (click / double_click / right_click / hover / set /
      # send_keys / select / unselect). A Turbo Drive Visit the action triggers
      # is async — its pushState may fire synchronously mid-action or in a LATER
      # find-poll tick (the test's `wait_for_loaded`) — so `note_url_changes`
      # uses this baseline to recognise the pre-action URL as the action's
      # starting point, not a walkable intermediate, and skip queuing it. Set at
      # action entry (NOT the tail drain, which runs after the pushState); must
      # precede the action's first `tick_real_time` so a deferred prior-page
      # timer firing in that tick is still measured against the pre-action URL.
      # Persists until the next action (so the async case is covered) and is
      # reset by `navigate` so a stale baseline can't leak across a document
      # boundary.
      def mark_action_baseline
        @held_back = nil
        note_url_changes
        @action_url_baseline = page_url
        # A NEW user action makes the previous action's intermediate-URL chain
        # stale outright — whatever a poller didn't walk by now belongs to a
        # story that is over. This, not the wall-clock age (which only backstops
        # action-less late reads), is the primary bound on the queue's lifetime.
        @recent_urls.clear if @recent_urls
        # A user action re-arms the polling grace directly: its consequences can
        # arrive through channels `polling?` cannot see yet — a streaming
        # websocket message still on the server's side (Mastodon posts a status,
        # the home-timeline update rides the stream a beat later). The grace used
        # to be armed only by a settle-gen bump observed WHILE @timers_active —
        # which the action's own settle usually provided incidentally — so a page
        # that went fully idle the instant the action finished left `wait?` false
        # and Capybara's very next matcher ran single-shot, racing the stream. A
        # real driver never stops waiting; this keeps ours polling for a bounded
        # window after every action while an untouched idle page still fails fast.
        @polling_grace     = POLLING_GRACE_POLLS
        @idle_settle_polls = 0
        waited_on_afresh
      end

      # Every user-action entry point (set / send_keys / select / unselect)
      # ends in this trio: drain any pending form submit, drain any
      # pending Element.click anchor activation, then settle the page.
      # Missing one site silently breaks the Stimulus filter pattern that
      # wires `link.click()` into input/change/keypress listeners.
      def drain_after_user_action
        consume_pending_form_submit
        consume_pending_navigation
        settle
        # Settle bails on first observable change, but Backburner-style
        # 500 ms debounces park behind a setTimeout that hasn't fired
        # yet. Drain one 600 ms window so input → debounce → parent
        # state propagation completes before the next Capybara call.
        @runtime.drain_timers(USER_ACTION_DRAIN_MS) if @timers_active && !step_cut?
        # (…and what the tasks that drain ran left to do: a timer's `link.click()` / `form.submit()`)
        drain_task_intents
      end

      # Yield on the first observable change. Each iter (a) drains
      # the chained-await/`.then` microtask queue a few rounds, (b)
      # checks the settle generation (`V8Runtime#settle_gen`) — bumped on every
      # DOM mutation / URL change — and bails if it ticked, otherwise
      # (c) advances the virtual clock to fire rAF / setTimeout that
      # the chain is parked on. Capybara's outer polling loop drives
      # the next iter on the next find / has_? — matching real
      # browsers' "one paint = one observable moment" semantics.
      #
      # This makes a user-action settle as cheap as ~4 evals when
      # the click immediately mutates DOM, and lets `wait_for_*`
      # helpers catch transient states like "modal removed before
      # the redirect_to Visit's render rebuilds it" — exactly the
      # window real browsers paint at.
      def settle
        settle_idle_style
        @step_cut = false
        start_gen = @runtime.settle_gen
        prev_gen  = start_gen
        worker_wait_deadline = nil
        SETTLE_MAX_ITER.times do
          deliver_async_channels
          break if @runtime.settle_gen > start_gen
          break unless @timers_active || async_io_pending?
          # ONE event-loop step replaces the old drain_microtasks(4)+drain_timers(32)
          # pair: it fires due timers, runs a per-task microtask checkpoint (so
          # chained .then / MutationObserver delivery interleave spec-correctly),
          # and runs the render phase — bailing INTERNALLY on the first settleGen
          # bump (yield_on_gen), which preserves the one-observable-boundary-per-poll
          # contract. maxMs 0 when no timer is active just flushes microtasks +
          # render for the work the deliveries above queued.
          ending_at_page_plan { @runtime.run_loop_step(@timers_active ? SETTLE_DRAIN_MS : 0, SETTLE_MAX_ITER_TASKS, yield_on_gen: true) }
          deliver_async_channels
          break if @runtime.settle_gen > start_gen || step_cut?
          # A background worker thread owes us a CONTRACTUAL reply (a swack / bcack /
          # fetch_response is posted under `ensure`, so it always comes) but hasn't posted it
          # yet. With no timer, `run_loop_step(0)` returns instantly, so busy-spinning the
          # remaining iterations would STARVE the worker thread of the GVL and it would never
          # process its inbox. Block briefly on the outbox instead: this releases the GVL (the
          # worker runs) and wakes the instant it posts. The popped event is parked in
          # outbox for the next deliver (`park_worker_reply`, which takes nothing from it). The budget is shared across the whole settle call, and
          # exhausting it bails to Capybara's outer poll loop — a genuinely stuck worker must not pin
          # every find's settle for SETTLE_MAX_ITER budgets. Gated on `worker_reply_pending?`, NOT
          # `worker_pending?`: `POSTED` (plain postMessage — a listen-only worker never
          # replies) and `BOOTING` have no matching reply, and blocking on them would
          # tax every settle on such pages with the full budget.
          # (…nor while a worker waits in place on another's answer — a dedicated worker's main script or sync XHR a service
          # worker answers, which owes a fetch: that answer comes as the window's time moves, a service worker's timer
          # running at it, which a window parked here would not move: `worker_awaits_worker?` — nor while every worker is
          # parked on its inbox, a `respondWith` waiting on its own timer: `workers_parked?`) — asked again at each poll of
          # the wait, not only as it begins: a worker answers the window's tick — and comes off its inbox at each quiet poll
          # of it — before its thread is back there, and one the window found on its way back parked a moment later, the
          # settle waiting out the whole budget for a reply that comes only as the window's time moves (a second of real
          # time, worker_lockstep_spec on a loaded CI runner). One parked meanwhile ends the wait as one parked to begin
          # with would have kept it from starting.
          if worker_reply_awaited?
            worker_wait_deadline ||= Process.clock_gettime(Process::CLOCK_MONOTONIC) + WORKER_ROUND_TRIP_BUDGET
            park_worker_reply(worker_wait_deadline) while worker_reply_awaited? &&
              Process.clock_gettime(Process::CLOCK_MONOTONIC) < worker_wait_deadline
            next if !@worker_host.outbox_empty?
            break if worker_reply_awaited?
          end
          # No progress this iter (no DOM/URL change observed) — the
          # remaining timers are queued for the future; bail and let
          # Capybara's wall-clock-driven poll loop drive the next tick
          # via `tick_real_time`. SSE / Worker channels keep us in
          # the loop as long as background threads have data queued.
          break if @runtime.settle_gen == prev_gen && !@runtime.has_ready_timer? && !async_io_pending?
          # Only image fetches in flight keeping us here? Yield the GVL briefly so their threads can finish inside this
          # settle — spinning empty zero-budget loop steps would starve exactly the threads waited on.
          Simulated.pause 0.005 if image_fetches_pending? && !@timers_active && !@runtime.has_ready_timer?
          prev_gen = @runtime.settle_gen
        end
        # Free the native state of what the settle's churn left unreachable — a CSSOM rule's or sheet's, a
        # TextDecoder's: pump the foreground message loop so V8's FinalizationRegistry cleanup callbacks
        # run (cssom.js, cascade.js, encoding.js). A no-op when nothing was collected. (A DOM node's slot
        # is freed by its handle, at the next node made — node_handle.rs.)
        #
        # The pump drains ALL pending foreground platform tasks (and runs a microtask checkpoint). This
        # driver models timers/promises on its own virtual-clock queues, NOT V8's platform queue, so the
        # only foreground tasks are FR cleanup callbacks: the driver's own are pure native frees (ruleDrop,
        # sheetDrop, textDecoderClose — no DOM mutation, no microtask), but a PAGE's FinalizationRegistry
        # callback is app code, which may mutate the DOM and queue microtasks — those land here, after the
        # settle quiesced, for the next poll to observe (a browser runs them as tasks, at no set time either).
        @runtime.pump_message_loop
        @find_cache_dirty = true
      end

      # Take the navigation an `el.click()` (Element.prototype.click) on an
      # `<a href>` planned (navigation_plan.rs `takeNavigation`). Avo's
      # boolean-filter / select-filter controllers respond to `input`
      # events by building the filtered URL and calling
      # `urlRedirectTarget.click()` on a hidden anchor; the click chain
      # starts from Ruby's `set_value_with_events` rather than
      # `click`, so without a parallel drain here the navigation stays
      # queued and the page never reloads.
      def consume_pending_navigation
        pending = @runtime.call('takePendingNavigation')
        return unless pending.is_a?(Hash) && pending['url']
        # (…the main document's plan: its hyperlink's href resolved against it, whichever frame `within_frame` entered)
        in_top_context do
          followed = drain_work_of(pending)
          follow_hyperlink(followed) if followed
        end
      end
      # What the handlers of the click that planned the navigation `pending` queued and is due — a `setTimeout(…, 0)`'s POST — run
      # before it, a download they planned begun: the navigation to make then, its request made at the time of the click as
      # Chrome 159 and Firefox 162 make it (2026-12-29), a later timer run only as its server takes its time. None where a task
      # of that work began another, which ended this one (HTML "set the ongoing navigation"; Chrome 159 ends `setTimeout(() =>
      # location = '/a'); link.click()` on `/a`, Firefox 162 on whichever answers first, and neither makes a document of both),
      # or planned a reload or a traversal — but where it followed a link in its turn, that one's, no more work run: an interval
      # that clicks a link and outlasts its own delay has the next click due at every step, each ending the navigation before
      # (Chrome gets to the link's page, Firefox never does).
      private def drain_work_of(pending)
        @runtime.run_loop_step(0, SETTLE_MAX_ITER_TASKS)
        run_posted_workers
        drain_async_channels
        consume_pending_download
        invalidate_find_cache
        if @session_history.page_navigation_ongoing?(pending['ongoing'].to_i)
          # (…its document asked already where another window's was made meanwhile: `ask_of_page_plan`)
          pending.merge('prompted' => @runtime.call('takenNavigationAsked')) if own_planned.nobits?(Native::OWN_RELOAD)
        else
          consume_planned_traversal
          @runtime.call('takePendingNavigation')
        end
      end
      # …and what the page's workers were posted by then run: a worker runs beside its page, a message's `fetch` sent though the
      # page goes on at once (Chrome 159 and Firefox 162) — each to its inbox's end, or to where it waits on another: a
      # bounded wait, none for one that has outlasted one already.
      private def run_posted_workers
        return if @workers.empty?

        deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + WORKER_ROUND_TRIP_BUDGET
        Simulated.pause WORKER_GVL_YIELD until @worker_host.workers_caught_up? || worker_awaits_worker? || Process.clock_gettime(Process::CLOCK_MONOTONIC) > deadline
      end
      # A hyperlink's new window (HTML "follow the hyperlink" with a target that names none): named by its target but
      # for `_blank` — a second link of the name navigates the window the first opened — with the opener `opener` says
      # (token_list.rs `noopener`), and loaded with its document's URL as the referrer (steps 8-9), under the policy its
      # `rel` / `referrerpolicy` set (`link_policy`: '' for its document's) — the document of realm `realm_id`'s, the
      # engine's to refer by (referrer.rs `navigationSource`) — and with the activation its window had as it was followed
      # (`user_activated`: navigation_plan.rs, navigables.rs `linkRoute`).
      def open_hyperlink_window(url, name:, opener:, link_policy:, user_activated:, realm_id:, blob: nil)
        # (…none of a realm gone since it was followed)
        made = new_window(realm_id, url, name, opener) or return
        @driver.open_aux_window(
          url,
          made:           made,
          source:         self,
          realm:          realm_id,
          activated:      user_activated,
          blob_snapshot:  blob,
          element_policy: link_policy
        )
      end
      # The new window the document of realm `realm` opens for `url` under the target name `name`, as the engine says it
      # is made — its `opener`, `name` and `sandbox` (navigables.rs `new_window`): with its opener where `opener`, unless
      # a cross-partition `blob:` URL or its opener policy severs it. (The pop-up blocker was asked as the hyperlink was
      # followed or the form submitted.)
      def new_window(realm, url, name, opener)
        @runtime.realm_direct_call(realm.to_i, 'newWindow', url.to_s, name.to_s, opener == true)
      end

      # The page navigated as the hyperlink's navigation `pending` says, by the page's document: its URL the one the engine
      # parsed as it was planned, against its document's base URL then (dom-nodes.js `anchorActivateNavigate`), with the blob a
      # `blob:` one was clicked with (a revoke by a handler of the click no matter).
      private def follow_hyperlink(pending)
        navigate_top_from(
          @current_realm_id.to_i,
          pending['referrer'],
          pending['url'].to_s,
          blob:           host_blob(pending['blob']),
          container:      pending['container'],
          user_activated: pending['userActivated'] == true,
          replace:        pending['replace'] == true,
          ongoing:        pending['ongoing'].to_i.nonzero?,
          prompted:       pending['prompted'] == true
        )
      end

      # `<a download>` clicked synthetically (file-saver's saveAs ships
      # a freshly-created anchor through `dispatchEvent(MouseEvent
      # 'click')`). The click's default action plans `{url, filename}` as a
      # download (navigation_plan.rs); we drain
      # here at every tick so the file lands in `downloads_directory`
      # before Capybara's `wait_for_download` polls. (…every one planned, by the page's document or a frame's or a window's
      # of this isolate: navigation_plan.rs `takeDownload`)
      def consume_pending_download
        while (pending = @runtime.call('takePendingDownload')).is_a?(Hash) && pending['url']
          save_download(pending)
        end
      end
      # …and the downloads this session saved, in order: each its URL and the file it was saved to
      # (`save_downloaded_response`).
      def saved_downloads = @saved_downloads || []

      # A download's resource saved to `downloads_directory` — `download` the one a hyperlink planned (navigation_plan.rs
      # `takeDownload`: its URL, file name, the realm whose document planned it, the link's referrer policy and a `blob:`
      # URL's blob as it was followed), by that document, which its sandbox may refuse (`save_downloaded_response`): a
      # `blob:` URL's bytes from the page — or, another window's, the registry — a `data:` URL's its own, anything else fetched — each named as any download is (downloads.rs `filename`: the hint a file's
      # name alone, never a path).
      def save_download(download)
        url, filename, realm = download['url'].to_s, download['filename'].to_s, download['realm'].to_i
        from_document(realm) do
          if url.start_with?('blob:')
            blob = host_blob(download['blob']) || read_blob_for_window(url)
            save_downloaded_response(url, {'content-type' => blob[:type]}, [blob[:bytes].to_s], hint: filename) if blob
          elsif url.match?(/\Adata:/i)
            save_data_url(url, hint: filename)
          else
            download_link(url, filename, realm, download['policy'].to_s)
          end
        end
      end

      # `Node#submit(*)` (Capybara DSL) hits here: the form the node is, or is in, submitted — none its document's sandbox or
      # policy refuses, as `form.submit()`'s steps have it.
      def submit_form(handle)
        tick_real_time
        invalidate_find_cache
        submit_form_spec(dom_call('formSubmitted', handle))
      end

      def title
        tick_real_time
        @runtime.call('documentTitle').to_s
      end

      # The differences CSIM_ARENA_VERIFY=1 found between this browser's trees and their arena copies since the last
      # call (the spec harness asks at a session's end).
      def take_arena_verify_failures = @runtime.take_arena_verify_failures

      # `page.html` inside a `within_frame` block returns the frame document's
      # source (Selenium parity), so route through the active realm.
      def html
        tick_real_time
        dom_call('documentHtml').to_s
      end

      # The trace's screenshot: the painted page as a data URL, or nil if anything at all went
      # wrong. Deliberately silent — a trace step with no image is a smaller loss than a suite that
      # fails while recording why it failed.
      #
      # Refuses once this browser's trace has been handed over (`@trace` nil, `@pending_trace` set
      # by `reset!`): the page has been rebuilt by then, so what there is to paint is the BLANK one
      # the reset installed. A host that persists after its own teardown — Minitest's
      # `after_teardown` chain — would otherwise store that white rectangle as "the state the
      # failing example ended in", which is worse than storing nothing.
      def trace_screenshot
        return nil unless @trace

        png = screenshot_png(tick: false)
        png && "data:image/png;base64,#{[png].pack('m0')}"
      rescue StandardError
        nil
      end

      # PNG bytes for the current page, painted from the layout the driver already holds
      # (ext/csim_native/src/paint.rs). Routed through the active realm like `html`, so a screenshot taken
      # inside a `within_frame` block shows that frame.
      # `tick`: a page-facing screenshot advances the clock like any other read, but one taken to
      # RECORD what happened must not — a trace is an observer.
      def screenshot_png(full: false, tick: true)
        tick_real_time if tick
        out = dom_call('screenshot', full)
        return nil unless out.is_a?(Hash) && out['refId']

        # The painter wrote the PNG (natively) and stashed it here, returning an id for it.
        transfer_buffer_fetch(out['refId'])
      end

      def status_code
        take_plans_left
        @last_response_status
      end

      # Rack 3 lowercases header names; Capybara tests do `['Content-Type']`.
      def response_headers
        take_plans_left
        Browser.capitalized_headers(@last_response_headers)
      end

      # Headers as Capybara's drivers name them: each word capitalized.
      def self.capitalized_headers(headers)
        (headers || {}).each_with_object({}) {|(k, v), h|
          h[k.to_s.split('-').map(&:capitalize).join('-')] = v
        }
      end
      # (…and the header map it answers with)
      def record_response(status, headers)
        @last_response_status  = status
        # (…a header list given as pairs a map of them, a repeated name's fields all kept: response_headers.rs `header_map`)
        @last_response_headers = header_map(headers)
      end
      # The browsing context group this window is of — a new one (`initialize`): a window a Browser hosts is of a group of
      # its own, its pop-ups with their opener realms of its isolate — whose name keys its agent clusters
      # (realm_location.rs `agent_cluster_key`): a WebAssembly.Module crosses to another group's realm as a `messageerror`.
      # (coop.rs `Group`)
      attr_reader :browsing_context_group
      # …and the number its session history goes by (session_history.rs `HISTORIES`), which its realms read.
      def session_history_id = @session_history.id
      # …and its target name (`window.name`), its active document state's (session_history.rs `State::name`): a new window
      # named as it opens, the one a name finds.
      def window_name = @session_history.name
      def window_name=(name)
        @session_history.name = name.to_s
      end
      # …and its top-level traversable, whose session history it is (session_history.rs): whether it closed, and what was
      # asked of it (the navigation it was opened for, its close).
      def traversable = @session_history
      # The policy container of realm `realm`'s document (0 the page) now: what a navigation it begins snapshots — none
      # of a realm gone.
      def policy_container(realm) = navigation_source(realm)&.fetch(:policy_container)
      # HTML "create and initialize a Document object": what the document a navigation commits at `url` is made of — the
      # engine's decision, in the isolate, where what the documents involved are of is (document_init.rs `documentInit`,
      # `params` as that reads them: what of them it reads named by their realms) — of its response's `status` and
      # `headers` (nil none) as the engine reads them; the host's to make it in a realm and load.
      def document_init(url, status: nil, headers: nil, **params)
        params[:response] = Native.document_response(status&.to_i, headers) if headers
        @runtime.call('documentInit', params.merge!(url: url.to_s, loopback: loopback_stand_in?))
      end
      # …the page's next document's: of its response's `status` and `headers`, at the page's URL, its referrer the Referer its navigation
      # sent (`referrer`) — `made` what its navigation makes of it besides; controlled where
      # a fetch made it (`controlled` false: a `javascript:` URL's, an initial about:blank) by the worker its URL matches in
      # its own top-level site. (…a top-level about:blank or `blob:` document by none, a window's too: Service Workers
      # §2.5.1 would give it its creator's, but §2.5 says it is "not fully specified yet", and Chrome 157 and Firefox 159
      # agree on none — measured 2026-11-25: a pop-up its controlled opener navigates to either fetches from the network,
      # its `controller` null)
      # (…its policy container the one its entry kept, a reload's or a traversal's — kept by it where it is a new one's:
      # document_init.rs)
      private def page_document_init(status, headers, referrer, controlled: true, **made)
        url = page_url.to_s
        sw  = [@sw_partition, Native.site(url).to_s] if controlled && http_url?(url) && sw_registered?
        document_init(url, status: status, headers: headers, referrer: referrer.to_s, sw: sw, entry: active_entry(@session_history), **made)
      end
      # The session history entry `history`'s top-level navigable is at, as the engine names it — none of a history with
      # no entry yet (a window at its initial about:blank).
      private def active_entry(history) = (id = history.active(0)) && [history.id, id]
      # HTML "create a new top-level traversable": a new window's initial about:blank, made with the window — a new opaque
      # origin, of no creator (a window this one opens without its opener) — and completely loaded as it is, no parse run
      # and no `load` fired (Chrome and Firefox measured: none at the window `open(url)` returns, none at `open()`'s), no
      # session history entry of it; the navigation the window was opened for, if any, a task of its own after
      # (Driver#open_aux_window), which replaces it — one to about:blank none, the document at its URL instead.
      def open_initial_document(url = 'about:blank')
        self.page_url = url
        boot_response_into_ctx('', ABOUT_BLANK_RESPONSE, initial: true, origin: 'null', controlled: false)
      end

      def set_header(name, value)         ; @sticky_headers[name.to_s] = value.to_s ; end
      # Capybara's `current_window.resize_to(w, h)` lands here; the
      # ahoy hamburger test (mobile breakpoint at 425×694) and any
      # responsive-utility-aware test (Tailwind `m:` show / hide,
      # bootstrap `.d-md-flex`, …) depends on this surfacing through
      # the JS-side `innerWidth` / `innerHeight` so the cascade's
      # `mediaMatches` and `matchMedia()` evaluate against the test's
      # chosen viewport instead of the 1024×768 default.
      # Sticky defaults applied at `reset!`. Used by the driver to
      # carry mobile viewport / user-agent across per-test resets —
      # without these the second mobile-tagged spec sees the desktop
      # default. The user-agent also flows into `navigator.userAgent`
      # on every VM rebuild so JS-side UA branches (Discourse's
      # `viewport_based_mobile_mode = false` path) resolve correctly.
      attr_reader :default_viewport, :default_user_agent, :session_partition, :sw_partition, :window_number
      # Whether the session's pointer is a touchscreen (the driver's `touch:`), whether its media elements play with no
      # user activation (the driver's `autoplay:`), and whether a script opens no window without one (the driver's
      # `popup_blocking:`, off unless it says so), told every document as it boots.
      attr_accessor :touch_input, :autoplay, :popup_blocking

      def default_viewport=(vp)
        @default_viewport = vp
        set_viewport(*vp) if vp
      end

      def default_user_agent=(ua)
        @default_user_agent = ua
        @runtime&.user_agent_changed(ua)
      end

      def set_viewport(w, h)
        @viewport_width  = w.to_i
        @viewport_height = h.to_i
        invalidate_find_cache
        # One slot for the viewport (the engine's, viewport.rs): `innerWidth` / `innerHeight` are
        # `[Replaceable]` accessors over it, and the `@media` cascade and the layout engine read it
        # directly. Every live frame's content box moves with it — a frame lays out against its
        # container — handed on by the resize steps below.
        @runtime.call('setViewport', @viewport_width, @viewport_height)
        # Recompute the cascade `@media` rules against the new
        # viewport so visibility checks (Capybara `visible?`,
        # `getComputedStyle().display`) re-reflect mobile-breakpoint
        # `display: none` / `display: block` flips. Without this the
        # style engine keeps the pre-resize media answers.
        @runtime.call('rebuildCascade') if @document_handle.to_i > 0
        # …and the resize steps, now rather than at the next rendering update, which a page with
        # nothing scheduled never runs: the window's `resize`, then each frame's whose container the
        # new size moved — and after them the media queries' evaluation, the `matchMedia` listeners'
        # `change`s (Discourse's viewport-based mobile/desktop class swap), the window's then its frames'.
        if @document_handle.to_i > 0
          @runtime.call('resizeSteps')
          @runtime.call('mediaQuerySteps')
        end
        nil
      end
      def viewport_width                  ; @viewport_width  || SCREEN_SIZE[0] ; end
      def viewport_height                 ; @viewport_height || SCREEN_SIZE[1] ; end
      # What `maximize` / `fullscreen` restore. A driver configured with a viewport is a mobile
      # session (`default_viewport`, the same channel `reset!` uses to keep it mobile across
      # resets), and maximizing must not silently promote it to desktop — its "display" is the
      # viewport it was built with.
      def screen_size                     ; @default_viewport || SCREEN_SIZE ; end
      # Capybara's `page.go_back` / `go_forward`, the user's back and forward buttons: the page's session history traversed
      # as its `history.go(delta)` would (`traverse_history`). A user action like any other: the URL the page is at as it
      # begins its starting point, no intermediate a polling `current_url` walks — what the outgoing page's due timers do
      # first included (`mark_action_baseline`).
      def go_back
        mark_action_baseline
        traverse_history(0, -1)
      end
      def go_forward
        mark_action_baseline
        traverse_history(0, +1)
      end
      # The session history of realm `realm`'s document — the page's (0), or a window's `window.open` made in this isolate —
      # traversed by `delta` (HTML "traverse the history by a delta", the user's as a script's): queued on its traversal
      # queue as its `history.go(delta)` queues it (history.js `traverseHistory`) but with no task, applied at once
      # with those queued before it — no script of the page's on the stack, as its task would, run first: a move within
      # the documents made, one that makes a document again planned, which the driver takes with what else is planned
      # (`drain_task_intents`) — none asked where nothing is.
      def traverse_history(realm, delta)
        invalidate_find_cache
        @runtime.realm_call(realm, 'traverseHistory', delta.to_i, true)
        @runtime.realm_call(realm, 'applyOwnTraversals', true)
        consume_planned_traversal if realm.zero?
        drain_task_intents if pending_nav_intent? || (!realm.zero? && windows_planned?)
      end

      # The traversals the page's `history` queued (session_history.rs `historyTraverse`), each applied by the engine as its
      # task runs (`applyTraversal`) — or, before that, as the driver takes what the page planned: ahead of any navigation
      # planned with them, which one that makes a document again lets go of (HTML "apply the history step" sets the ongoing
      # navigation to "traversal"), where one makes a document again — whose task would have gone ahead of the page's own
      # navigations — or the host has a navigation of the page's to take; else they wait for their task, which runs after
      # what is due now. Then the one the engine planned for the host applied (`consume_planned_traversal`).
      # (…`at_turn` as the navigation turn hands over what it made due, these with it: none waits for another)
      private def apply_planned_traversals_before_navigations(at_turn: false)
        if @session_history.queued? && (@session_history.queued_documents? || pending_navigation_besides_traversals?)
          @runtime.call('applyOwnTraversals', true, at_turn)
        end
        consume_planned_traversal
      end

      # The traversal of the page's session history the engine planned for the host (navigation_plan.rs `takeTraversal`) —
      # one that makes the page's document again (by its delta), or one that moves a frame of it (`traverse_navigables_of`)
      # — applied (`apply_history_step`), then those queued after it, which waited for it, from the step it went to: round
      # after round while one is planned. (…each failing alone)
      # One that moves a frame a task of the page's planned waits for the event loop's navigation turn, as the host's
      # navigations of frames do, the tasks due before it run first — those the host applied, the driver's own among them,
      # it takes at once (navigation_plan.rs `frame_traversal_due`). (…none asked of the page where none is planned:
      # session_history.rs `planned_for_host`)
      def consume_planned_traversal
        return unless @session_history.traversal_planned?

        # (…a form's submission or a link's navigation it ends told and asked of first, as each navigation is)
        if @runtime.call('traversalEnds', false)
          tell_planned_submission
          prompt_page_to_unload if @runtime.call('traversalEnds', true)
        end
        while (planned = @runtime.call('takeTraversal'))
          kind, *plan = planned
          invalidate_find_cache
          begin
            if kind == 'traverse_navigables'
              traverse_navigables_of(0, *plan)
            else
              apply_history_step(@session_history, @session_history.apply_by(plan[0].to_i), by_user: plan[1] == true)
              @runtime.call('applyOwnTraversals', true)
            end
          rescue StandardError => e
            log_console('warn', "history traversal failed: #{e.message}")
          end
        end
      end

      # A traversal of the page's session history, or of that of a window `window.open` made in this isolate, realm `top` —
      # `history` — applied: HTML "apply the history step", whose steps the engine takes (session_history.rs `Applying`)
      # and the host runs, one at a time, each answered: the tasks due on the page it leaves run first (whether they ran),
      # the page asked whether it may be unloaded and its document made again of its entry, the state its controls were
      # left in given it; or its frames asked (`unload_traversed_frames`), its navigables moved within their documents
      # (`update_document_for_history_step`), its frames' documents made again of their entries — the step what the
      # documents made leave it, its navigables traversing no more, done or not. (…`by_user` the user's: the documents it
      # makes made by no document's request, `replay_history_entry`)
      # (…what the page's flushed tasks planned put back where its document was not made again after all — a step that
      # keeps it, a response that makes none: the page stays, and what they planned still stands, taken once the traversal
      # is in; a document made let it go: `boot_response_into_ctx`)
      private def apply_history_step(history, applying, top: 0, by_user: false)
        realms  = {}
        flushed = answer = nil
        while (step = history.next_step(applying, answer))
          command, *args = step
          answer = run_history_step(history, realms, command, *args, top: top, by_user: by_user)
          flushed ||= command == 'flush' && answer
        end
      ensure
        history.end_apply(applying)
        restore_flushed_nav_intents if flushed
      end
      # …one of its steps (session_history.rs `Command`), run: its answer. (…`realms` its frames' realms, by navigable, as
      # they were asked)
      private def run_history_step(history, realms, command, *args, top:, by_user:)
        case command
        when 'flush'
          flush_outgoing_page_init if (flushing = @timers_active)
          flushing
        when 'prompt_page'
          (top.zero? ? prompt_page_to_unload(traversal: true) : @runtime.realm_call(top, 'promptToUnload', true)) != false
        when 'replay'
          if top.zero?
            replay_history_entry(args[0], step: args[1], by_user: by_user)
          else
            realms[:window] = navigate_window_realm(top, 'traverse', [args[1], args[0], by_user])
          end
          nil
        when 'restore_form_state'
          if top.zero?
            restore_form_state(args[0])
          elsif (window = realms[:window]).is_a?(Integer) && @runtime.frame_realm_alive?(window) && (state = history.entry(args[0])[:form_state])
            @runtime.realm_call(window, 'restoreFormState', state)
          end
          nil
        when 'unload_frames'
          unload_traversed_frames(args[0], realms)
        when 'same_document'
          update_document_for_history_step(*args, top: top)
          nil
        when 'navigate_events', 'traversal_declined'
          tell_navigations(command == 'navigate_events' ? 'fireTraverse' : 'traversalDeclined', args[0], top: top, by_user: by_user)
          nil
        when 'make_frame'
          realm = realms[args[0]]
          traverse_frame_to_entry(realm, history, args[1], by_user: by_user) if realm && @runtime.frame_realm_alive?(realm)
          nil
        end
      end
      # …the documents of the navigables it moves — `changes`, each with the entry it goes to — told of it, or that it comes
      # to nothing, by `step` of their bindings (navigation.js): what their `navigation` hears of a traversal.
      private def tell_navigations(step, changes, top:, by_user:)
        changes.each do |nav, entry|
          realm = nav.zero? ? top : navigable_realm(nav)
          @runtime.realm_call(realm, step, entry, by_user) if realm && (realm.zero? || @runtime.frame_realm_alive?(realm))
        end
      end
      # …the frames of navigables `navs` whose documents it makes again each asked whether it may be unloaded, before its
      # step applies — what its handlers would do to the session history taken by none, as the page's are (Chrome and
      # Firefox: the step stands) — and the entry it leaves snapshotted, so a traversal forward again restores it, keeping
      # how it was reached (a POST entry re-POSTs), at the URL its document was at as they were asked (a handler may move
      # its location): of each, nil where it has no document, true where it may be unloaded, false where a handler removed
      # it — its navigation asking it no second time (`prompt_to_unload_frame`); or false for all of them, the user having
      # declined to unload one (HTML "check if unloading is canceled": the step aborted).
      private def unload_traversed_frames(navs, realms)
        navs.each {|nav| realms[nav] = navigable_realm(nav) }
        urls  = navs.to_h {|nav| [nav, realms[nav] && frame_realm_url(realms[nav])] }
        shown = false
        asked = navs.map {|nav|
          next unless (realm = realms[nav])

          prompt_to_unload_frame(realm, traversal: true, shown: shown).tap {|ok| shown ||= %i[shown canceled].include?(ok) }
        }
        return false if asked.include?(:canceled)

        asked.map!.with_index {|ok, i| ok && @runtime.frame_realm_alive?(realms[navs[i]]) }
        navs.zip(asked) {|nav, ok| leave_frame_entry(realms[nav], urls[nav]) if ok }
        asked
      end
      # …navigable `nav` (0 its top-level one: the page's, or window realm `top`'s) moved within the document it is at to an
      # entry at `url` of classic history API state `state` (HTML "update document for history step application", the
      # bindings' `updateForHistoryStep`): its location the URL, a `popstate` with the state, and — `hashchange`, its
      # fragment moved — a `hashchange` queued.
      # (…from entry `from` of its session history to `to`, which keep where the document was scrolled to)
      private def update_document_for_history_step(nav, url, state, hashchange, from, to, top: 0)
        realm = nav.zero? ? top : navigable_realm(nav)
        return unless realm && (realm.zero? || @runtime.frame_realm_alive?(realm))

        @runtime.realm_call(realm, 'updateForHistoryStep', url, state, hashchange, from, to)
      end
      # …one a window of this isolate, realm `realm`, planned that makes its document again — at `step`, of `entry`
      # (navigation_plan.rs `takeWindowNavigations`) — applied as the page's is (`apply_history_step`: the window asked,
      # its document made again, its controls' state restored); then, its navigable traversing no more whichever became of
      # it, those queued behind it, which waited for it, applied from the step it went to.
      private def traverse_window(realm, step, entry, by_user)
        return unless (history = window_history(realm))

        key = @runtime.window_key(realm)
        apply_history_step(history, history.apply_replay(step, entry), top: realm, by_user: by_user)
        window = window_realm_made(key)
        @runtime.realm_call(window, 'applyOwnTraversals', true) if window && @runtime.frame_realm_alive?(window)
      end
      # …one the engine planned for the host of the page or a window of this isolate, realm `realm` (navigation_plan.rs
      # `FrameTraversal`: `changes` flat — the navigations of the frames whose documents it makes again let go of as it
      # was planned; `by_user` the user's) — then those queued after it, which waited for it, from the step it went to.
      private def traverse_navigables_of(realm, by_user, step, *changes)
        return unless (history = realm.zero? ? @session_history : window_history(realm))

        apply_history_step(history, history.apply_step(step, changes.each_slice(3).to_a), top: realm, by_user: by_user)
        @runtime.realm_call(realm, 'applyOwnTraversals', true) if realm.zero? || @runtime.frame_realm_alive?(realm)
      end

      # The history entry the page's document leaves — noted by the engine as a navigation of it begins, before its entry is
      # made (navigation_commit.rs) — takes the OUTGOING document's scroll position and form-control state once that document is unloaded, its
      # handlers run, its VM still live (`boot_response_into_ctx`), so a later back/forward traversal to it restores the
      # values the user, a script or its pagehide handler set (HTML "persisted user state"), not the markup defaults:
      # Chrome keeps a value a pagehide handler writes, as a frame's entry keeps it (`frame_document_unloaded`).
      private def capture_left_page_state
        id = @session_history.take_leaving
        return unless id && (state = @runtime.call('capturePersistedState', id))

        @session_history.update(id, {form_state: state})
      end

      # Re-apply a history entry's captured form state after its document has been
      # rebuilt. The JS setters set the dirty value flag WITHOUT firing
      # input/change, so a restored value doesn't look like a fresh user edit.
      def restore_form_state(id)
        return unless (state = @session_history.entry(id)[:form_state])
        @runtime.call('restoreFormState', state)
      end

      # `is_reload` distinguishes a RELOAD of the current entry (`refresh`) from a
      # history TRAVERSAL (`go_back`/`go_forward`) — a controlling SW observes the
      # difference on `event.request.isReloadNavigation` / `.isHistoryNavigation`.
      # (…its document made with the entry's classic history API state — `history.state` before its scripts run, as a
      # reload or a traversal to it gives it, HTML "update document for history step application")
      # (…`user_activated` a reload's: whether the document it reloads had transient activation as it began — HTML's source
      # snapshot of the navigable's active document — a traversal's none)
      # (…`by_user` the user's — through a user interface element, the driver's own `refresh` / `go_back` — a reload's
      # judged as the request it reloads was, cross-site or not: RFC 6265bis §5.2. A script's — `location.reload()`,
      # `history.back()` — made by the page's document: HTML "apply the history step", no source snapshot given, the
      # navigable's active document's is its fetch client, its user involvement none — its Sec-Fetch-Site, a re-post's
      # Origin and its cookies' site that document's, as any of its navigations' (`navigate_top_from`: one of an opaque
      # origin cross-site to every URL, its Origin `null`). Chrome, measured 2026-10-30: `same-origin` and the page's own
      # Origin, a page a cross-site link or form led to too; a sandboxed page's `cross-site`; Firefox's `history.back()`
      # `same-origin`. A user's traversal or reload is made by none: Sec-Fetch-Site 'none', a re-post's Origin the one it
      # was first sent with — its request's client the page's document all the same, by whose origin its redirect-taint
      # is walked (`navigate`): the same step of HTML's, "as if navigable navigated itself".)
      # (…`step` a traversal's, the step it goes to: the entry's document made again at it)
      def replay_history_entry(id, step: nil, is_reload: false, user_activated: false, by_user: false, prompted: false)
        return unless id

        # (…at its URL, a POST's that POST again — which a reload re-posts and a traversal does not: navigation_commit.rs
        # `posts_none` — referred as the entry's document's request was, HTML's document state — its request referrer, the
        # one Fetch determined, "no-referrer" the empty string, under the policy it was first sent under:
        # navigation_commit.rs `Commit::sent` — a reload's too, HTML "create navigation params by fetching" (Firefox 159;
        # Chrome 157 sends the page's own URL: the text over it); a `blob:` URL's document of the blob its entry kept,
        # revoked since or not: all the engine's, navigate.rs `Machine::new`, `request`, navigation_commit.rs `keep_blob`)
        navigate(
          nil,
          history_handling: is_reload ? 'reload' : 'traverse',
          traversal:        step && [step, id],
          replayed:         id,
          initiator:        (navigation_source(0) unless by_user),
          user_activated:   user_activated,
          prompted:         prompted
        )
      end
      def active_element_handle
        tick_real_time
        h = dom_call('activeElement').to_i
        h.zero? ? nil : h
      end
      # Session-level keystrokes (`page.send_keys`), to what is focused — in a shadow tree too — or the body where nothing
      # is.
      def send_session_keys(keys)
        # The keys as one `send_keys` of no element's (handle 0) — the engine reads them as an element's are (a modifier
        # held to the end or `:null`, an array a chord: keys.rs `KeyGesture`), each key going where focus is as it is
        # pressed; backtab Shift + Tab.
        send_keys(0, Array(keys).map {|k| k == :backtab ? [:shift, :tab] : k })
      end

      attr_reader :trace, :pending_trace, :trace_mode

      TRACE_MODES = {'off' => :off, 'on-failure' => :on_failure, 'full' => :full}.freeze
      private_constant :TRACE_MODES

      def parse_trace_mode(raw)
        return :on_failure if raw.nil? || raw.empty?
        TRACE_MODES[raw] || raise(ArgumentError, "CSIM_TRACE must be one of #{TRACE_MODES.keys.join(', ')}; got #{raw.inspect}")
      end

      def start_trace(metadata = {})
        @trace = Trace.new(metadata: metadata)
        tell_console_wanted
      end

      # Persist `trace` (defaults to live or pending) to `path` and
      # return the path. Doesn't clear — `clear_trace!` is the explicit
      # follow-up so a caller can inspect after writing if it wants.
      def finish_trace_to(path, trace = (@trace || @pending_trace))
        return nil unless trace
        trace.write_json(path)
      end

      def clear_trace!
        @trace         = nil
        @pending_trace = nil
        tell_console_wanted
      end

      # Wraps a driver action so the trace records description, urls,
      # console / network activity, and (on action error / full mode)
      # a post-action DOM snapshot. Re-entrant: nested recorded actions
      # (label-click → click, session send_keys → send_keys) let the
      # outer step own the boundary and the inner just yields.
      #
      # `description` is a String or Proc — Procs are lazy-evaluated
      # only when a step is actually being recorded, so the off-path
      # doesn't pay `describe_node_handle`'s V8 round-trip.
      def record_action(kind, description)
        # Off-mode: no autostart, only proceed if a trace was started
        # explicitly via `driver.start_tracing`. Hot path for users
        # who set CSIM_TRACE=off.
        return yield if @trace.nil? && @trace_mode == :off
        if @trace.nil?
          @trace = Trace.new(metadata: {auto_started_at: Time.now.getutc.iso8601(3)})
          tell_console_wanted
        end
        return yield if @recording_action
        @recording_action = true
        desc = description.is_a?(Proc) ? description.call : description
        @trace.begin_step(kind, description: desc, url_before: page_url)
        error = nil
        begin
          yield
        rescue => e
          error = {class: e.class.name, message: e.message}
          raise
        ensure
          # `full` mode serializes the document after every action; the
          # default `on_failure` mode only snapshots when an action
          # errored. The V8 round-trip + DOM serialize is the
          # expensive part of trace recording, so skipping it on the
          # happy path is the whole point of the default.
          snapshot = error || @trace_mode == :full
          # The DOM snapshot follows the same one-per-ACTION rule the screenshot does. Capybara
          # records a step per RETRY, and serializing on each is the expensive half of tracing:
          # measured, one click under an overlay that never clears records 183 attempts inside its
          # 2 s wait — and, before this, 183 DOM serializations with it, 110 KB
          # of JSON for ONE click on a trivial page.
          dom      = snapshot && !@trace.retrying_failure?(kind, desc) ? html : nil
          # A screenshot only in `full` mode, and there only for an action that SUCCEEDED. Painting
          # a failure would put the paint inside Capybara's retry window — measured, 33 ms for a
          # SMALL page and 236 ms for a 2000-row table — and an action a retry would have rescued
          # starts failing because we photographed the first attempt: a click waiting on an overlay
          # went from 35 ms to 563 ms. It is also the wrong frame: of a retried action, the
          # interesting one is the attempt that finally worked. What a failure looks like is
          # captured once, after the example, where no wait window is running (`TracePersistence`).
          shot     = @trace_mode == :full && error.nil? ? trace_screenshot : nil
          @trace.finish_step(url_after: page_url, dom_after: dom, shot_after: shot, error: error)
          @recording_action = false
        end
      end

      # Resolved once — log_console fires for every page console.* line
      # (CLAUDE.md rule 3: no per-call ENV reads on hot paths).
      CONSOLE_STDERR = Simulated.env_flag?('CSIM_CONSOLE_STDERR')

      def log_console(severity, message)
        # Diagnostic mirror: surface page console output on stderr regardless
        # of trace state (engine bring-up / CI triage).
        warn "[console:#{severity}] #{message.to_s[0, 300]}" if CONSOLE_STDERR
        return unless @trace&.recording?
        @trace.log_console(severity, annotate_console_message(severity, message))
      end

      # A line the page's console printed (console.js `logger`), at its log level — or, at 'pageerror', an uncaught
      # exception or unhandled rejection no handler of the page's cancelled (`logUncaught`), `error` its
      # [name, message, stack]: to the suite's listeners (`listen_page_event`), then the trace, as a `console.error` line.
      def page_console(severity, message, error)
        if severity == 'pageerror'
          emit_page_event('pageerror', *error)
          severity = 'error'
        else
          emit_page_event('console', severity, message.to_s)
        end
        log_console(severity, message)
      end

      # The page events a suite listens to (Driver::FakePlaywrightPage#on): a console line ('console': the level and the
      # text), an uncaught error ('pageerror': its name, message and stack) and a dialog ('dialog': its type, message and
      # default value, and a function to answer it with) — `handler` called with each as it comes, until the session's
      # reset, as a Playwright page's listeners go with its context. A console line crosses from the page only while
      # something wants it (`console_wanted?`).
      PAGE_EVENTS = %w[console pageerror dialog].freeze
      def listen_page_event(event, handler)
        raise ArgumentError, "no page event #{event.inspect} (one of #{PAGE_EVENTS.join(', ')})" unless PAGE_EVENTS.include?(event)

        ((@page_listeners ||= {})[event] ||= []) << handler
        tell_console_wanted
      end

      private def emit_page_event(event, *args)
        @page_listeners&.[](event)&.each {|handler| handler.call(*args) }
      end
      # Whether the page's console lines are wanted on this side: by a trace, a listener, or the stderr mirror — what
      # every document of this isolate is told as it boots (`bootContext`, V8Runtime#seed_realm_bridge)…
      def console_wanted? = !@trace.nil? || !@page_listeners.nil? || CONSOLE_STDERR
      # …and as it changes, every document live: the page's, and each frame's and window's of it.
      private def tell_console_wanted
        wanted = console_wanted?
        @runtime.call('setTraceActive', wanted)
        @runtime.frame_realm_ids.each do |realm|
          @runtime.realm_call(realm, 'setTraceActive', wanted) if @runtime.frame_realm_alive?(realm)
        end
      end

      # info/debug/log lines almost never carry stack traces — keep them
      # out of the regex pass so per-call cost stays at the severity gate.
      # (…an error's or a warning's frames annotated as it is read: `StackResolver#annotation`, `Trace#resolve!`)
      ANNOTATABLE_SEVERITIES = %w[error warning warn].freeze
      def annotate_console_message(severity, message)
        return message unless ANNOTATABLE_SEVERITIES.include?(severity.to_s)
        return message unless message.is_a?(String) && message.include?('://')
        stack_resolver.annotation(message)
      end

      def stack_resolver
        @stack_resolver ||= StackResolver.new(self)
      end

      # The source map module `url` names in its `sourceMappingURL` comment, read out of its text `src` as it is
      # compiled — a module with no such comment forgets one it had.
      def note_module_source_map(url, src)
        directive = StackResolver.mapping_url(src)
        directive ? (@module_source_maps ||= {})[url.to_s] = directive : @module_source_maps&.delete(url.to_s)
      end
      # …the one script `url` named as it ran — a module's, or a classic script's, which the bridge keeps (`noteSourceMap`)
      # — or nil.
      def source_map_of(url)
        @module_source_maps&.[](url.to_s) || @runtime.call('sourceMapOf', url.to_s)
      rescue StandardError
        nil
      end

      def log_network(method, url, status, **extra) = @trace&.log_network(method, url, status, **extra)

      # `tag#id.class` short description of the handle, for trace
      # `description` fields. One V8 round-trip; only paid when a step
      # is actively being recorded (`record_action` lazy-evaluates the
      # description Proc).
      def describe_node_handle(handle)
        return "handle=#{handle}" if handle.nil? || handle.zero?
        info = dom_call('describeNode', handle)
        return "handle=#{handle}" unless info.is_a?(Hash)
        s = info['tag'].to_s
        s += "##{info['id']}"  unless info['id'].to_s.empty?
        s += ".#{info['cls']}" unless info['cls'].to_s.empty?
        s
      end
      # Capybara's three ways to run a script, each what WebDriver's gives (bridge.entry.js `scriptAnswer`): a promise the
      # script comes to is waited for, as the value the callback of an asynchronous one is, a rejection raised as a throw is.
      def evaluate_script(code, args = [])       = run_script('evalScript', code, args, SCRIPT_TIMEOUT)
      def evaluate_async_script(code, args = []) = run_script('evalAsyncScript', code, args, Capybara.default_max_wait_time)
      # (…its value never returned to Ruby. Lets execute_script handle scripts whose return is a complex JS object (jQuery
      # chainable, DOM tree, …) that the marshaller would recurse into)
      def execute_script(code, args = [])
        run_script('execScript', code, args, SCRIPT_TIMEOUT)
        # (…what it set off given the lead an action's is: `keep_to_real_time`)
        level_clocks
        nil
      end

      # What a WebDriver session gives a script by default (WebDriver "script timeout": "Unless stated otherwise it is
      # 30,000"), which Capybara's Selenium driver changes for an asynchronous one alone.
      SCRIPT_TIMEOUT = 30

      private def run_script(step, code, args, timeout)
        # Drain timers first so ready handlers (jQuery `$(handler)`,
        # framework `DOMContentLoaded` listeners) run before the
        # user's script. Without this, `execute_script` can fire
        # *before* the page's own setup code that the test expects
        # to be active.
        tick_real_time
        invalidate_find_cache
        begin
          # Routes to the active frame realm inside `within_frame` (Selenium
          # parity: `evaluate_script` runs in the current browsing context).
          answer = dom_call(step, code.to_s, marshal_args(args || []))
          settle_idle_style
          pending = pending_script(answer)
          pending ? await_script(pending, timeout) : answer
        ensure
          # (…and what the script left to do, once its result is read: a navigation would take the result with the page)
          drain_task_intents
        end
      end
      private def pending_script(answer) = answer.is_a?(Hash) ? answer['__pendingScript'] : nil

      # The answer of a script still pending, the page stepped until it has one: Capybara's polling can't help here — we're
      # inside one session call, not a retry loop.
      private def await_script(id, timeout)
        deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + timeout.to_f
        loop do
          tick_real_time
          answer = dom_call('pollScript', id)
          return answer unless pending_script(answer)

          # (…a navigation an idle page planned among what goes on meanwhile: the document gone, so is the script)
          drain_task_intents
          break if Process.clock_gettime(Process::CLOCK_MONOTONIC) >= deadline

          # (…at the real clock's pace where what it waits on is real)
          keep_to_real_time
          # (…awake the moment a worker posts, what the script may be waiting on, where one runs; none of it waited for a job's
          # or a lifecycle step's task queued here, this tick's to run)
          unless sw_task_queued?
            if @workers.empty? then Simulated.pause 0.01
            else @worker_host.outbox_wait(0.01)
            end
          end
        end
        dom_call('dropScript', id)
        raise ScriptTimeoutError, "the script did not finish within #{timeout} seconds"
      end

      # A task this driver ran has ended: under the style engine, the style it changed is applied on an idle page, as a
      # browser's rendering update would apply it — which starts any transition or animation it declares, and those keep
      # the page stepping (timers.js `settleIdleStyle`).
      def settle_idle_style
        @runtime.call('settleIdleStyle')
      end

      # The session's emulated position (WebDriver BiDi "set emulated position data", Geolocation §12) — the engine's,
      # by the session's partition (geolocation.rs), every window and worker of it reading it — a denial the
      # geolocation permission's state. A significant change of position: each window and worker told
      # (geolocation.js `geolocationChanged`), its watches called back again and each PermissionStatus whose
      # state moved told — the windows' notices taken at once (a worker takes its own as its loop steps).
      #
      #   set_geolocation(latitude: 35.6, longitude: 139.7)
      #   set_geolocation(latitude: 1, longitude: 2, accuracy: 5, altitude: 10)
      #   set_geolocation(denied: true)  # report PERMISSION_DENIED
      #   set_geolocation                # clear -> report POSITION_UNAVAILABLE
      # The permissions a session's driver may say of a page, and what it says them with: `clipboard-read` and
      # `clipboard-write` (the session's, system_clipboard.rs); `geolocation` is `set_geolocation`'s, with a position.
      PERMISSIONS = %w[clipboard-read clipboard-write].freeze

      def set_permission(name, state)
        raise ArgumentError, "no permission #{name.inspect} to set here (#{PERMISSIONS.join(', ')}; geolocation: set_geolocation)" unless PERMISSIONS.include?(name)

        @runtime.call('setClipboardPermission', name, state)
        nil
      end

      def clear_permissions
        PERMISSIONS.each {|name| @runtime.call('setClipboardPermission', name, 'prompt') }
        nil
      end

      # Playwright's `context.add_cookies` / `cookies`: each cookie set as a response would set it, an HttpOnly one too —
      # from its `url`, Playwright's way, host-only, its path the URL's up to its last `/` and Secure over https; or from its
      # `domain` (no public suffix: what a response's `Set-Cookie` cannot set either) and `path` (`/`) — `expires` (Unix
      # seconds, -1 none) and `sameSite` as given. One with neither `url` nor `domain`, a public suffix's or a `sameSite:
      # 'None'` one without `secure`, an ArgumentError, as Playwright refuses them.
      def add_cookies(cookies)
        cookies.each do |c|
          c = c.transform_keys(&:to_s)
          name = c['name']
          raise ArgumentError, "Cookie should have a url or a domain/path pair: #{name}" unless c['url'] || c['domain']

          if c['url']
            parts = parse_url(c['url'].to_s) or raise ArgumentError, "Invalid cookie url: #{c['url']}"
            url = c['url'].to_s
            path = c['path'] || parts[:pathname][0..parts[:pathname].rindex('/')]
            secure = c.key?('secure') ? c['secure'] : parts[:protocol] == 'https:'
          else
            domain = c['domain'].to_s
            raise ArgumentError, "Cookie domain is a public suffix: #{domain}" if Native.cookie_public_suffix(domain)

            path = c['path'] || '/'
            secure = c['secure']
            url = "#{secure ? 'https:' : parse_url(page_url.to_s)&.fetch(:protocol) || 'http:'}//#{domain.delete_prefix('.')}#{path}"
          end
          raise ArgumentError, "Cookie with sameSite None should be secure: #{name}" if c['sameSite'].to_s.casecmp?('none') && !secure

          line = +"#{name}=#{c['value']}; Path=#{path}"
          line << "; Domain=#{domain}" if domain
          line << "; Expires=#{Time.at(c['expires'].to_f).httpdate}" if c['expires'] && c['expires'].to_f >= 0
          line << "; SameSite=#{c['sameSite']}" if c['sameSite']
          line << '; Secure' if secure
          line << '; HttpOnly' if c['httpOnly']
          # (…as an HTTP response sets it, which may set HttpOnly — a secure one over a secure channel)
          Native.cookie_jar_set(@cookie_jar, url, line, 1 | (secure || url.start_with?('https:') ? 2 : 0), cookie_now)
        end
        nil
      end

      # Every cookie of the session — HttpOnly ones and every path's — in Playwright's shape; those a request to one of `urls`
      # is sent where given.
      def cookies(urls = nil)
        keys = %w[name value domain path expires httpOnly secure sameSite]
        found = (urls ? Array(urls) : ['']).flat_map {|u| Native.cookie_jar_list(@cookie_jar, u.to_s, cookie_now) }
        found.uniq {|c| c.values_at(0, 2, 3) }.map {|c| keys.zip(c).to_h }
      end

      def set_geolocation(latitude: nil, longitude: nil, accuracy: 10, denied: false, **rest)
        source =
          if denied
            {'denied' => true}
          elsif latitude && longitude
            {'coords' => {'latitude' => latitude, 'longitude' => longitude, 'accuracy' => accuracy}.merge(rest.transform_keys(&:to_s))}
          end
        invalidate_find_cache
        @runtime.call('geolocationChanged', JSON.generate(source))
        deliver_agent_notices
        nil
      end

      # Capybara passes Node instances directly as script args
      # (`session.evaluate_script('arguments[0].click()', some_node)`).
      # the marshaller can't pass a Ruby Node, so wrap as a sentinel
      # the JS side recognises and rehydrates via the handle registry.
      # (…none nested past what the marshaller hands over whole, or that holds itself: it would cut the rest off untold)
      def marshal_args(args) = args.map {|a| marshal_arg(a, 0) }

      DEEPEST_ARGUMENT = 250
      private_constant :DEEPEST_ARGUMENT

      private def marshal_arg(value, depth)
        case value
        when Capybara::Simulated::Node then {'__elementHandle' => value.handle_id}
        when Array, Hash
          raise ArgumentError, "a script's argument is nested more than #{DEEPEST_ARGUMENT} levels deep" if depth == DEEPEST_ARGUMENT

          value.is_a?(Array) ? value.map {|v| marshal_arg(v, depth + 1) } : value.transform_values {|v| marshal_arg(v, depth + 1) }
        else value
        end
      end

      def current_path
        tick_real_time
        parse_url(page_url || ABOUT_BLANK_URL)&.fetch(:pathname) || ''
      end

      # Capybara polls find / has_? via `synchronize` while
      # `Driver#wait?` is true. We stay true while there's any scheduled
      # timer (`@timers_active` is flipped by the engine's `setTimersActive`
      # call, timers.rs `EventLoop::active`), plus a sticky grace window after
      # the last timer fires so a `setTimeout` firing mid-loop doesn't
      # drop us off polling before Capybara's own retry deadline.
      #
      # Settle-gen idle gate: a recurring `setInterval` from a framework
      # runloop (Ember / Glimmer) keeps `@timers_active` true forever
      # even when nothing observable is changing. Without a second
      # signal, Capybara waits the full `default_max_wait_time` on every
      # `has_css?` / `has_no_css?` that's destined to fail — which
      # Discourse's `CapybaraTimeoutExtension` reports as a "slow
      # spec" failure. Track `@runtime.settle_gen` across polls: when
      # it hasn't bumped for `IDLE_SETTLE_POLLS` calls, drop polling
      # even though timers are scheduled. `settle_gen` already bumps
      # on every DOM mutation / URL change (`V8Runtime#settle_gen`),
      # so this only short-circuits genuinely idle loops.
      #
      # (`grace` false: the page's work under way alone — what a modal waits on, which only a script raises: `modal_wait?`)
      def polling?(grace: true)
        # Background-thread work (workers, EventSource, MessageBus long-poll) keeps the settle loop alive even when settle_gen
        # is otherwise idle — and an image's fetch in flight, but one of a page left, whose `load` or `error` may be what
        # brings what a wait is for, and which a document's load may wait on.
        # (…a worker's work under way, not a message posted to one that may never answer: a worker that only listens kept every
        # failing matcher waiting out its wait)
        # (…a service worker's another window hosts among it, whose answer this window's page may wait on)
        return true if worker_drive_pending? || sw_host_work_pending? || event_source_pending? || hijack_fetch_answered? || keepalive_pending? || window_message_pending? ||
                       window_tasks_takeable? || websocket_pending? || image_fetches_awaited?
        # …and a connection something outside the page may send through at any moment, silent as it is: what comes is the
        # server's to say, or the test's, and no state of the page tells whether it will — so the wait is as long as it was
        # given, as it is in a browser.
        return true if outside_open? || background_windows.any?(&:outside_open?)
        # …and a worker whose own timers are still to fire counts as the page's own do: it runs on its own thread and
        # clock, and what it posts when they fire is what a wait is for — `setTimeout(() => postMessage('w2'), 300)`
        # arrived after the wait had given up, because nothing on THIS page was pending. Under the same idle gate, so a
        # worker's forever `setInterval` (a heartbeat) cannot make every negative matcher wait out its whole timeout.
        if @timers_active || worker_timers_pending? || background_steps_pending?
          # (…the document's of the window it addresses: the page's, or a window's `in_window` — a matcher in one waits on
          # none of the other's redraws)
          gen  = @runtime.settle_gen(@top_realm_id)
          last = @last_polled_gens[@top_realm_id]
          # (…the grace a CHANGE of it earns: the first sample is none — a background window's worker still booting as
          # the wait began made every failing matcher of the active window wait out its whole wait — and a sample is of
          # its realm's document: the first after a switch to another window's is no change of the one before)
          if last.nil?
            @last_polled_gens[@top_realm_id] = gen
            @idle_settle_polls = 0
            return true
          end
          if gen != last
            @last_polled_gens[@top_realm_id] = gen
            @idle_settle_polls = 0
            @polling_grace = POLLING_GRACE_POLLS
            return true
          end
          # (…nor is a page idle that asks its server something as its timers fire: one polling for a job to be done
          # changes nothing until it is, which takes the job's time, not the page's)
          if @asks != @asks_polled
            @asks_polled       = @asks
            @idle_settle_polls = 0
          end
          @idle_settle_polls += 1
          return true if @idle_settle_polls < IDLE_SETTLE_POLLS
          # Treat as idle for this poll; if a fresh timer fires later
          # the next poll's settle_gen check will resume polling.
          false
        elsif grace && @polling_grace && @polling_grace > 0
          @polling_grace -= 1
          true
        else
          false
        end
      end

      # A submission the last action asked for held back by a control that does not validate, in the document of realm `realm` —
      # with the window it acted in (`in_window`) and whatever error is being rescued, `$!`, one of before it.
      def submission_held_back(realm)
        @held_back = [realm, @top_realm_id, $!]
      end
      # …and the line that tells a test whose wait fails as `error` of it, nil for none: the test did nothing since on the page
      # (`mark_action_baseline`: it waits for the answer, else it went on with the page), whose window and document are the
      # same, the form and the control in it still, invalid still, and not submitted by a script meanwhile (dom-nodes.js
      # `heldBackSubmission`).
      def held_back_submission(error)
        return unless @held_back

        realm, window, earlier = @held_back
        return if window != @top_realm_id || error.equal?(earlier) || !(realm.zero? || @runtime.frame_realm_alive?(realm))

        # (…on one line, whatever the page's own message is)
        @runtime.realm_call(realm, 'heldBackSubmission')&.split&.join(' ')
      end

      # Capybara's question as a matcher's try fails (`Driver#wait?`): whether to try again (`polling?`) — and, where it
      # will, what the sleep before the next try owes the page, which a browser's lives through. A try that moved no time
      # since the matcher looked (its find) or last slept left the page where it was, so the next would read it
      # unchanged: a match found but filtered out (Redmine's `#context-menu`, hidden until the task its right-click
      # queued, due at once, runs) or one present that should be gone. The sleep pays it the step its find did not take
      # (`retry_slept`): a step, where its find took a round trip's few ms alone (`query_round_trip`).
      #
      # Owed, not taken here: Capybara asks this before its first find too (an XPath `text:` query, building its
      # expression), and once more as the wait runs out (`wait: 0`, the last try), and neither sleeps — a step then would
      # move the page under a matcher that only looks at it. Anything else the page is asked first — a find, a command,
      # a step — takes the debt back, so only the retry interval's sleep pays it.
      def retry_wait?(grace: true)
        return false unless polling?(grace: grace)

        @retry_sleep   = @runtime.clock == @clock_at_look ? :owed : :free
        @clock_at_look = @runtime.clock
        true
      end

      # …and a modal's (`Driver#run_modal`), which only a script raises. The grace a matcher's re-read is given once the
      # page changed or an action ended (`polling?`) runs none, so a modal's wait spends it only while something the
      # page's work under way does not show may still run one: a channel the server pushes through (an event stream, a
      # WebSocket), an image fetch in flight (its `load` / `error`, whatever load it holds), a worker alive (a shared one's
      # reply over a port, a service worker's to its clients). A click whose Turbo visit rendered a page that raises
      # nothing left Avo's `accept_alert { click_on 'Go back' }` sitting out its whole wait on that grace.
      def modal_wait? = retry_wait?(grace: script_may_arrive?)

      # (…the channels and workers among the threads that revive an idle page from outside its event loop: `cross_thread_actors?`)
      private def script_may_arrive? = cross_thread_actors? || image_fetches_pending? || sw_registered?

      # A sleep on the driver's thread over (`SleepHook`), `matcher` one of a retry interval's length: whether it was a
      # matcher's between two tries, the one `retry_wait?` said was to come — and the step that owes the page, if any,
      # taken: never from inside a call of the host's into the window or a step under way, which a step must not nest
      # in. Any other sleep is the test's own, and no later one that matcher's.
      def retry_slept(matcher)
        asked, @retry_sleep = @retry_sleep, nil
        return false unless asked && matcher
        return true if @ticking || @event_loop_running || !@runtime.at_top_level?

        keep_to_real_time
        return true if asked == :free

        tick_real_time
        @clock_at_look = @runtime.clock
        true
      end

      # Whether a connection of this window's is open, or being made, that its server may send something through at any moment: a
      # WebSocket's, an event stream's — a worker's too — or a long poll's, held until there is something to say.
      def outside_open? = websocket_reader_active? || event_source_reader_active? || hijack_fetch_held?

      # Whether a wait may be for something that takes real time, which no step of the page's clock brings nearer: what an
      # open connection's server says, a worker's script at work, the answer to a request the page makes again and again.
      private def outside_awaited? = outside_open? || worker_drive_under_way? || @runtime.clock < @polls_until || background_windows.any?(&:outside_open?)

      # …one of the page's scripts' requests made (a fetch()'s, an XMLHttpRequest's, an event stream's), told from the ones
      # before by what it asks: the same asked a third time, a poll or more after the last, is a page waiting for another
      # answer — until it has let a few turns go by.
      private def note_asked(request, body = nil)
        @asks += 1
        asked     = [request['method'], request['url'], body].hash
        now       = @runtime.clock
        last, gap = @asked[asked]
        since     = last ? now - last : 0
        return if last && since < POLL_TICK_STEP_MS

        @polls_until  = [@polls_until, now + since * POLLING_TURNS].max if gap
        @asked[asked] = [now, last && since]
      end
      POLLING_TURNS = 3

      # The page's clock and the real one level from here: what a wait runs the page ahead by is counted from now.
      private def level_clocks
        @level_clock = @runtime.clock
        @level_real  = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      end
      # …as something comes from outside, a page behind the real clock not to make up for it: one that ran the time it lagged
      # by in a moment would hear its server say nothing for as long. One ahead stays so, however often it is spoken to.
      private def catch_up_clocks
        level_clocks if page_lead.negative?
      end
      private def page_lead = @runtime.clock - @level_clock - (Process.clock_gettime(Process::CLOCK_MONOTONIC) - @level_real) * 1000
      # …as an action, or a page's beginning, has them, with nothing asked again since.
      private def waited_on_afresh
        level_clocks
        @asked.clear
        @polls_until = 0.0
      end

      # A pause on the driver's thread — between two tries of a matcher, or two looks at a script's answer, or a test's own
      # sleep — made as long as it takes the real clock to catch up with the page's, less OUTSIDE_LEAD_MS, where something real
      # is awaited. A poll steps the page 100 ms in the 10 it takes, which is what makes a wait on timers short; one on a
      # server's word is as long as the server takes, and a page whose clock runs ten times as fast meanwhile gives its server
      # up for dead (Action Cable reconnects, what was broadcast meanwhile lost), or the job it polls for. A step's length at
      # most, less where something comes; what is left past that is let go of. The page's clock itself is moved by none of it:
      # only how long its steps take depends on the real one.
      private def keep_to_real_time
        ahead = page_lead - OUTSIDE_LEAD_MS
        return unless ahead.positive? && outside_awaited?

        longest = POLL_TICK_STEP_MS * 2
        @level_clock += ahead - longest if ahead > longest
        left = [ahead, longest].min
        # (…cut short by what comes no more than a step at a time: a server that speaks all the while would have it so each time)
        while left.positive? && !(ahead <= POLL_TICK_STEP_MS && outside_heard?)
          Simulated.pause OUTSIDE_LISTEN_MS / 1000.0
          left -= OUTSIDE_LISTEN_MS
        end
      end
      OUTSIDE_LISTEN_MS = 5
      # …whether something came that the next step delivers.
      private def outside_heard? = websocket_pending? || event_source_pending? || hijack_fetch_answered? || worker_outbox_pending?

      # Advance the virtual JS clock and fire timers that came due.
      # When `step_ms` is omitted, advance by `horizon_fast_forward_step` — a
      # DETERMINISTIC step (never wall-derived, so per-poll JS/Ruby/GC cost can't
      # shift when a timer fires): a fixed `POLL_TICK_STEP_MS` per poll, fast-
      # forwarding straight to a near-future timer when the page is otherwise idle.
      # Explicit `step_ms` is used by `SleepHook` (`slept_ms`, from
      # `Kernel#sleep`), by a command's round trip (`query_round_trip`, `read_round_trip`)
      # and by `Playwright::Page#wait_for_timeout` to step a
      # precise virtual duration — on an idle page too: the time a test sleeps passes for its `Date` (agent_clock.rs), which
      # reads no wall clock beside the virtual one (a `click(delay: 2)`'s mouseup two seconds after its mousedown).
      # (…`drain` false for a tick inside a fetch under way, or a navigation being taken, whose caller takes what its tasks
      # planned as it comes to it)
      def tick_real_time(step_ms: nil, drain: true)
        # (…a command's, whatever it goes on to do: what a matcher's sleep owed is the matcher's alone — `retry_wait?`)
        @retry_sleep = nil
        # (…and what the reads since the last query took, which passes with a step of known length — a query's, a
        # sleep's, a server's — and no other: a poll's step covers it, and an idle page's reads are no time of a timer
        # set after them)
        owed_ms, @round_trips_owed_ms = @round_trips_owed_ms, 0
        # (…a worker's timer too: its clock is the window's, which moves only as this advances it — `worker_due_within`)
        unless step_ms || timers_pending? || async_io_pending? || background_steps_pending?
          # (…but what the last pass of the plan queue left taken now: a matcher's wait polls a page that has no timer)
          take_plans_left if drain
          return
        end
        # Re-entrancy guard. Capybara's `Result#each` triggers nested
        # finds (visible? per element); the outermost tick has already
        # advanced the clock, the inner calls would only re-drain
        # already-fired timers.
        return if @ticking
        # Any advance discharges what a read owed (`tick_for_read`) — including one an
        # action or a find made for its own reasons.
        @read_owes_tick = false
        step_ms += owed_ms if step_ms
        timed    = !step_ms.nil?
        return step_windows(step_ms, timed:, ends: false) unless drain

        step_in_passes(step_ms, whole: timed) {|left, ends| step_windows(left, timed:, ends:) }
      end

      # A step of `ms` of this window's — none given a poll's — taken a pass at a time by the block, given what is left of it and
      # whether the pass is to end where the page goes on to another document (`ending_at_page_plan`): how long it ran, and how
      # long it was to — none of a window that is to be discarded, which is done with it. What the handlers that fired in it left
      # to do (e.g. `setTimeout(() => location.pathname = X)`) is done after each, outside the @ticking guard, so the navigate's
      # rebuild_ctx is well-clear of the V8 call just made.
      private def step_in_passes(ms, whole:)
        document = @documents_made
        left     = ms
        briefly  = 0
        loop do
          # (…ending where the page goes on no more once that came soon again and again — a page that reloads itself at once,
          # which leaves a plan each time; one whose `setInterval(…, 4)` follows a `mailto:` link: the rest is one step)
          passed, polled = yield(left, briefly < PLAN_PASSES_PER_POLL)
          break unless passed

          cut, slept = step_cut?, server_slept
          drain_task_intents
          take_plans_left
          # (…and what is left of a step that ended as the page went on, once the server took its part of it: a poll's where
          # the page stayed — a `mailto:` URL, a 204 — a time the test itself let pass, a `sleep`'s, or one another window's
          # step took, the next page's too: a `whole` one)
          left     = polled - passed - (server_slept - slept)
          briefly += @plans_left ? PLAN_PASSES_PER_POLL : 1 if passed < FRAME_STEP_MS
          break unless cut && left.positive? && (whole || document == @documents_made)
        end
      end

      # The session's windows stepped `ms` on, this one's page first — none given a poll's step, `horizon_fast_forward_step`:
      # how long the page ran, less where its going on to another document ended the step, if that `ends` it
      # (`ending_at_page_plan`), and how long it was to. (…`timed` time the test let pass, or a server took)
      private def step_windows(ms, timed:, ends:)
        @ticking = true
        note_url_changes
        begin
          # (…what a service worker changed of its clients' control held for the window's step, which this advance is —
          # one of no step at all, the page with no timer, too: `apply_controller_changes`)
          apply_controller_changes
          polled = ms || horizon_fast_forward_step
          passed = polled
          if (timed || timers_pending?) && polled > 0
            # (…an explicit step — a `sleep`'s, a server's — is real time spent already, and what is left of a poll's paced
            # with the whole of it: none of either paced again)
            pace_image_fetches(ms ? 0 : polled)
            passed = ending_at_page_plan(ends) { run_for(polled, framed: !timed && @page_runnable_now) }
          end
          # …and the session's other windows the same advance, whose event loops run with this one's (an OAuth or payment
          # pop-up whose timer reports back to its opener as a wait polls the opener)
          step_background_windows(polled.positive? ? passed : POLL_TICK_STEP_MS)
          # Pull any pending Worker / EventSource messages into JS
          # state. Without this, `evaluate_script` after kicking off
          # a worker round-trip would see stale state — the inbox
          # outbox only drains during `settle`, which doesn't run
          # for direct `execute_script` / `evaluate_script` calls.
          drain_async_channels
          [passed, polled]
        ensure
          @ticking = false
          note_url_changes
        end
      end

      # The event loop run for `ms` of a poll's, `framed` where it renders as it goes: how long it ran, less where the page's
      # going on to another document ended it (`ending_at_page_plan`).
      private def run_for(ms, framed:)
        began = @runtime.clock
        # When the page has work runnable NOW (a rAF chain / timer burst — set
        # by `horizon_fast_forward_step`), run the poll's worth of virtual time
        # in frame-sized chunks so the page renders at real-browser cadence
        # rather than one `POLL_TICK_STEP_MS` super-frame. The `step_ms` path
        # (explicit `sleep` / `wait_for_timeout`) and idle/parked/fast-forward
        # polls keep the single step — nothing is rendering frame-by-frame, so
        # sub-stepping would only spin empty render phases. The tail-jump bails
        # the moment a frame goes quiet, so a chain that settles early (or the
        # rare quiet sub-step) doesn't pay for the unused remainder.
        if framed && ms > FRAME_STEP_MS
          remaining = ms
          # Share ONE task-iteration budget across the chunks so the per-poll
          # cap matches the single-step path (each `run_loop_step` otherwise
          # gets a fresh `RUN_LOOP_MAX_ITER`, so an always-due `setInterval(0)`
          # busy loop could run N× the work). Exhausting it ends the poll —
          # the clock is stuck on that loop either way.
          iter_budget = RUN_LOOP_MAX_ITER
          while remaining > 0 && iter_budget > 0
            chunk = remaining < FRAME_STEP_MS ? remaining : FRAME_STEP_MS
            r = @runtime.run_loop_step(chunk, iter_budget)
            @find_cache_dirty = true if r['dirtied'] || r['fired'].to_i > 0
            remaining    -= chunk
            iter_budget  -= r['fired'].to_i
            break if step_cut?
            # Idle frame → nothing left to render frame-by-frame this poll: jump
            # the remaining advance in one step (fires any timer parked within
            # it). A still-queued rAF (`r['raf']`) is NOT idle — a non-mutating
            # animation chain fires no timer and dirties nothing yet keeps
            # rendering, so keep sub-stepping it at frame cadence.
            if remaining > 0 && r['fired'].to_i.zero? && !r['dirtied'] && !r['raf']
              r = @runtime.run_loop_step(remaining, iter_budget)
              @find_cache_dirty = true if r['dirtied'] || r['fired'].to_i > 0
              break
            end
          end
        else
          r = @runtime.run_loop_step(ms)
          # `dirtied` (settleGen changed) catches a render-phase rAF / microtask-
          # delivered MutationObserver that mutated the DOM without firing a timer
          # (fired == 0) — a fired-count-only test would leave a stale find cache.
          @find_cache_dirty = true if r['dirtied'] || r['fired'].to_i > 0
        end
        step_cut? || navigation_overtaken? ? @runtime.clock - began : ms
      end

      # What the last pass of the plan queue left (`take_planned`) — a page's inline script redirecting the document a
      # navigation just made, a pop-up redirecting itself again — taken as the driver polls: a pass at a time while one
      # leaves something, as a browser follows a chain of redirecting documents at once, up to PLAN_PASSES_PER_POLL — a
      # `<meta>` refresh of 0, again and again, goes on at the next poll rather than without end. Every read a Capybara
      # wait re-calls comes here, by `tick_real_time` or directly: none sees a navigation stand still that a browser makes.
      def take_plans_left
        return unless @plans_left

        PLAN_PASSES_PER_POLL.times do
          break unless @plans_left && !@ticking

          drain_task_intents
        end
      end
      PLAN_PASSES_PER_POLL = 8

      # What a task the page ran left the browser to do, done: a navigation it planned (`drain_pending_navigation`), a
      # hyperlink it followed, a form it submitted, a download it started — of the first three the one planned last,
      # each superseding the others as it is planned (navigation_plan.rs `supersedePlanned`). Whichever task — a timer's (Forem's comment-edit form `preventDefault`s
      # its submit, polls for the CSRF meta tag inside `setInterval(…, 1)` and calls `form.submit()` once it is there,
      # long after the click returned), a script the driver ran (`execute_script('form.submit()')` on an idle page, where
      # no step follows to take it), or a synthetic click on an `<a download>` (Avo's action download: file-saver's
      # `saveAs` dispatches one on a fresh anchor with a blob URL). Otherwise what it planned is never taken.
      # …and what it asked of the session's other windows, which their own tasks take (`deliver_asked_tasks`): a message
      # it posted, a navigation or a close of one it asked for.
      def drain_task_intents
        drain_pending_navigation
        deliver_asked_tasks
      end

      # Backstop on the per-frame quiescence loop — caps the event-loop turns
      # processed at a single instant so a `setInterval(0)` (always-due) busy loop
      # advances a frame and continues, rather than spinning forever. Generous:
      # real frames here run hundreds of microtask/rAF turns (e.g. ~80 sequential
      # rAF promise_tests, each ~2 render turns).
      EVENT_LOOP_QUIESCENCE_CAP = 512

      # Run ONE real-cadence event-loop frame and report the loop's observable
      # state. A general primitive — it models a browser animation frame and knows
      # nothing about any particular test harness; the WPT runner is its first
      # caller (driving a page to completion one frame at a time). It advances the
      # same virtual clock as the Capybara poll path: `tick_real_time` keeps its own
      # per-poll BUDGET (a ~100 ms `horizon_fast_forward_step`, tuned for app
      # debounce observation) but, when the page has work runnable now, spends that
      # budget in `FRAME_STEP_MS` chunks — the same frame cadence this primitive
      # uses — so a page renders frame-by-frame regardless of which path drives it.
      #
      # A real browser processes EVERYTHING ready at the current instant within a
      # single animation frame — microtasks, timers due now (incl. newly scheduled
      # `setTimeout(0)`), the render-phase rAF callbacks, and the navigation /
      # form-submit / worker chains they trigger — and only THEN advances ~16.67 ms
      # to the next frame. Modelling that is essential: a multi-hop chain (a form →
      # iframe-rebuild → onload → next-submit sequence, or N sequential rAF
      # `promise_test`s) must complete inside a frame. Advancing the clock per host
      # round-trip instead (the old WPT runner did ~3 `evaluate_script`s/frame, each
      # a full ~100 ms `tick_real_time` poll tick) runs it ~20× real cadence, so a
      # page that needs many frames trips a wall-clock-budget harness timeout long
      # before its queue drains. Driving the loop here keeps real cadence (one frame
      # interval per frame) while still completing the chains.
      #
      # Phase 1 — quiescence at the CURRENT virtual time: repeatedly run the loop
      # with a ZERO advance (`run_loop_step(0)` fires only timers due now + the
      # microtask checkpoints + the render phase) and drain the Ruby-side async /
      # nav / form-submit / download chains they queue, until a turn makes no
      # observable progress (or the backstop caps a busy loop). Phase 2 — advance
      # exactly one frame so the next batch of timers comes due.
      #
      # Returns the loop state: `progressed` (this frame did real work — drives a
      # caller's idle detection), `raf` (an animation frame is queued), `async` (a
      # non-timer background channel — worker / SSE / hijacked fetch — is in
      # flight), and `next_timer` (ms to the nearest scheduled timer, -1 = none, so
      # a caller can tell a page PARKED on a near-future `setTimeout` from an idle
      # one). Whether the page reached some application-level "done" state is the
      # caller's concern — read it separately with `peek_script` (clock-free).
      def run_event_loop_frame(frame_ms)
        turns = 0
        # Give any live worker/SW thread a clean GVL slice before the phase-1 quiescence loop
        # monopolises it. That loop's Ruby between `run_loop_step(0)` calls holds the GVL, which
        # STARVES a worker mid-flight — its reply to the page, which it must post on its own thread:
        # no reply is posted → the client's `onmessage` never fires and the drain force-timeouts it
        # (the SW→client message reply cluster). A brief `sleep` releases the GVL so the worker runs
        # (Thread.pass does NOT hand it over); gated on a live worker so worker-free files pay nothing.
        # (…kept when the zero-copy `transferIn` it was first measured for went (clone.rs carries a
        # message now): without it, 2026-11-27 under load 31, the worker specs and WPT subsets stayed
        # green and instructions:u even, but no worker bench was faster and their wall-time tails grew.)
        Simulated.pause WORKER_GVL_YIELD if @workers.any? {|_, w| w[:thread]&.alive? }
        # (…and at most a step's worth of tasks at that instant, however many turns they take: a chain of tasks each due
        # at once — an IndexedDB request whose `success` makes the next — is a turn's whole budget every turn)
        tasks = RUN_LOOP_MAX_ITER
        loop do
          r = @runtime.run_loop_step(0, tasks)   # run only what's due NOW + microtasks + render; no clock advance
          progressed = step_and_drain_progressed(r)
          turns += 1
          tasks -= r['fired'].to_i
          break unless progressed
          break if turns >= EVENT_LOOP_QUIESCENCE_CAP || tasks <= 0
        end

        # Interlude — hold the virtual clock while a controlled-client fetch is awaiting the
        # service worker's `respondWith`. The SW does the real request off-thread (a live network
        # hop, an in-VM handler) and its reply is delivered Ruby-side, invisible to the JS event-loop
        # probe. Advancing the clock now (phase 2) would let a caller's virtual-timeout outrun that
        # off-thread work and mark the still-pending fetch as timed-out before the reply lands. So
        # block briefly on the worker outbox — releasing the GVL so the worker runs, exactly like
        # `settle` — and deliver the reply at the current instant, WITHOUT advancing the clock, then
        # keep pumping. A fetch that never replies is bounded by its hold's budget (`ClockHolds::FETCH`; and, past
        # that, the caller's own max-steps backstop), so it can't wedge the drain.
        # (…none while a worker waits in place on another's answer, which the window's time moving brings: `worker_awaits_worker?`)
        if @worker_host.owed?(OWED_FETCH) && !worker_awaits_worker? && (held = hold_for_sw_fetch(turns))
          return held
        end

        # Same interlude for an in-flight `ws.close()` handshake: the reader thread surfaces the
        # server's echoed close frame as `__close` — real off-thread work the JS event-loop probe
        # can't see. Advancing the clock now would let a test's virtual-timeout ("onclose should
        # fire") outrun it. Block briefly on the WS queue (GVL released, like settle) so the reader
        # runs, deliver at the current instant WITHOUT advancing time, then keep pumping. Bounded by
        # a deadline so a peer that never replies (→ EOF 1006) can't wedge the drain.
        if !@ws_closing.empty? && (held = hold_for_ws_close(turns))
          return held
        end

        # Same interlude for a pending SW message swack / broadcast ack — but WITHOUT holding
        # the clock. Its reply is the same kind of cross-isolate transfer completed on the worker
        # thread (a `worker.postMessage(view, [view.buffer])` reply),
        # so we block briefly on the outbox to give a loaded runner's worker real GVL time to post
        # it, then fall through to phase 2 — a message reply is delivered at the current instant by
        # the drain below and the lifecycle-step / nav tasks its test then waits on advance
        # via the clock, so (unlike a fetch) we must NOT hold: holding regressed about-blank-
        # replacement. See drain_pending_message_reply.
        drain_pending_message_reply if worker_message_reply_pending?
        # (…and each hold whose reply is owed no more let go of, its next one waiting afresh: one call for the three)
        @clock_holds.settle(!@worker_host.owed?(OWED_FETCH), !worker_message_reply_pending?, @ws_closing.empty?)

        # Phase 2 — advance one real frame so the next batch of timers becomes due.
        # Its work counts toward `progressed` too: a timer that first comes due in
        # this advance (e.g. a `setTimeout(…, 8)` firing mid-frame) and the nav hop
        # it queues are real progress, so a caller mustn't read the frame as idle.
        frame_progressed = step_and_drain_progressed(@runtime.run_loop_step(frame_ms))
        probe = dom_call('eventLoopProbe')
        {
          'raf'        => !!probe['raf'],
          # A live WS or event stream reader counts as async so the drain loop yields the GVL to it each frame — see
          # websocket_reader_active?. Without it a binary echo can be starved past the idle-bail.
          # Ruby-side worker work counts too (worker_drive_pending?) — the JS probe can't see it.
          'async'      => !!probe['async'] || websocket_reader_active? || event_source_reader_active? || worker_drive_pending?,
          # ms until the nearest scheduled timer (-1 = none). Lets a caller keep
          # advancing while a near-future `setTimeout` is parked (a `step_timeout`-
          # style wait) instead of declaring the page idle — see `eventLoopProbe`.
          'next_timer' => [probe['nextTimer'].to_f, worker_next_timer].select {|t| t >= 0 }.min || -1.0,
          # `turns > 1` ⇒ phase 1's quiescence did work (the trailing no-progress
          # turn that ends the loop is the +1); OR phase 2's advance did.
          'progressed' => turns > 1 || frame_progressed
        }
      end

      # Hold the virtual clock for one frame while a controlled-client fetch awaits the SW's
      # respondWith. Blocks briefly on the worker outbox (GVL released) up to a budget shared across
      # frames; on a reply, delivers it at the current instant (a zero-advance `run_loop_step`) and
      # returns the frame's loop-state so the caller keeps pumping without advancing time. Returns
      # nil once the budget is spent, so the caller falls through to a normal frame (advancing the
      # clock) and a genuinely stuck fetch can't wedge the drain. Reports the REAL nearest timer —
      # holding the clock doesn't hide a parked timer, we simply haven't advanced to it yet.
      # (…and holds nothing while every worker is parked on its empty inbox: the answer then comes only as the window's time
      # moves — a `respondWith` waiting on a timer of the worker's own, which a held clock never brings due, the whole
      # budget waited out for it, and none of it begun — asked again after the wait, as a worker may park while it runs, and
      # before the outbox is looked at, as one posts its answer before it parks: `settle`'s rule)
      private def hold_for_sw_fetch(turns)
        park_worker_reply(hold_deadline(ClockHolds::FETCH)) unless workers_parked?
        parked      = workers_parked?
        reply_ready = !@worker_host.outbox_empty?
        # A delivered reply refreshes the budget so the NEXT fetch in a sequence waits afresh instead
        # of inheriting a spent deadline (which would abandon it to a premature timeout).
        @clock_holds.reset(ClockHolds::FETCH) if reply_ready
        return nil unless reply_ready || (!parked && hold_left?(ClockHolds::FETCH))

        held_progressed = reply_ready && step_and_drain_progressed(@runtime.run_loop_step(0))
        probe = dom_call('eventLoopProbe')
        {
          'raf'        => !!probe['raf'],
          'async'      => true,
          'next_timer' => probe['nextTimer'].to_f,
          'progressed' => turns > 1 || held_progressed
        }
      end

      # Hold the virtual clock while a `ws.close()` handshake completes. Mirrors hold_for_sw_fetch,
      # but the reply arrives on the WS queue (the reader thread), not the worker outbox: park
      # briefly on that queue (GVL released, so the reader runs) and, once a frame is ready, deliver
      # it at the current instant (`run_loop_step(0)` → deliver_websocket_events clears the counter)
      # WITHOUT advancing time. Returns the frame-probe hash to hold; nil only once the deadline is
      # spent with nothing delivered, so the caller falls through to phase 2 and the clock resumes.
      private def hold_for_ws_close(turns)
        if @websocket_queue_head.nil? && @websocket_queue.empty? && hold_left?(ClockHolds::SOCKET_CLOSE)
          # Pop one event to block until the reader produces something, then park it in the one-slot
          # HEAD buffer — NOT pushed back onto the tail, which would reorder it behind anything the
          # reader enqueued in the meantime. deliver_websocket_events drains the head first. Mirrors
          # park_worker_reply.
          @websocket_queue_head = pop_with_timeout(@websocket_queue, WORKER_POLL_INTERVAL)
        end
        ready = !@websocket_queue_head.nil? || !@websocket_queue.empty?
        # A delivered frame refreshes the budget so the NEXT close in a sequence waits afresh.
        @clock_holds.reset(ClockHolds::SOCKET_CLOSE) if ready
        return nil unless ready || hold_left?(ClockHolds::SOCKET_CLOSE)

        held_progressed = ready && step_and_drain_progressed(@runtime.run_loop_step(0))
        probe = dom_call('eventLoopProbe')
        {
          'raf'        => !!probe['raf'],
          'async'      => true,
          'next_timer' => probe['nextTimer'].to_f,
          'progressed' => turns > 1 || held_progressed
        }
      end

      # Park briefly (GVL released) for an outstanding SW message swack / broadcast ack and deliver
      # it at the current instant, then RETURN — the caller proceeds to phase 2 and advances the
      # clock. Unlike `hold_for_sw_fetch` this does NOT hold time: a message/broadcast reply's test
      # advances its lifecycle-step / nav tasks via the clock, so holding on it deadlocks
      # (regressed about-blank-replacement). The only thing missing under load is worker GVL time for
      # the cross-isolate transferable reply to complete — a fixed micro-sleep isn't enough margin on
      # a loaded runner (postmessage.https transferable subtests), so we block on the outbox exactly
      # like the fetch hold / `settle`. Budget shared across frames (a genuinely stuck reply pays it
      # once — the spent deadline stays in the past, so later frames don't re-block and the clock runs
      # free until the reply lands or the test times out); reset in `run_event_loop_frame` once no
      # message/broadcast reply is outstanding, so the next one waits afresh.
      private def drain_pending_message_reply
        park_worker_reply(hold_deadline(ClockHolds::MESSAGE)) while worker_message_reply_pending? &&
          @worker_host.outbox_empty? &&
          hold_left?(ClockHolds::MESSAGE)
        # `deliver_worker_messages` (inside step_and_drain) refreshes the `MESSAGE` hold's budget whenever it
        # delivers a swack/bcack, so the NEXT reply in a sequence waits afresh — and it does so on
        # WHICHEVER drain path delivered the reply (this one, hold_for_sw_fetch's outbox drain, or
        # settle), which resetting only here would miss when a co-pending fetch hold delivers it.
        step_and_drain_progressed(@runtime.run_loop_step(0)) if !@worker_host.outbox_empty?
      end

      # Block up to one poll interval for a worker's post, nothing taken from the outbox: the wait releases the GVL so the
      # worker thread runs, and wakes the instant it posts (worker_delivery.rs `outbox_wait`). No-op if something is posted
      # already or the budget is spent. Shared by `settle` and the SW-fetch hold in `run_event_loop_frame`.
      private def park_worker_reply(deadline)
        return unless @worker_host.outbox_empty? &&
                      Process.clock_gettime(Process::CLOCK_MONOTONIC) < deadline
        @worker_host.outbox_wait(WORKER_POLL_INTERVAL)
      end
      # The CLOCK_MONOTONIC time a clock hold of `kind` ends — its budget begun with the first step that holds for it,
      # spent across the steps after, refreshed as a reply comes in (`ClockHolds#reset`) — and whether it is still to come.
      private def hold_deadline(kind) = Process.clock_gettime(Process::CLOCK_MONOTONIC) + @clock_holds.left(kind, CLOCK_HOLD_BUDGET)
      private def hold_left?(kind) = @clock_holds.left(kind, CLOCK_HOLD_BUDGET).positive?

      # Drain the async / navigation / form-submit / download chains a
      # `run_loop_step` (passed as `r`) may have queued, and report whether this
      # step+drain made observable progress. Shared by both phases of
      # `run_event_loop_frame`.
      #
      # A pending navigation/submit/reload intent counts as progress:
      # draining it rebuilds a child frame realm and fires that iframe's `onload`
      # synchronously, whose handler can queue the NEXT hop (submit-entity-body's
      # `run_simple_test` chain: form.submit() → realm rebuild → onload → next
      # form.submit()). That work happens entirely in the CHILD realm, so it bumps
      # the child's `settleGen`, never the main realm's `settle_gen` we sample, and
      # fires no main-realm timer. Snapshot the intent BEFORE draining: this call
      # consumes one hop and the onload re-queues the next, which the following
      # call sees — so the quiescence loop self-terminates when the chain ends.
      private def step_and_drain_progressed(r)
        pulled = drain_async_channels
        invalidate_find_cache
        drained_nav = pending_nav_intent?
        drain_task_intents
        # `r['dirtied']` already covers settleGen changes DURING the step; compare
        # the post-drain gen against the step's post-step gen (`r['gen']`, free —
        # no extra crossing) to also catch a main-realm change the drains caused.
        r['fired'].to_i.positive? || r['dirtied'] || pulled || drained_nav ||
          @runtime.settle_gen != r['gen'].to_i
      end

      # Clock-FREE read of a JS expression in the active browsing context. Unlike
      # `evaluate_script` (which ticks `tick_real_time` first), this is a bare
      # `dom_call` and advances no virtual time — so a caller polling page state
      # once per `run_event_loop_frame` (e.g. the WPT runner checking its harness's
      # completion sentinel) doesn't perturb the frame cadence the loop maintains.
      def peek_script(expr)
        dom_call('evalScript', expr.to_s, marshal_args([]))
      end

      # Any navigation intent queued and waiting for `drain_pending_navigation`
      # to act on it — the same set that method drains (location / frame nav / frame
      # submit / frame reload / reload / history traverse). The quiescence loop treats
      # a queued intent as progress because draining it does cross-realm work (rebuild
      # a child frame realm + fire its `onload`) that the main-realm `settleGen` /
      # fired-timer signals can't see. Aux-window opens are intentionally excluded:
      # they build a separate Browser, not a hop in a same-page chain.
      private def pending_nav_intent?
        @session_history.queued? || !own_planned.zero? || window_asked?
      end
      # Whether a window `window.open` made in this isolate has a navigation of its own planned, or a traversal queued that
      # plans one (`consume_pending_window_nav`) — none asked where it made none.
      private def windows_planned?
        !@runtime.window_realms.empty? && @runtime.call('windowsPlanned') == true
      end
      private def pending_navigation_besides_traversals?
        own_planned.anybits?(~Native::OWN_TRAVERSAL)
      end

      # Every background async channel's deliveries (EventSource / Worker / hijacked fetch / keepalive / postMessage / WebSocket /
      # image / agent notices), the service worker host's work and the navigations a worker asked of the session's other
      # windows, taken into JS state — a settle's, a poll's, a background window's step's alike: how many there were.
      ASYNC_CHANNEL_DELIVERIES = %i[
        deliver_event_source_events
        deliver_worker_messages
        deliver_hijacked_fetches
        deliver_keepalives
        deliver_window_messages
        deliver_websocket_events
        deliver_image_fetches
        deliver_agent_notices
        deliver_sw_host_work
        deliver_sw_client_navs
      ].freeze
      private_constant :ASYNC_CHANNEL_DELIVERIES

      private def deliver_async_channels = ASYNC_CHANNEL_DELIVERIES.sum {|deliver| send(deliver) }
      # …marking the find cache dirty if any delivered, which is what it returns: a poll's (`tick_real_time`), a
      # background window's step's.
      private def drain_async_channels
        delivered = deliver_async_channels.positive?
        @find_cache_dirty = true if delivered
        delivered
      end

      # This tick's deterministic virtual-clock advance (ms). Default is the fixed
      # `POLL_TICK_STEP_MS` — never wall-derived, so per-poll JS/Ruby/GC cost cannot
      # shift WHEN a timer fires (the wall-sync↔perf coupling this replaces). When
      # the page is observably idle (nothing runnable now, no background IO) but a
      # near-future timer is parked within `FF_HORIZON_MS`, fast-forward straight to
      # it — but only after the transient-guard window so pre-debounce states are
      # still observed across several polls. `FF_HORIZON_MS=0` ⇒ pure fixed-step.
      def horizon_fast_forward_step
        # Whether the page has work runnable at the CURRENT instant (a rAF or a
        # due-now timer). Only then does `tick_real_time` sub-step the advance into
        # frames — an idle/parked poll has nothing to render frame-by-frame, so it
        # stays a single step (no extra render phases on the common idle-wait poll).
        @page_runnable_now = false
        # Escape hatch to the legacy wall-sync clock (virtual advance = real
        # wall-elapsed per poll). The deterministic model decouples perf from
        # timing but can't match a real browser's wall-proportional cadence for
        # timing-fragile heavy-JS flows; `CSIM_CLOCK_WALL=1` restores wall-sync.
        if @clock_wall
          now = Process.clock_gettime(Process::CLOCK_MONOTONIC)
          step = ((now - (@wall_clock_last || now)) * 1000).to_i.clamp(0, 1000)
          @wall_clock_last = now
          return step
        end
        # (1) Background async (cheap Ruby-side checks, no V8 crossing) we must let
        #     land before jumping the clock: advance one fixed step, reset the guard.
        # (…a connection a server may send through among it: the clock is to keep to the real one, `keep_to_real_time`)
        if worker_pending? || event_source_pending? || hijack_fetch_answered? || outside_awaited? || keepalive_pending? || websocket_pending? || image_fetches_pending? || agent_notices_pending?
          @ff_transient_polls = 0
          return POLL_TICK_STEP_MS
        end
        # ONE V8 crossing: `delay` = ms until the nearest timer; 0 = runnable now
        # (a rAF or a due-now timer — equivalent to `has_ready_timer?`), -1 = none.
        delay = @runtime.next_timer_delay_ms
        # …or a worker's, whose timers fire on the window's clock (`worker_due_within`): the nearer of the two.
        if !@workers.empty? && (worker = worker_next_timer_at)
          worker = [(worker - @runtime.clock).ceil, 0].max
          delay  = delay.negative? ? worker : [delay, worker].min
        end
        # (2) Runnable now → fixed step, reset guard (not a quiet pre-debounce window).
        if delay.zero?
          @ff_transient_polls = 0
          @page_runnable_now  = true
          return POLL_TICK_STEP_MS
        end
        # (3) Nothing parked → nothing to fast-forward to.
        return POLL_TICK_STEP_MS if delay.negative?
        # (4) Beyond the horizon (ahoy 1000 / session-timeout / analytics): leave
        #     parked, advance only at the fixed rate. Not a transient window.
        if delay > FF_HORIZON_MS
          @ff_transient_polls = 0
          return POLL_TICK_STEP_MS
        end
        # (5) Near-future timer, page idle: hold the pre-debounce window for the
        #     guard so transient-catch tests observe the intermediate state.
        @ff_transient_polls = (@ff_transient_polls || 0) + 1
        return POLL_TICK_STEP_MS if @ff_transient_polls < FF_TRANSIENT_GUARD_POLLS
        # (6) Fast-forward: jump exactly to the next timer's due. `runLoopStepLocal`
        #     breaks on strict `nextDue > limit`, so `limit = virtualNow + delay`
        #     (== that timer's due) fires it — and ONLY it, not a timer 1 ms later.
        delay
      end

      def advance_virtual_clock_ms(ms)
        ms = ms.to_i
        tick_real_time(step_ms: ms) if ms > 0
      end
      # …a test's `sleep` on the driver's thread (`SleepHook`), to the nearest ms — but none from inside a call of the
      # host's into the window or a step under way, which a step must not nest in (`retry_slept`).
      def slept_ms(ms)
        return if @event_loop_running || !@runtime.at_top_level?

        keep_to_real_time
        advance_virtual_clock_ms(ms.round)
      end
      # …the app's `sleep` in the middle of a request the driver made of it on this thread (`SleepHook`), as a server takes its
      # time: the page's event loop runs on meanwhile, a timer's `stop()` or its `location` reaching the fetch under way — but
      # no document is made from inside the fetch, what its tasks planned the fetch's caller's to take as it returns (the
      # navigation under way, ended by one begun since, makes none: `navigate`) — and no task at all runs under a
      # script of the page's, as a fetch it made run-to-completion holds (an inserted script's, a synchronous XHR's: Chrome and
      # Firefox `after` before the timer it set before them).
      # (…its response in at the end of it, ahead of the others that come in at that instant — a script's fetch's landing
      # (script_fetch.rs): the tasks due before it run, and the clock moved on to it with none of those due then: Chrome and
      # Firefox run a parser-blocking script before an `async` one whose server took as long, csim-bench r13 `rv_abf`)
      # (…its last millisecond the clock's alone, the loop stepping whole ones: V8Runtime#run_loop_step)
      # (…and no time passes the page once another navigation took the place of the one it is a request of, which goes on then:
      # `navigation_overtaken?`)
      SERVER_TIE_MS = 1
      def server_slept_ms(ms)
        return unless ms.positive?

        @server_slept += ms
        return if navigation_overtaken? || (@ticking && !@runtime.at_top_level?) || @runtime.call('scriptOnStack')

        if ms > SERVER_TIE_MS
          @ticking ? step_within_tick(ms - SERVER_TIE_MS) : tick_real_time(step_ms: ms - SERVER_TIE_MS, drain: false)
        end
        @runtime.call('clockOn', [ms, SERVER_TIE_MS].min) unless navigation_overtaken?
      end
      # …of a request made between two steps of a tick — a frame's navigation a timer of the page's planned, taken as its turn
      # comes (`take_frame_navigations_due`) — the event loops run on within that tick.
      # (…the frames' navigations due by then taken meanwhile, but none as one of those waits in turn — a traversal's, any other
      # awaiting its response with nothing nested in it: `await_response`)
      private def step_within_tick(ms)
        taking, @taking_frame_navigations = @taking_frame_navigations, @taking_meanwhile
        meanwhile, @taking_meanwhile      = @taking_meanwhile, taking
        @runtime.call('queueNavigationTurn') if taking && !meanwhile && own_planned.anybits?(Native::OWN_FRAMES_PLANNED)
        left = ms
        loop do
          began = @runtime.clock
          r     = @runtime.run_loop_step(left)
          left -= @runtime.clock - began
          @find_cache_dirty = true if r['dirtied'] || r['fired'].to_i > 0
          break if left <= 0 || !r['navigation'] || navigation_overtaken?
        end
        step_background_windows(ms)
      ensure
        @taking_frame_navigations = taking
        @taking_meanwhile         = meanwhile
      end
      # …a synchronous fetch's server time `slept` (`server_timed_sleeps`), which what is waiting inside it waits through: the
      # page's clock moved on by it as the server took it — none of the time it really took its scripts' (`agentExcuse`), as
      # a script's own fetch's is none (`script_fetch_start`). Where no task may run in it (a step of the event loop's under
      # way, a script on the stack) the clock alone moves.
      def server_time_waited(slept)
        return unless slept.positive?

        @runtime.call('agentExcuse', slept)
        return clock_moved_by(slept) if @ticking || @runtime.call('scriptOnStack')

        server_slept_ms(slept)
      end
      # How long the servers of the requests made on this thread have slept, in ms: a fetch's between two points of it
      # is what its hops took, which its entry in the timeline tells apart (resource_timing.rs) — as counted where they
      # are, else as they ran on the event loop.
      def server_slept = Thread.current.thread_variable_get(:csim_server_slept)&.fetch(:slept) || @server_slept
      # A request the app answers on this thread inside the block, its server's sleeps counted rather than run on the event
      # loop (`SleepHook`'s thread variable): its answer, a Hash, with how long they came to, `'slept'` (none for none) — a
      # frame navigation's whose build waits for that much virtual time as a script's fetch lands (frame_response.rs) — and,
      # where the server slept as it sent the body, `'paced'`, what of it had come when (`read_rack_body`).
      def server_timed
        result, slept, paced = server_timed_sleeps { yield }
        return result unless result.is_a?(Hash) && (paced || slept.positive?)

        result.merge('slept' => slept, 'paced' => paced)
      end
      # …the block's answer, what its server's sleeps came to — counted on from `from`, what an earlier hop's of the same
      # navigation had — and what of a body read meanwhile had come when, where it slept over one.
      def server_timed_sleeps(from = 0.0)
        outer = Thread.current.thread_variable_get(:csim_server_slept)
        slept = {slept: from}
        Thread.current.thread_variable_set(:csim_server_slept, slept)
        [yield, slept[:slept] - from, slept[:paced]]
      ensure
        Thread.current.thread_variable_set(:csim_server_slept, outer)
      end
      # Whether the app is answering a request of `driver`'s session on this thread — its body read too, which an app streams
      # as it goes (`in_app_call`). A thread's, not a fiber's: an app's sleep in a fiber of its own is the app's all the same.
      def self.in_app_call?(driver) = Thread.current.thread_variable_get(:csim_app_calls)&.include?(driver)
      private def in_app_call
        calls = Thread.current.thread_variable_get(:csim_app_calls)
        Thread.current.thread_variable_set(:csim_app_calls, [*calls, @driver])
        yield
      ensure
        Thread.current.thread_variable_set(:csim_app_calls, calls)
      end

      # Re-sync the Ruby-side timer state with a freshly-rebuilt JS context: whether its event loop has work as the engine
      # has it of the new context (timers.rs `EventLoop::active`), and the `@polling_grace` grace window cleared, so the
      # previous page's pending-timer state doesn't leak into the next test, leaving `Driver#wait?` true and dragging
      # every failing matcher through the full `default_max_wait_time` retry loop.
      def reset_timer_state
        @wall_clock_last    = Process.clock_gettime(Process::CLOCK_MONOTONIC) # CSIM_CLOCK_WALL escape hatch: don't replay the prev page's gap
        @timers_active      = @runtime.call('timersActive') == true
        @polling_grace      = nil
        @last_polled_gens   = {}
        @idle_settle_polls  = 0
        waited_on_afresh
        @clock_at_look      = nil
        @ff_transient_polls = 0
        # No read of the previous document owes anything — see `tick_for_read`, `read_round_trip`.
        @read_owes_tick      = false
        @round_trips_owed_ms = 0
        @last_read_handle = nil
        @last_state_read_handle = nil
        @context_gen       += 1
      end

      attr_reader :context_gen

      # A form's submission in the current document (the page's, an entered frame's), its request as it was submitted
      # (`formSerialize`): routed, then navigated (`submit_form_in_realm`) — the current document's, for what its
      # response would download (`from_document`).
      def submit_form_spec(spec)
        return unless spec.is_a?(Hash)

        invalidate_find_cache
        from_document(@current_realm_id.to_i) { submit_form_in_realm(@current_realm_id.to_i, spec) }
      end
      # A navigation the document of realm `realm` makes, run with it its source (`@source_realm`): what a download
      # its response is may be saved by (`save_downloaded_response`), and what the opener policy a document of a local
      # scheme it makes inherits is of (`navigation_policy`).
      def from_document(realm)
        saved, @source_realm = @source_realm, realm
        yield
      ensure
        @source_realm = saved
      end
      # A form's submission as its request — [method, url, body, content_type], the body and its type nil for a GET — or
      # nil where it submits nothing (its action no URL), the engine's (text_codec.rs `form_request`): `spec` the form's
      # (`formSerialize`), its action resolved as `action_url`. Each entry string {'name','value'} or file
      # {'name','file'=>true,'filename','type', and 'path' or 'bytes'}: a file's bytes read — only where its body carries
      # them — from the file a picked one names, else the VM's (an in-memory `new File([…])`).
      def form_request(spec, action_url)
        list = (spec['entries'] || []).map {|e|
          next [e['name'].to_s, e['value'].to_s] unless e['file']

          [e['name'].to_s, e['filename'].to_s, e['type'].to_s, e['path']&.to_s&.b, e['bytes']&.to_s&.b]
        }
        Native.form_request(action_url.to_s, spec['method'].to_s, spec['enctype'].to_s, spec['encoding'] || 'UTF-8', list)
      end

      # Spawn a background thread that will call into the host Rack app, registered
      # for the session-boundary drain. Spawn and registration share one critical
      # section so the thread's ensure-side deregistration can never run first.
      # Anything escaping the body — a fire-and-forget thread has nowhere to report
      # it — is contained here so a later `join` can't re-raise it into `reset!`.
      private def spawn_app_request_thread(&body)
        # (…a request a worker's thread spawned still the worker's: judged by its record, as on its own thread — a
        # keepalive fetch's cookies by its site for cookies)
        worker_record = Thread.current[:csim_worker_record]
        @app_request_lock.synchronize do
          thread = Thread.new do
            begin
              Thread.current[:csim_worker_record] = worker_record
              body.call
            rescue Exception => e
              warn "[capybara-simulated] background app request thread died: #{e.class}: #{e.message}"
            ensure
              @app_request_lock.synchronize { @app_request_threads.delete(Thread.current) }
            end
          end
          @app_request_threads[thread] = true
          thread
        end
      end

      # Join every registered background app-request thread (see reset! for why they
      # must not cross the session boundary). A thread that outlives the budget is
      # DROPPED from the registry — one permanent wedge must cost one boundary its
      # budget, not every later one — and warned about; its own ensure tolerates the
      # early removal.
      def drain_app_request_threads
        deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + APP_REQUEST_DRAIN_BUDGET_S
        @app_request_lock.synchronize { @app_request_threads.keys }.each do |t|
          next if t.join([deadline - Process.clock_gettime(Process::CLOCK_MONOTONIC), 0].max)
          @app_request_lock.synchronize { @app_request_threads.delete(t) }
          warn "[capybara-simulated] background app request still running at the session boundary (#{t.inspect})"
        end
      end

      def reset!
        @font_files_fetched = nil   # what this session's documents fetched of @font-face sources: the next test's fetch again
        @window_responses = nil     # the responses of the windows this session's pages opened: none of the next test's
        # Background app requests must not cross the session boundary — QUIESCE them
        # before touching anything else. Diagnosed on Discourse (2026-08-22): a
        # leftover async image fetch, holding ActiveRecord's pinned-connection + pool
        # locks inside `checkout`, sat in a `PG::Connection#exec` that never returned
        # while the next example's first DB access queued behind it (live lock-owner
        # dump). The lost reply implicates a raw-socket co-user that bypasses AR's
        # per-connection lock — Discourse's mini_sql `DB.exec` in test hooks fits —
        # which is also why the harness drains again ahead of app after-hooks
        # (csim_rspec prepend_after); this reset-time drain is the driver's own
        # boundary. AR acquires those locks under
        # `Thread.handle_interrupt(Exception => :never)`, so the wedge shrugged off
        # Timeout and SIGTERM: the order-dependent 300 s example timeouts and the
        # uninterruptible suite hang were both this. Joining mirrors a real stack
        # anyway — the server finishes an aborted request; only the client-side wait
        # is discarded.
        # (…the reports queued sent first, as a browser sends them past their page — and none from here on)
        @reports.close
        drain_app_request_threads
        # (…and the image fetches' results: one a thread finishes after this finds no slot and keeps nothing)
        @image_fetch_lock.synchronize do
          @image_fetch_results.clear
          @image_fetch_flights.clear
          @image_fetch_latest.clear
        end
        @script_fetches.clear
        @asset_memos.clear_flights
        @sticky_headers.clear
        # The driver-side resize buffer has to clear too — without
        # this the previous test's `driver.resize(425, …)` leaks into
        # the next test's default viewport and any cascade rule that
        # gates on `(min-width: …)` reports the wrong answer for the
        # whole new test (Forem's comment-actions dropdown is
        # mobile-collapsed-by-default). The exception is the
        # `default_viewport` channel — drivers built for a mobile
        # session (Discourse's `playwright_mobile_chrome`) need to
        # stay mobile across resets, not snap back to desktop on the
        # next mobile-tagged test.
        if @default_viewport
          @viewport_width  = @default_viewport[0]
          @viewport_height = @default_viewport[1]
        else
          @viewport_width  = nil
          @viewport_height = nil
        end
        record_response(*ABOUT_BLANK_RESPONSE)
        @document_handle = 0
        # A test may leave a frame switched-to without switching back
        # (Capybara's reset_session spec covers exactly this); start the
        # next test back on the main document.
        reset_frame_scope
        @session_history.clear
        @app_served_origins = nil      # (…the origins the app served the last test's documents at: `app_served`)
        @reaches_app_memo = nil
        @resolve_against_cache = nil   # (…the URLs the last test's documents resolved: `resolve_against`)
        @module_source_maps = nil      # (…and the source maps its modules named: `note_module_source_map`)
        # (…the URLs its page passed through that a matcher had not seen yet, and the one its last action began at:
        # `note_url_changes`; and a load-time navigation it left due: `take_load_navigations`)
        @recent_urls.clear
        @recent_urls_last_push_at = nil
        @action_url_baseline      = nil
        @load_navigations_due     = false
        Native.cors_preflight_cache_clear(@cors_preflight_cache)   # the window's CORS-preflight cache: a test's grants none of the next's
        # Hand the live trace off to `@pending_trace` so an after-hook
        # running after `reset_session!` (Capybara's per-test teardown
        # order) still finds it. Anything stuck in `@pending_trace`
        # from a prior test is dropped — better than fusing two
        # tests' actions into one record.
        @pending_trace    = @trace
        @trace            = nil
        @recording_action = false
        @page_listeners   = nil   # (…and the suite's listeners to its page: `listen_page_event`)
        @page_clock       = nil   # (…and the clock it set: `install_page_clock`)
        @saved_downloads  = nil   # (…and the downloads its pages saved: `saved_downloads`)
        # Cancel any open SSE reader threads — the new VM has no JS-side
        # EventSource instances to dispatch into, and the old handles
        # would collide on the fresh handle counter the bridge starts
        # from after `reset_page`. Same shape for worker threads.
        reset_event_sources
        reset_hijacked_fetches
        reset_workers
        reset_websockets
        # (…what they read and write, once none of them is left to)
        Native.cookie_jar_clear(@cookie_jar)
        Native.http_auth_clear(@auth_cache)
        Native.storage_clear(@local_storage)
        Native.session_partition_clear(@session_partition)
        Native.storage_clear(@session_storage)
        # (…and the posts and the `storage` events its documents were still to take, none of which the next test's
        # documents were there for)
        @mailbox.clear
        # (…and the navigations parked on a worker activating, which the next test's workers are none of — each of a
        # navigable whose session history is cleared, of the page it left: `run_navigation`)
        (@sw_deferred_navigations + @sw_navigations_due).each {|navigation, _| navigation.close }
        @sw_deferred_navigations.clear
        @sw_navigations_due.clear
        let_go_of_awaited_navigations
        Native.blob_registry_clear(@blob_window)
        # (…and not the HTTP cache, which a browser's reset keeps: Driver#http_cache)
        # (…the next test's window a new browsing context's, of a group of its own: no origin's agent cluster keyed by a
        # document of this one's, nor a domain any of them wrote counted — realm_location.rs `forgetOrigins`)
        @browsing_context_group.renew
        @runtime.reset_page
        @runtime.call('forgetOrigins')
        # (…and the timers the last test's page had still to run gone with it: told of no more, or the next test's first
        # visit would run the outgoing about:blank's due tasks, of which it has none — `flush_outgoing_page_init`)
        @runtime.call('timersIdle')
        # (…the console's lines wanted by nothing of the last test's: the trace it had is pending, its listeners gone)
        tell_console_wanted
        reset_timer_state
        # (…and nothing the last test's pages planned is owed to a poll: `take_planned`)
        @plans_left = false
        invalidate_find_cache
        @reports.open
      end

      # Tear down an auxiliary window's Browser when its window closes (the
      # Driver calls this on close_window / reset!). Releases what a bare GC of
      # the isolate would NOT: live background threads (worker / SSE / hijacked-
      # fetch / WebSocket readers). Runs while the runtime is still alive.
      # Each step on its own (`disposing`): every one lets go of what no other does — an isolate, a registry's entries — so
      # one that raises skips none after it.
      def dispose
        # (…its traversable closed — no window's familiarity goes through it after — and its blob URL registry first,
        # process-global as a message carried out of its isolate is — blob_registry.rs)
        disposing { @session_history.close! }
        disposing { Native.blob_window_dispose(@blob_window) }
        # (…and its number the driver's no more: nothing the engine's registries keep of it is delivered here)
        disposing { @driver.window_gone(@window_number) if @driver.respond_to?(:window_gone) }
        # An aux window's background app requests are the same boundary hazard
        # reset! drains (Driver#reset! disposes aux windows BEFORE the primary's
        # reset, so without this they'd cross into the next test untouched).
        disposing { @reports.close }
        disposing { drain_app_request_threads }
        disposing { reset_workers }
        disposing { reset_event_sources }
        disposing { reset_hijacked_fetches }
        disposing { reset_websockets }
        disposing { @mailbox.close }
        # (…its service worker registrations where it hosts the session's — else its clients forgotten there — and its
        # storage sheds: its sessionStorage's, and a localStorage one no driver gave it)
        disposing { sw_host? ? Native.sw_clear(@sw_partition) : sw_window_gone }
        disposing { Native.storage_clear(@session_storage) }
        disposing { Native.storage_clear(@local_storage) if @local_storage_owned }
        disposing { Native.cors_preflight_cache_drop(@cors_preflight_cache) }
        # Dispose the JS runtime/isolate itself — for an auxiliary window this
        # Browser is the isolate's last owner, but dropping the last reference
        # reclaims nothing: the engine roots every attached host fn, and they
        # capture this Browser (see V8Runtime's `@@live`). Without this, each
        # closed window leaked a live V8 isolate (RSS climbed across a long
        # suite). Only reached on teardown, never on the per-test `reset!` path
        # (which keeps the runtime).
        disposing { @runtime.dispose }
        # …and the IndexedDB databases, caches and clipboard of a partition this window alone had (one a driver gave it is
        # the driver's).
        disposing { Native.session_partition_clear(@session_partition) if @session_partition_owned }
        nil
      end

      # One step of `dispose`: an error it raises warned of — a teardown that failed is a leak to explain — and swallowed.
      private def disposing
        yield
      rescue StandardError => e
        warn "capybara-simulated: a window's teardown step failed: #{e.class}: #{e.message}"
      end

      # ── Host-fn callbacks invoked by bridge.js ──────────────────

      # (…a mode's verdicts judged against `client_url`'s origin, a worker script's 'same-origin')
      # An element's GET of `url` (a script inserted, a `<link>` that is no sheet, a hint) as its node document — realm
      # `realm` — requests it, as the engine's `plan` of it says (`request_of_plan`): `rack_fetch`'s answer — a CORS
      # request where its `crossorigin` makes it one — the time its server took counted where it lands that much later
      # (`counted_fetch`).
      def subresource_fetch(url, realm, plan, counted: false)
        return counted_fetch { subresource_fetch(url, realm, plan) } if counted

        mode, credentials, policy, dest, headers = request_of_plan(plan)
        client = client_for(realm, policy)
        rack_fetch('GET', url, '', headers, 'follow', mode, ua_headers: PREFETCH_HEADERS, credentials: credentials, referrer_policy: client[:policy], referrer: client[:referrer], client_url: client[:url], dest: dest,
                                                  client_origin: client[:origin], client_realm: client[:realm], csp: client[:csp])
      end
      def rack_fetch_body(url, cors_mode: nil, credentials: 'same-origin', client_url: nil, client_origin: nil, referrer: nil, referrer_policy: nil, client_realm: nil, csp: nil,
                          initiator: nil, dest: nil)
        result = rack_fetch('GET', url, '', {}, 'follow', cors_mode, credentials: credentials, client_url: client_url, client_origin: client_origin, referrer: referrer,
                                                                     referrer_policy: referrer_policy, client_realm: client_realm, csp: csp, initiator: initiator, dest: dest)
        # The URLs its redirects went through and the one it came from at last, whose stored responses what is made of it
        # is kept with (`durable_source`).
        Thread.current[:csim_asset_url_list] = result && result['url_list']
        # What the asset's Resource Timing entry reports — kept beside the cached body (see
        # `external_asset_response`), since the body alone is what the loader hands back.
        Thread.current[:csim_asset_meta] = result && Native.resource_timing_meta(result)
        # …and whether it forbids being stored at all, which `external_asset_response`'s per-document memo honours.
        Thread.current[:csim_asset_no_store] = result && Native.http_no_store(result['headers'] || {})
        # …and its bytes where its text is not them (a byte-order mark taken off, an encoding other than UTF-8 decoded) —
        # elsewhere they are its text's UTF-8: what a script's integrity is a digest of and its source is decoded from
        # (`external_asset_response`).
        raw = result && result['body_bytes']
        Thread.current[:csim_asset_bytes] = raw if raw && raw.b != result['body'].to_s.b
        # (…a script's or a style sheet's resource loads with an ok status alone, 200 to 299: HTML "fetch a classic script",
        # "fetch and process the linked resource")
        return nil unless resource_loaded?(result) && (200..299).cover?(result['status'].to_i)
        result['body'].to_s
      end

      # Whether a resource the host loads came in `result` (`rack_fetch`'s): a response, and its body whole — one the wire
      # cut short (`framed_response`) fails the load, as a network error does (Chrome and Firefox: a script's, a style
      # sheet's, an image's `error`).
      def resource_loaded?(result) = result && !result['body_error']

      # The facts of the Resource Timing entry of a module a graph fetched, as it lands (`module_fetch_take`), for its realm to
      # file at once (subresource-host.js `fileModuleTiming`): its fetch's beginning and end on the page's clock, `times`, its
      # response (`meta`) or a controlling service worker's answer (`answer`), `kind` the consumer kind it is filed as — a
      # modulepreload's link's — none a module script's, and `leg` its time with the service worker it was offered to
      # (resource_timing.rs `WorkerLeg`).
      private def note_module_timing(url, times, meta: nil, answer: nil, kind: 0, leg: nil)
        return unless meta || answer

        began, ended = times
        @module_timings[Thread.current] = {
          'url'       => url,
          'kind'      => kind,
          'startTime' => began,
          'endTime'   => ended,
          'worker'    => leg,
          'meta'      => meta,
          'answer'    => answer
        }
      end
      def take_module_timing = @module_timings.delete(Thread.current)

      # A resource fetched for its Resource Timing entry — a `<video>`'s poster, a `<track>`'s file, an SVG `<use>`'s
      # document, an `<embed>` / `<object>` resource. Returns the fetch
      # facts (`resource_timing_meta`), or nil when the URL can't resolve; a 4xx/5xx still returns
      # facts so the entry records, as a browser files one for a failed media load.
      # (…an element's of the document of realm `realm`, its request the engine's `plan` of it — subresource_plan.rs — its
      # mode as it says, no-cors too, and its destination — referred by `referrer` where it names one of its own: a CSS
      # image's, its sheet's location)
      # (…each landing as long after its fetch began as its server took: `counted_fetch`)
      def resource_timing_fetch(url, realm, plan, referrer = nil)
        key = resolve_against_current(url.to_s)
        return nil unless key.is_a?(String)
        mode, credentials, policy, _, dest, accept = Native.subresource_plan_fields(plan.to_i)
        client = client_for(realm, policy, referrer: referrer.to_s.empty? ? nil : referrer)
        # (…and an image's — a background's, an SVG `<use>`'s document — or a track's its body, whatever type it is served as,
        # which no browser goes by; its bytes as they came, which a text body would mangle — an opaque response's too, which it
        # shows)
        body = %w[image track].include?(dest.to_s)
        counted_fetch {
          result = rack_fetch('GET', key, '', {'Accept' => accept}, 'follow', mode,
                              credentials: credentials, client_url: client[:url], referrer: client[:referrer], referrer_policy: client[:policy],
                              initiator: client[:initiator], client_origin: client[:origin], client_realm: client[:realm], csp: client[:csp], dest: dest, body_raw: body)
          meta = result && Native.resource_timing_meta(result)
          if meta && body
            meta['body']       = document_payload(result['body_raw'] || result['opaque_render'])
            meta['freshUntil'] = image_fresh_until(key)
          end
          meta
        }
      end

      # Fetch a source body, and report the URLs its fetch went through — each redirect's and its own — which name the
      # stored responses the cache may keep what is made of the body with (http_cache.rs `keep_source`): for as long as
      # the server's own cache directives keep each of them (RFC 9111 §5.2.2 / §4.2.2 heuristic), NOT a URL-shape
      # guess, and no longer than the store itself has them.
      # Used by the external-asset cache (`external_asset_response`, scripts + stylesheets); name is generic.
      # (…`mode` its request's: a module script's "cors", none a classic one's — with its `credentials` mode; `client`
      # its request client where the caller has it already)
      def durable_source(url, realm = 0, element_policy = nil, referrer: nil, dest: nil, mode: nil, credentials: 'same-origin',
                         client: client_for(realm, element_policy, referrer: referrer))
        body = rack_fetch_body(url, cors_mode: mode, credentials: credentials, client_url: client[:url], referrer: client[:referrer], referrer_policy: client[:policy],
                                    client_origin: client[:origin], client_realm: client[:realm], csp: client[:csp], initiator: client[:initiator], dest: dest)
        return [nil, nil] unless body
        [body, Thread.current[:csim_asset_url_list] || [url]]
      end

      # Decoded-image cache: SHA-256 of the encoded bytes => {'width'=>, 'height'=>,
      # 'bytes'=> packed RGBA String}. Decoding an image is the expensive
      # step, so — like the V8 bytecode cache and the parsed-stylesheet cache — we keep
      # the decoded pixels content-addressed and reuse them for every `<img>` whose
      # bytes match, across elements AND visits. The bytes themselves come through
      # `rack_fetch` on every load, so WHETHER a URL still yields the same image is the
      # HTTP cache's (RFC 9111) call, not this table's — a `no-cache` avatar that
      # changed on the server decodes afresh, and a test's new bytes at a reused URL
      # are never shadowed by a previous test's pixels. Bounded by the pixels' bytes, not a
      # count — a photo's are tens of megabytes, an icon's a few kilobytes — so an app
      # cycling through many distinct images can't grow it past that, and a page of
      # photos, a hundred megabytes or two, is decoded once. A small one counts as a
      # megabyte: some 512 of those at most.
      IMAGE_CACHE_BYTES  = 512 << 20
      IMAGE_LEAST_BYTES  = 1 << 20
      @@image_cache      = BytesLru.new(IMAGE_CACHE_BYTES)
      @@image_cache_lock = Mutex.new

      # A document starts loading — the page's, a frame's, an auxiliary window's (the bridge's `loadDocument` asks,
      # and keeps the answer: handles.js `docToken`): a token of its own, naming its memo of the window's memory cache in
      # `external_asset_response` (http_cache.rs `DocumentMemos`).
      def asset_document_started = @asset_memos.start

      # (…fetched, where no cache has it, as the document of realm `realm` (0 the page) requests it: its Referer that
      # document's URL under its policy — or the one its element's `referrerpolicy` sets, `policy` — or `referrer`, an
      # imported module's referring script's base URL, under it; its cookies and Sec-Fetch-Site that document's: a frame's
      # style sheet a frame's)
      # (…`dest` its destination — `script`, `style` — which its Fetch Metadata reports, and `mode` its mode — a module
      # script's "cors", with its `credentials` mode, which its response is checked by: a body either memo keeps answers
      # only a request of the same mode, credentials and client origin, which the CORS check it passed was of)
      # …a page's request of one — its client realm `realm`'s, as the engine's `plan` of it says, its destination too;
      # `referrer` where it names one of its own (an `@import`'s, its importing sheet's location) — answered as
      # `external_asset_response` answers it.
      # (…`since`, a parser-blocking script's a controlling service worker let through: how long ago, in virtual ms, its
      # fetch is dated to have begun — its server's sleeps counted as the request is made, none of their real time the page's
      # script time, and only what is left of them past that date run on the event loop, as its network slot's would be)
      # (…`waits` false, a style sheet's the cascade reads: one under way joined for its answer, none of what is left of its
      # server's time waited on the event loop — its load's to wait for, the cascade's never)
      def planned_external_asset(url, document, realm, plan, referrer = nil, since: nil, waits: true)
        mode, credentials, policy, dest = request_of_plan(plan)
        referrer = nil if referrer.to_s.empty?
        return external_asset_response(url, document, realm, policy, referrer: referrer, dest: dest, mode: mode, credentials: credentials, waits: waits) unless since

        answer, slept = server_timed_sleeps {
          external_asset_response(url, document, realm, policy, referrer: referrer, dest: dest, mode: mode, credentials: credentials, waits: waits)
        }
        @runtime.call('agentExcuse', slept) if slept.positive?
        left = slept - since.to_f
        server_slept_ms(left) if left.positive?
        answer
      end
      # …answered as [its text, nil where the load failed; the facts of the response it came from (`resource_timing_meta`,
      # nil for none: a network error); its bytes where its text is not them] — each request's its own, two requests of
      # one URL two responses — or nil where the URL resolves to none.
      def external_asset_response(url, document = nil, realm = nil, policy = nil, referrer: nil, dest: nil, mode: nil, credentials: 'same-origin', waits: true)
        request = asset_request(url, document, realm, policy, referrer: referrer, dest: dest, mode: mode, credentials: credentials, waits: waits)
        return request unless request.is_a?(AssetRequest)

        asset_answer(request, asset_fetch(request))
      end
      # What an asset's request comes to before any fetch (`external_asset_response`): its answer from memory — the
      # document's memo of it, else the session's HTTP cache's — nil where its URL resolves to none, or the request to fetch
      # (`asset_fetch`).
      AssetRequest = Struct.new(:key, :document, :memo_key, :shared_key, :client, :realm, :policy, :referrer, :dest, :mode, :credentials)
      # (…`joins` false: none of a fetch under way taken, its asker one to take it itself: `script_fetch_start`)
      private def asset_request(url, document, realm, policy, referrer:, dest:, mode:, credentials:, joins: true, waits: true)
        # A blob:/data:/about: document's location can't anchor an absolute-path
        # `src=/common/…` (URI.join on a `blob:` URL yields nothing usable), but its
        # `<base href>` points at a real http(s) origin — so for THOSE documents
        # resolve against `<base href>` (HTML base-tag semantics) and the script loads.
        # Ordinary http(s) pages keep the document-URL base so the hot path skips the
        # `document_base_url` dom_call (CLAUDE.md rule 3).
        needs_base = page_url.to_s.start_with?('blob:', 'data:', 'about:')
        key = resolve_against_current(url.to_s, use_base: needs_base)
        return nil unless key.is_a?(String)
        # (…by its destination — a preload of one `as` is no other's response, HTML's map of preloaded resources — and a
        # CORS request's by its mode and credentials: one document's client is of its one origin, which the process-wide
        # cache keys by too — a frame's its own, a no-cors one's as well, as whether its response is opaque to its client
        # is the client's origin's — worked out only where that cache is asked)
        memo_key = Native::DocumentMemos.key(dest, mode, credentials.to_s, key)
        # One fetch per URL per DOCUMENT (`document`, the asking realm's token), whatever the response's freshness says —
        # a browser's memory cache (http_cache.rs `DocumentMemos`). `no-store` alone is fetched every time, and a document
        # that loads again — a frame reloaded — has a memo of its own. A failed one is kept by
        # none (Chrome's memory cache keeps no error: a link inserted again fetches it again), but by the element whose
        # fetch it was, for the sheet it obtains (sheet_fetch.rs `asset`).
        # (A body served from memory carries the facts of the response it came from, for whoever files its Resource
        # Timing entry — `note_module_timing` reads them where `rack_fetch_body` would have left them.)
        # (…a document whose memo is let go of — past the last 16 — none at all: `false`)
        e = document && @asset_memos[document.to_i, memo_key]
        document = e == false ? nil : document&.to_i
        if e
          Thread.current[:csim_asset_meta] = e[1]
          return e
        end
        # (…or the answer the fetch of it under way brings — a script's, made as it was prepared: one fetch, as the module
        # map's entry being fetched is one, whoever asks next — a modulepreload, a module graph — what is left of its
        # server's time, past the clock now, the joiner's wait's, on the clock as a server's sleep in its own fetch would
        # be; none of it where it has passed)
        if joins && document && (slot = @asset_memos.flight(document, memo_key)&.then {|id| @script_fetches[id] })
          left = slot[:began] + slot[:slept] - @runtime.realm_direct_call(0, 'eventLoopNow').to_f
          server_slept_ms(left) if waits && left.positive?
          return asset_answer(slot[:request], slot[:result]) if slot[:result]
        end
        client     = client_for(realm.to_i, policy, referrer: referrer)
        shared_key = "#{memo_key} #{client_origin_of(client)}"
        # A fresh VM per visit would otherwise fetch — and decode — the same fingerprinted app assets on every visit,
        # where a browser's HTTP cache answers: the source the cache keeps of a response it still has, fresh (http_cache.rs
        # `source`) — across visits and `reset!`s alike. (…none for a request the session refuses now: a memo of a response
        # it was let fetch then)
        if !network_refused?(key) && (kept = @http_cache.source(shared_key)) && !redirect_unchecked?(client, kept[1])
          Thread.current[:csim_asset_meta] = kept[1]
          return kept
        end
        AssetRequest.new(key, document, memo_key, shared_key, client, realm.to_i, policy, referrer, dest, mode, credentials)
      end
      # …its fetch: `durable_source`'s spec-compliant fetch, with what the fetch left of the response beside the body.
      private def asset_fetch(request)
        Thread.current[:csim_asset_meta] = Thread.current[:csim_asset_bytes] = Thread.current[:csim_asset_no_store] = nil
        started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        body, url_list = durable_source(request.key, request.realm, request.policy, referrer: request.referrer, dest: request.dest, mode: request.mode,
                                                                                       credentials: request.credentials, client: request.client)
        {body: body, url_list: url_list, meta: Thread.current[:csim_asset_meta], bytes: Thread.current[:csim_asset_bytes],
         no_store: Thread.current[:csim_asset_no_store], times: [started, Process.clock_gettime(Process::CLOCK_MONOTONIC)]}
      end
      # …and what it answers, kept by the memos it may be kept by.
      private def asset_answer(request, fetched)
        meta = Thread.current[:csim_asset_meta] = fetched[:meta]
        fetched[:body] ? asset_kept(request, fetched) : [nil, meta, nil]
      end
      private def asset_kept(request, fetched)
        answer = asset_text(fetched)
        text, meta, bytes = answer
        @asset_memos.keep(request.document, request.memo_key, answer) if request.document && !fetched[:no_store]
        # (…and by the cache, with the responses it stored for the fetch, where it stored every one: `durable_source`)
        kept = !fetched[:no_store] && @http_cache.keep_source(request.shared_key, text, meta, bytes, fetched[:url_list])
        hold_text(text) if kept && request.dest == 'script'
        answer
      end
      # …`[its text, its facts, its bytes where they are not its text's]`.
      private def asset_text(fetched)
        body = fetched[:body]
        # Script / stylesheet source is TEXT, but the raw Rack / binread body
        # arrives BINARY-tagged (see `RuntimeShared.utf8_text`). (…its bytes kept beside it where the text is not them:
        # `rack_fetch_body`)
        text  = RuntimeShared.utf8_text(body)
        bytes = fetched[:bytes] || (body.b if text.b != body.b)
        # (…frozen where a memo keeps them: every page that asks is answered with these very objects, which what is worked
        # out of a module's text is kept by — `RuntimeShared.text_facts`)
        unless fetched[:no_store]
          text.freeze
          bytes&.freeze
        end
        [text, fetched[:meta], bytes]
      end

      # ── EventSource (SSE) ──────────────────────────────────────────
      #
      # Mastodon (and any app using Server-Sent Events) opens an `EventSource` to a streaming endpoint and expects pushed
      # events to fire `message` / typed listeners on the live instance:
      #   1. JS-side `new EventSource(url)` calls `eventSourceOpen` with its request, which returns an integer
      #      handle and spawns a Ruby thread.
      #   2. The thread fetches the request as every request is fetched (`rack_fetch`, the engine's FetchPlan: its
      #      cookies, its CORS check, its redirects) over a connection of its own (`event_stream_transport`), and reads
      #      the body as it comes, pushing each `{id:, type:, data:, lastEventId:}` (or `{type: '__open', url:}` /
      #      `{type: '__error', message:}` sentinel) onto a thread-safe queue.
      #   3. Settle's drain loop calls `deliver_event_source_events`, which polls the queue and hands the batch to
      #      `deliverEventSourceEvents` for dispatch.
      # rusty_racer VMs are single-threaded; only the main thread ever enters the VM. Background threads only touch the
      # Queue and the engine's plan, which is theirs alone. `reset!` and a window's disposal cancel every open reader
      # (`reset_event_sources`: `EventSourceCancelled` raised into its thread) — the new VM gets a fresh handle space.
      # (…`request` the source's, described by name as a realm's every request to the host is: `rack_fetch_request`;
      # `worker` the WorkerSink of the worker that opens it — none for the window's)
      def event_source_open(request, worker = nil)
        request = request.to_h
        note_asked request
        queue   = worker || @event_source_queue
        # (…a worker's request of the worker's cookie site, which its thread knows)
        record  = Thread.current[:csim_worker_record]
        @event_source_lock.synchronize {
          id = (@event_source_seq += 1)
          if worker
            @event_source_workers[id] = worker.handle
          else
            @event_source_realms[id] = request['clientRealm'].to_i
          end
          # (…made with the session's cancellation deferred, which its reader lets in to its work alone)
          @event_source_threads[id] = Thread.handle_interrupt(EventSourceCancelled => :never) {
            Thread.new do
              Thread.current.report_on_exception = false
              Thread.current[:csim_worker_record] = record
              run_event_source_reader(id, request, queue)
            end
          }
          id
        }
      end

      def event_source_close(id)
        thread = @event_source_lock.synchronize {
          @event_source_workers.delete(id.to_i)
          @event_source_realms.delete(id.to_i)
          @event_source_threads.delete(id.to_i)
        }
        cancel_event_source_reader(thread)
        nil
      end

      # The session's own cancellation of an event stream's reader — `close()`, a navigation, a worker's end, `reset!` —
      # raised into its thread rather than killing it, so the in-process app call defers it alone (`app_call`), never
      # the app's own timeouts, and the reader lets go of the body and the socket it holds as it ends.
      EventSourceCancelled = Class.new(Exception)
      private_constant :EventSourceCancelled
      private def cancel_event_source_reader(thread)
        thread.raise(EventSourceCancelled) if thread&.alive?
      rescue ThreadError
        # (…it ended meanwhile)
      end

      # The sources of a worker that ended: each closed with it (HTML "worker event loop" teardown).
      private def event_source_drop_worker(handle)
        threads = @event_source_lock.synchronize {
          ids = @event_source_workers.select {|_id, h| h == handle }.keys
          ids.each {|id| @event_source_workers.delete(id) }
          ids.filter_map {|id| @event_source_threads.delete(id) }
        }
        threads.each {|t| cancel_event_source_reader(t) }
      end

      def event_source_poll
        drain_queue(@event_source_queue)
      end

      def event_source_pending? = !@event_source_queue.empty?
      # …and whether a connection's reader is still at work — connecting, or reading a stream that may yet bring events —
      # which the event-loop drain yields the GVL to as it does a WebSocket's (websocket_reader_active?).
      def event_source_reader_active? = !@event_source_threads.empty? && @event_source_lock.synchronize { @event_source_threads.any? {|_id, t| t.alive? } }

      # Drain any queued events into the VM. Cheap when no SSE
      # connection is active (no threads → no queue items → empty
      # return). Returns the number of events delivered so settle can
      # tell whether progress was made.
      def deliver_event_source_events
        return 0 if @event_source_threads.empty? && @event_source_queue.empty?
        events = event_source_poll
        return 0 if events.empty?
        catch_up_clocks
        # (…each a task of its own — see deliver_window_messages — of the realm whose source opened its connection, a
        # frame's still loading its document too: none of a realm gone since, nor of a connection closed since. Its realm
        # let go of with the last event its reader queues: its connection is over)
        # (…the realms a window's sources are of written and read on the main thread alone: no lock)
        events.each do |event|
          id    = event[:id]
          realm = (event[:type] == '__error' || event[:type] == '__reconnect' ? @event_source_realms.delete(id) : @event_source_realms[id]) or next
          @runtime.realm_call(realm, 'deliverEventSourceEvents', [event]) if realm.zero? || @runtime.frame_realm_present?(realm)
        end
        events.size
      end
      # The size of the body of a response that is no event stream: what the app gave whole, else what its fields say —
      # one that may never end is not read.
      private def refused_stream_size(headers, body)
        return body.to_ary.sum(&:bytesize) if body.respond_to?(:to_ary)

        Array(header_field(headers, 'content-length')).first.to_i
      end

      # Background-thread entry point: HTML "establish the connection" — the request fetched, and "process the event
      # source response": a network error, or a response other than a 200 of `text/event-stream`, fails the connection
      # (no reconnection); any other announces it, its messages of the origin of the URL it came from, and its body read
      # as it comes by HTML's "interpret an event stream" (the engine's, the page's too) — a parser kept from chunk to
      # chunk, so a record or a line a chunk ends in the middle of goes on in the next — and once it ends, the source
      # reconnects (`__reconnect`, with the last event ID string and reconnection time the stream left). (…a network error
      # reconnecting or failing it as the engine says: event_source_state.rs `response_for_ruby`)
      private def run_event_source_reader(id, request, queue)
        parser = body = nil
        # (…the session's cancellation let in to the work alone: the thread was made with it deferred, so the ensure that
        # lets go of what the reader holds runs with it deferred again — a cancel that comes then is never raised, and
        # the thread ends as its work did)
        Thread.handle_interrupt(EventSourceCancelled => :immediate) do
          Thread.current[:csim_event_stream_unreached] = false
          status, headers, body, url, redirected, timing = rack_fetch_request(request, nil, transport: method(:event_stream_transport), stream: true)
          content_type = body && header_field(headers, 'content-type')
          case Native.event_stream_response(body && status.to_i, content_type ? header_text(content_type) : '', Thread.current[:csim_event_stream_unreached] == true)
          when 'reconnect'
            queue << {id: id, type: '__reconnect', lastEventId: last_event_id(request), retry: nil}
            return
          when 'fail'
            queue << {
              id:      id,
              type:    '__error',
              message: body ? "HTTP #{status}" : 'network error',
              resp:    body && event_stream_facts(status, headers, url, redirected, timing),
              bytes:   body ? refused_stream_size(headers, body) : 0
            }
            return
          end
          queue << {id: id, type: '__open', url: url, resp: event_stream_facts(status, headers, url, redirected, timing)}
          bytes = 0
          # (…its stream of the last event ID string the source had: a reconnection's request says it — its body decoded of
          # its content codings as it comes)
          coding = header_field(headers, 'content-encoding')
          parser = Native.event_stream_open(last_event_id(request), coding ? header_text(coding) : '')
          begin
            body.each do |chunk|
              bytes += chunk.bytesize
              # (…bytes that fail to decode a network error, which ends it)
              events = Native.event_stream_feed(parser, chunk) or break
              events.each do |type, data, event_id|
                queue << {id: id, type: type, data: data, lastEventId: event_id, bytes: bytes}
              end
            end
          rescue IOError, SystemCallError, OpenSSL::SSL::SSLError
            # (…the connection cut off mid-stream: it ends as a stream read to its end does)
          end
          # HTML "reestablish the connection": the stream over, the source reconnects, asking with what it left.
          last_event_id, retry_ms = Native.event_stream_reconnection(parser)
          queue << {id: id, type: '__reconnect', lastEventId: last_event_id, retry: retry_ms, bytes: bytes}
        end
      rescue EventSourceCancelled
        # (…the session closed it: nothing to tell the page, which closed it itself or is gone)
      rescue StandardError => e
        queue << {id: id, type: '__error', message: "#{e.class}: #{e.message}"}
      ensure
        Native.event_stream_close(parser) if parser
        # (…the body let go however the stream ended — an app's, which may hold a thread or a connection of its own for
        # it; and the socket of the hop under way where it is a transport's)
        socket   = Thread.current[:csim_event_stream_socket]
        app_body = Thread.current[:csim_event_stream_app_body]
        begin
          close_rack_body(body)
          # (…the app's own, where a cancel came before its response reached the reader: framing it, it is the app's to
          # let go of still)
          app_body.close if body.nil? && app_body.respond_to?(:close)
          socket.close if socket && !socket.closed?
        rescue StandardError
          # (…closed already, the hop's socket by its body)
        end
        # (…and its connection's entry gone with it, where it is still this reader's: a reconnection opens another)
        @event_source_lock.synchronize do
          if @event_source_threads[id].equal?(Thread.current)
            @event_source_threads.delete(id)
            @event_source_workers.delete(id)
          end
        end
      end

      # …what its connection's entry in the page's timeline is made of besides the size of what came of its body, which
      # each event says as of then (`bytes`): the facts of its response (event-source.js `fileConnection`).
      private def event_stream_facts(status, headers, url, redirected, timing)
        wire = Native.response_wire(status.to_i, headers, '', url, redirected: redirected) or return nil
        Native.resource_timing_meta(wire.merge!('timing' => timing))
      end

      # How an event stream's request reaches its server (`rack_fetch`'s `transport`): a connection of its own, raw TCP /
      # TLS, speaking just enough HTTP/1.1 to send the hop's request as its env has it and to read the response's head —
      # its body read from the connection as it comes, a chunked one's chunks undone. Net::HTTP would be more natural,
      # but WebMock's `disable_net_connect!(allow_localhost: true)` routes it through an adapter that buffers a chunked
      # response until the body completes — which never happens on a long-lived event stream; a TCPSocket is below its
      # hook surface. :network_error where no response came.
      private def event_stream_transport(url, env)
        uri    = uri_for(url)
        socket = open_event_stream_socket(uri)
        # (…the hop's connection, which the reader closes however it ends: a redirect's goes with its body)
        Thread.current[:csim_event_stream_socket] = socket
        lines  = [
          "#{env['REQUEST_METHOD']} #{env_request_target(env)} HTTP/1.1",
          "Host: #{uri.port == uri.default_port ? uri.host : "#{uri.host}:#{uri.port}"}",
          *env_header_fields(env).map {|name, value| "#{name}: #{value}" }
        ]
        # (…each line its bytes: a header's value may be text or the bytes a cookie holds)
        socket.write(lines.map(&:b).join("\r\n") << "\r\n\r\n")
        socket.flush
        # (…an interim response — a 100, a 103 — read past: the final one follows it, RFC 9110 §15.2)
        loop do
          head = Native.http1_head(read_event_stream_head(socket)) or return :network_error
          status, headers, chunked = head
          next if status < 200

          chunks = Native::Http1Chunks.new if chunked
          return [status, headers, EventStreamBody.new(socket, chunks)]
        end
      rescue IOError, SystemCallError, SocketError, OpenSSL::SSL::SSLError
        # (…no response at all: the reader reconnects after it, as it does after a stream that ends)
        Thread.current[:csim_event_stream_unreached] = true
        :network_error
      end

      # A response head's bytes as the connection brings them, up to the blank line that ends it (http1.rs `head`).
      private def read_event_stream_head(socket)
        head = String.new(encoding: Encoding::BINARY)
        while (line = socket.gets)
          head << line.b
          break if line.strip.empty?
        end
        head
      end

      # An event stream's body as its connection brings it: each read as it comes, a chunked one's chunks undone
      # (`chunks`, http1.rs `Chunks`).
      EventStreamBody = Struct.new(:socket, :chunks) {
        def each
          loop do
            bytes = socket.readpartial(4096)
            bytes = chunks.feed(bytes) if chunks
            yield bytes unless bytes.empty?
            break if chunks&.done?
          end
        rescue EOFError
          # (…the stream's end)
        end

        def close
          socket.close unless socket.closed?
        end
      }

      # (…its host the name or address the URL gives — an IPv6 one without its brackets — given as long to answer as
      # Net::HTTP's every other request is)
      private def open_event_stream_socket(uri)
        tcp = TCPSocket.new(uri.hostname, uri.port, connect_timeout: 5)
        return tcp unless uri.is_a?(URI::HTTPS)

        begin
          # (…its certificate verified, and the host it is for, as every other request's is by Net::HTTP: a bare context
          # verifies nothing, and `hostname=` alone only names the host to the server — which an address is not named
          # to, RFC 6066 §3, so its certificate is checked against it after the handshake, as Net::HTTP does)
          context = OpenSSL::SSL::SSLContext.new
          context.set_params
          address = uri.host.start_with?('[') || uri.host.match?(/\A\d+\.\d+\.\d+\.\d+\z/)
          ssl     = OpenSSL::SSL::SSLSocket.new(tcp, context)
          ssl.sync_close = true
          ssl.hostname   = uri.hostname unless address
          ssl.connect
          ssl.post_connection_check(uri.hostname) if address
          ssl
        rescue StandardError
          tcp.close
          raise
        end
      end

      def reset_event_sources
        threads = @event_source_lock.synchronize {
          @event_source_workers.clear
          @event_source_realms.clear
          @event_source_threads.values.tap { @event_source_threads.clear }
        }
        # (…and given a moment, one for them all, to end — one in the middle of an app call ends once the app has
        # answered — so none is still in the app as the next test begins; however one ended is its own)
        threads.each {|t| cancel_event_source_reader(t) }
        deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + 1
        threads.each do |t|
          t.join([deadline - Process.clock_gettime(Process::CLOCK_MONOTONIC), 0].max)
        rescue Exception
          # (…a reader that died of something of its own: an Exception, past `rescue StandardError` — an app's stray
          # `Timeout::ExitException` — would end `reset!` with it)
        end
        @event_source_queue.clear
      end

      # ── WebSocket (RFC6455 over in-process rack.hijack) ────────────
      #
      # A real browser's WebSocket connects, upgrades, and stays open for
      # bidirectional framing. Action Cable (and any Rack WebSocket
      # middleware) handles the upgrade by HIJACKING the connection and
      # speaking frames over that socket — the same in-process `rack.hijack`
      # mechanism the long-poll path already uses, but bidirectional. So we:
      #   1. build the upgrade request as a Rack env (the server reads the
      #      handshake from the env, like websocket-driver's rack helper),
      #   2. hand the app a `Socket.pair` end via `rack.hijack` and call it,
      #   3. the app writes the 101 + frames to its end; we read/write ours.
      # The frame reader runs on a background thread (engine access stays on
      # the main thread — events drain into the VM at `settle`, like SSE).
      # The worker a WebSocket or an EventSource was opened in: its reader's events go to the worker's inbox as `kind`'s,
      # which the worker's own loop delivers into its isolate (`run_worker`) — the main thread's queues are the
      # window's alone — and a WebSocket's handshake comes from the worker's URL.
      WorkerSink = Struct.new(:handle, :inbox, :url, :kind) {
        def <<(event) = (inbox << {kind: kind, event: event})
      }
      private_constant :WorkerSink

      # (`request` what its opening handshake asks, as the engine describes it — fetch_request.rs `webSocketRequest` — and
      # fetched as every request is: its FetchPlan's one hop, whose response is the socket — `worker` the WorkerSink that
      # opens it, none for a window's)
      def ws_open(request, worker = nil)
        r        = request.to_h
        queue    = worker || @websocket_queue
        # (…its client known from the first: an event its failure queues is delivered to it)
        id       = @websocket_lock.synchronize {
          (@websocket_seq += 1).tap do |n|
            if worker
              @websocket_workers[n] = worker.handle
            else
              @websocket_realms[n] = r['clientRealm'].to_i
            end
          end
        }
        # The request's hop (fetch_plan.rs): its URL, its header list and what its cache mode adds to it (`no-store`'s
        # Pragma / Cache-Control), its cookies as its client's site for cookies judges them — a frame's by its
        # ancestors', a worker's by the site it was made with — its Origin (a `websocket` mode's wherever it goes, an
        # opaque client's `null`), its Fetch Metadata, and no Referer: its referrer is `no-referrer`. None for a URL no
        # request goes to.
        plan = fetch_plan(
          r['method'], r['url'].to_s, nil, r['headers'], r['redirect'], r['mode'],
          credentials: r['credentials'], referrer: r['referrer'], cache_mode: r['cache'], client_url: r['clientUrl'],
          client_origin: r['clientOrigin'], ancestors: r['ancestors'], dest: r['dest']
        )
        facts = plan && !plan.begin_hop && plan.request_facts
        # (…a request Fetch refuses a network error: the connection failed — WebSockets "establish a WebSocket
        # connection", its response a network error)
        # (…nor goes one to a host the app does not serve, unless the session allows the network: `dispatched`'s rule — a
        # connection of the app's own, its handshake the app's to answer, with the network allowed)
        unless facts && !network_refused?(facts[1])
          queue << {id: id, type: '__error', message: 'websocket handshake refused'}
          return id
        end

        target, cookie_context = facts[1], facts[5]
        csim_io, app_io = Socket.pair(:UNIX, :STREAM, 0)
        # …and what its opening handshake adds to it — the upgrade it asks for, under a key of its own — the engine's
        # (ws_handshake.rs), which judges the server's response by it.
        handshake = Native::WsHandshake.new(r['headers']&.[]('Sec-WebSocket-Protocol'))
        env = hop_env(facts, nil, r['dest'])
        apply_request_headers(env, handshake.request_fields)
        env['rack.hijack?']  = true
        taken = false
        env['rack.hijack']   = lambda {
          taken = true
          env['rack.hijack_io'] = app_io
        }
        # The app hijacks + writes the 101 (synchronously, or on its own event
        # loop thread — Action Cable handles the upgrade on a separate thread, so
        # `@app.call` may return before the handshake bytes appear; the reader
        # blocks until they do). Called on the opener's thread — the main thread's
        # for the window, a worker's own for its sockets, as its `fetch` calls the app.
        # (No handshake timeout: a server that never writes the 101 leaks the
        # reader+socket until its teardown — acceptable, real servers always respond.)
        begin
          status, _headers, body = hijacked_by_header(env, @app.call(env))
        rescue Exception => e # rubocop:disable Lint/RescueException
          @driver&.app_raised(e) if app_exception?(e)
          raise
        end
        # (…answered as any other request is, by a 404 where no such endpoint is mounted: no connection, and none to wait on)
        unless taken || status.to_i == -1
          body.close if body.respond_to?(:close)
          raise 'websocket handshake refused'
        end

        @websocket_lock.synchronize do
          @websocket_sockets[id]     = connection = WsEnd.new(csim_io, Mutex.new, false)
          @websocket_app_sockets[id] = app_io
          @websocket_threads[id]     = websocket_reader_thread(id, connection, handshake, queue, target, cookie_context)
        end
        id
      rescue StandardError => e
        # No socket was registered for cleanup yet — close both pair ends here so a failed upgrade (mis-routed URL, app
        # error) doesn't leak fds; its client's record goes as its `__error` is delivered.
        csim_io.close rescue nil
        app_io.close  rescue nil
        queue << {id: id, type: '__error', message: "#{e.class}: #{e.message}"}
        id
      end

      # `binary` is set by the JS side (it knows whether `send` was given a
      # string or an ArrayBuffer/view) → opcode 0x2 vs the text 0x1. Action
      # Cable is text-only (JSON).
      def ws_send(id, data, binary = false)
        connection = @websocket_lock.synchronize { @websocket_sockets[id.to_i] } or return
        connection.send_frame(binary ? 0x2 : 0x1, data)
        nil
      rescue StandardError
        nil
      end

      # (`hold`: the window's close holds the clock — a worker's, delivered by its own loop, does not)
      def ws_close(id, code = nil, reason = '', hold: true)
        connection = @websocket_lock.synchronize { @websocket_sockets[id.to_i] } or return
        # Send the close frame and let the close HANDSHAKE complete: the server
        # replies with its own close frame, which the reader thread surfaces as
        # the `__close` event (carrying the agreed code) before tearing the
        # socket down in its `ensure`. Force teardown is `reset_websockets`'s job.
        # A nil code sends a BODYLESS close frame — `ws.close()` with no argument
        # closes with no status, which the peer echoes and the reader reports as
        # code 1005 (NO_STATUS), not 1000.
        payload = code.nil? ? ''.b : [code.to_i].pack('n') + reason.to_s.b
        connection.send_close(payload) rescue nil
        # A close handshake is now in flight — hold the clock until the reader's `__close` lands
        # (bounded by the deadline in hold_for_ws_close if the peer never replies → EOF 1006).
        @ws_closing << id.to_i if hold
        nil
      end

      # Pending WS work = queued reader events OR an in-flight `ws.close()` whose `__close` hasn't
      # landed yet. Counting the latter keeps every advance path (settle, tick_real_time, and
      # crucially horizon_fast_forward_step, which would otherwise jump straight to a test's pending
      # timeout timer) from racing past the close handshake before hold_for_ws_close delivers it.
      def websocket_pending? = !@websocket_queue_head.nil? || !@websocket_queue.empty? || !@ws_closing.empty?

      # A live reader thread = an open WS connection whose server may still surface an echo / push /
      # close frame off-thread — pending async work the JS event-loop probe can't see. The event-loop
      # frame reports it as `async` so the WPT drain loop yields the GVL each frame (its
      # `pause 0.001 if async`), feeding the reader instead of spinning it into starvation — a
      # binary echo that only lands AFTER the idle-bail is exactly the flake this prevents. Zero-alloc
      # on the common no-WS path (the `empty?` short-circuit); a handful of threads otherwise.
      # (A dropped socket's reader, finishing a closing handshake nobody hears, is no work of the page's.)
      def websocket_reader_active? = !@websocket_threads.empty? && @websocket_lock.synchronize { @websocket_threads.any? {|id, t| @websocket_sockets.key?(id) && t.alive? } }

      # Any live cross-thread actor (a worker / service-worker thread, or a WebSocket
      # reader) — the only things that can revive an apparently-idle page from OUTSIDE
      # the JS event loop. The WPT runner's post-idle-bail grace window gates on this,
      # so the plain-DOM majority of files never pays the real-time wait.
      def cross_thread_actors? = @workers.any? {|_h, w| w[:thread]&.alive? } || websocket_reader_active? || event_source_reader_active?

      def deliver_websocket_events
        return 0 if @websocket_threads.empty? && @websocket_queue_head.nil? && @websocket_queue.empty?
        # The head slot (parked by hold_for_ws_close) is delivered ahead of the queue to preserve
        # reader order.
        events = [@websocket_queue_head].compact
        @websocket_queue_head = nil
        events.concat(drain_queue(@websocket_queue))
        return 0 if events.empty?
        catch_up_clocks
        # `__setcookie` is handled Ruby-side (store the handshake cookie in the jar) and NOT
        # forwarded to JS; the reader queues it before `__open`, so document.cookie sees it in onopen.
        js_events = events.reject do |e|
          if e[:type] == '__setcookie'
            store_set_cookies({'set-cookie' => e[:cookies]}, e[:url], e[:cookie_context])
            true
          end
        end
        # (…each a task of its own — see deliver_window_messages — of the realm whose document opened its socket: none of
        # a realm gone since)
        js_events.each do |event|
          realm = @websocket_lock.synchronize { @websocket_realms[event[:id]] }.to_i
          @runtime.realm_call(realm, 'deliverWebSocketEvents', [event]) if realm.zero? || @runtime.frame_realm_alive?(realm)
        end
        # A terminal event (`__close` / `__error`) completes its socket's close handshake — release the clock hold (a
        # server-INITIATED close's none: no ws_close held it).
        # …and its connection's records let go of: its reader is done with it (`run_websocket_reader` closed its end).
        ended = events.filter_map {|e| e[:id] if e[:type] == '__close' || e[:type] == '__error' }
        ended.each {|id| @ws_closing.delete(id) }
        forget_websockets(ended) unless ended.empty?
        events.size
      end

      def reset_websockets
        @websocket_lock.synchronize do
          @websocket_threads.each_value(&:kill)
          @websocket_threads.clear
          # Close BOTH pair ends: csim's read/write end and the app's hijack end
          # (the app may abandon its end without closing it — e.g. its connection
          # thread was just killed), so neither leaks across tests.
          @websocket_sockets.each_value     {|s| s.close rescue nil }
          @websocket_app_sockets.each_value {|s| s.close rescue nil }
          @websocket_sockets.clear
          @websocket_app_sockets.clear
          @websocket_workers.clear
          @websocket_realms.clear
        end
        forget_window_websocket_events
      end

      # The window's sockets, as its document goes (a navigation commits another): each made to disappear, and what
      # its readers had queued for the document gone with it.
      # The records of connections `ids` let go of — their sockets, the app's end, their reader threads, their clients —
      # once each ended.
      private def forget_websockets(ids)
        @websocket_lock.synchronize do
          ids.each do |id|
            @websocket_sockets.delete(id)
            # (…but the app's end, which is the app's to close: its server may not have read the last of csim's end yet
            # — a Close's echo, a failure's Close — and reads EOF after it, as the reader closed csim's end. Kept where the
            # app has not closed it yet, for `reset_websockets` to close what the app left open.)
            @websocket_app_sockets.delete(id) if @websocket_app_sockets[id]&.closed?
            @websocket_threads.delete(id)
            @websocket_workers.delete(id)
            @websocket_realms.delete(id)
          end
        end
      end

      private def drop_document_websockets
        kept = @runtime.window_realm_trees
        ws_drop_client(kept: kept)
        forget_window_websocket_events(kept)
      end

      # (…but those of the sockets of `kept` realms, the windows a navigation of the page leaves — whose close handshakes
      # in flight hold the clock still)
      private def forget_window_websocket_events(kept = [])
        events = kept.empty? ? [] : [@websocket_queue_head, *drain_queue(@websocket_queue)].compact
        @websocket_queue.clear
        @websocket_queue_head = nil
        kept_socket = ->(id) { kept.include?(@websocket_lock.synchronize { @websocket_realms[id] }) }
        events.each {|e| @websocket_queue << e if kept_socket.call(e[:id]) }
        @ws_closing.select! {|id| kept_socket.call(id) }
        @clock_holds.reset(ClockHolds::SOCKET_CLOSE) if @ws_closing.empty?
      end

      # The sockets of a client that went away — a worker that ended, or the window's document a navigation replaced:
      # each made to disappear (HTML "unloading document cleanup steps" / a worker's teardown), its closing handshake
      # started as Going Away. Its reader finishes the handshake — torn down here, the app's reply raced csim's
      # closing end — but unheard: the socket is no longer its client's (WsHeard). (`worker`: the handle; none for the
      # window's)
      # (…`kept` the realms whose documents a navigation of the page leaves: a window's `window.open` made, its frames')
      private def ws_drop_client(worker = nil, kept: [])
        @websocket_lock.synchronize do
          @websocket_sockets.keys.select {|id| @websocket_workers[id] == worker && !kept.include?(@websocket_realms[id]) }.each do |id|
            @websocket_workers.delete(id)
            @websocket_realms.delete(id)
            @websocket_sockets.delete(id).send_close([1001].pack('n')) rescue nil
          end
        end
      end

      # A reader's events, while its socket is its client's (`ws_drop_client`).
      WsHeard = Struct.new(:queue, :heard) do
        def <<(event) = (queue << event if heard.call)
      end
      private_constant :WsHeard

      # Background-thread frame reader: the server's answer to the opening handshake, which
      # the engine judges, then its frames as queue events until close / EOF.
      # (…its thread made here, not in `ws_open`, whose block would keep the handshake's request — its env, its plan —
      # alive as long as the connection is: garbage the collector marks again at every run)
      private def websocket_reader_thread(*args)
        Thread.new do
          Thread.current.report_on_exception = false
          run_websocket_reader(*args)
        end
      end

      private def run_websocket_reader(id, connection, handshake, client_queue, target, cookie_context)
        sock  = connection.io
        queue = WsHeard.new(client_queue, -> { @websocket_lock.synchronize { @websocket_sockets.key?(id) } })
        # (…the connection failed where the response establishes none: RFC 6455 §4.1 — no 101, no upgrade to the
        # protocol, another key's answer, an extension or a subprotocol the client did not ask for, or, Fetch's "obtain
        # a WebSocket connection", none of the subprotocols it did)
        protocol, cookies = handshake.response(ws_response_head(sock))
        unless cookies
          queue << {id: id, type: '__error', message: 'websocket handshake failed'}
          return
        end
        # Store any handshake-response cookies (the main thread does the store) BEFORE `open` fires,
        # so a document.cookie read in `onopen` sees them.
        queue << {id: id, type: '__setcookie', cookies: cookies, url: target, cookie_context: cookie_context} unless cookies.empty?
        # Carry the negotiated subprotocol — Action Cable's client closes the
        # connection in its `onopen` unless `webSocket.protocol` is one it knows
        # (`actioncable-v1-json`).
        queue << {id: id, type: '__open', protocol: protocol}
        # The server's frames as they come, read by the engine (ws_frame.rs): its messages, a Ping answered with a Pong
        # where it falls, its Close, or the connection failed for a frame the protocol forbids. A connection that ends
        # with no Close frame closes abnormally (1006).
        reader = Native::WsReader.new
        # (…read into one buffer, which the engine copies from: a fresh 64 KiB string per read is malloc pressure that
        # makes the GC mark every live thread's stack again and again while many connections open at once)
        buffer = String.new(capacity: 16_384)
        loop do
          bytes = begin
            sock.readpartial(16_384, buffer)
          rescue EOFError
            queue << {id: id, type: '__close', code: 1006, reason: ''}
            break
          end
          ended = reader.feed(bytes).any? {|kind, payload, code|
            case kind
            when Native::WsReader::TEXT
              queue << {id: id, type: 'message', data: payload}
              false
            # Binary frames cross to JS as raw bytes (a BINARY String marshals to a Uint8Array) tagged so the JS side
            # decodes them per `binaryType`.
            when Native::WsReader::BINARY
              queue << {id: id, type: 'message', binary: true, data: payload}
              false
            when Native::WsReader::PING
              connection.send_frame(0xA, payload)
              false
            # The server's Close answered with one echoing its code — none for none — where the client sent none first
            # (RFC 6455 §5.5.1; Chrome and Firefox echo the code and reason, measured 2026-11-26).
            when Native::WsReader::CLOSE
              connection.send_close(code ? [code].pack('n') + payload.b : ''.b) rescue nil
              queue << {id: id, type: '__close', code: code || 1005, reason: payload}
              true
            # RFC 6455 §7.1.7: "If _The WebSocket Connection is Established_ prior to the point where the endpoint is
            # required to _Fail the WebSocket Connection_, the endpoint SHOULD send a Close frame with an appropriate
            # status code (Section 7.4) before proceeding to _Close the WebSocket Connection_." — 1002, a protocol error,
            # and why (Chrome sends the same; Firefox none: measured 2026-11-26).
            else
              connection.send_close([code].pack('n') + payload.b) rescue nil
              queue << {id: id, type: '__error', message: 'protocol error'}
              true
            end
          }
          break if ended
        end
      rescue StandardError => e
        queue << {id: id, type: '__close', code: 1006, reason: e.message.to_s[0, 120]}
      ensure
        # Only the socket (a local) is closed here — the `@websocket_*` hashes are
        # its opener's and its teardown's, under `@websocket_lock`; a closed entry
        # just no-ops on the next access.
        connection.close
      end

      # The head of the server's response to the opening handshake, as it came: its status line and its header fields,
      # up to the blank line that ends them (or to the connection's end).
      private def ws_response_head(sock)
        head = +''
        while (line = sock.gets)
          break if line.chomp.empty?

          head << line
        end
        head
      end

      # csim's end of a WebSocket connection: its socket, the lock its writes take — the reader thread's Pong and Close
      # and the page's send and close() go through the one socket, and two threads must not interleave bytes into a
      # corrupt frame; the connection's own, so one connection's blocked write holds up no other — and whether a Close
      # frame has gone out on it (RFC 6455 §5.5.1: "the application MUST NOT send any more data frames after sending a
      # Close frame"). Its frames are the engine's (ws_frame.rs: masked, as every frame a client sends is).
      WsEnd = Struct.new(:io, :lock, :close_sent) {
        def send_frame(opcode, payload)
          frame = Native.ws_frame(opcode, payload.to_s.b)
          lock.synchronize { io.write(frame) unless close_sent }
        end

        # …a Close frame, the first alone: whichever of the page's close(), its document's going, the server's Close and
        # a failure comes first sends it — none once its reader has closed the socket.
        def send_close(payload)
          frame = Native.ws_frame(0x8, payload.to_s.b)
          lock.synchronize do
            next if close_sent || io.closed?

            self.close_sent = true
            io.write(frame)
          end
        end

        def close
          lock.synchronize { io.close unless io.closed? }
        rescue IOError
          # (…closed meanwhile)
        end
      }
      private_constant :WsEnd

      # ── Hijack-aware async XHR ─────────────────────────────────────
      #
      # Real browsers' long-poll keeps the request socket open across
      # the entire user-interactive session, so a server-side
      # `MessageBus.publish` (or any other middleware writing through
      # `rack.hijack`) lands on the open connection and the client
      # gets the response when the server is ready. Our default
      # `rackFetch` is purely sync — the middleware's hijack path
      # never engaged, so MessageBus's `subscribe(channel, -1)` +
      # `__status` reset chain dropped any publish that landed
      # between two scheduled polls.
      #
      # `rack_fetch_async` runs the Rack call with a `rack.hijack`
      # lambda installed. The lambda is invoked iff the middleware
      # actually hijacks; we detect that and spawn a background
      # thread to read from the pipe until the middleware closes its
      # end (a publish landed via `notify_clients`, or
      # `cleanup_timer` fired the empty-`[]` close after
      # `long_polling_interval`). Non-hijacking responses queue
      # immediately on the same thread — no thread spawn, no
      # backpressure beyond the existing sync `rackFetch` cost.
      #
      # The contract is generic: any middleware that follows the
      # Rack hijack protocol works, not just `message_bus`. A page's
      # `fetch()` and async XHRs route every request here (long-poll.js); sync XHRs
      # (`xhr.open(_, _, false)`, deprecated) stay on `rackFetch`
      # because the hijack contract can't satisfy a synchronous XHR
      # response anyway.
      # Returns a response hash or nil for a network error (immediate — middleware didn't
      # hijack) or a `{'handle' => N}` token (deferred — middleware
      # hijacked the connection and a background thread is reading
      # the pipe). The JS side checks the return shape to pick
      # between inline processing and waiting for
      # `deliverHijackedFetches`.
      # (…`request` described by name as a realm's every request to the host is: `rack_fetch_request`)
      def rack_fetch_async(request, body)
        request = request.to_h
        note_asked(request, body)
        # `rack_fetch` already handles redirects, cookie merge, the asset cache shortcut and download detection — an async
        # request stays on that single source of truth, its Rack call offered `rack.hijack` as a server (Puma) offers every
        # request: middleware that takes it holds the connection open until something publishes through it (a long poll),
        # and one that does not answers as it would anyway.
        # (…the pipe read from the moment the middleware takes it, so a write larger than the pipe holds never blocks it)
        id = (@hijack_fetch_seq += 1)
        hijacked = false
        env_extras = {
          'rack.hijack?' => true,
          HIJACK_UNDONE  => -> {
            hijacked = false
            rack_fetch_async_abort(id)
          },
          'rack.hijack'  => lambda {
            read_io, write_io = IO.pipe
            hijacked = true
            @hijack_fetch_threads[id] = Thread.new {
              Thread.current.report_on_exception = false
              run_hijacked_pipe_read(id, read_io, @hijack_fetch_queue, request['method'].to_s.casecmp?('HEAD'))
            }.tap {|reader| reader[:csim_long_poll_pipe] = read_io }
            write_io
          }
        }
        begin
          # (…a CORS request as an XHR's is, by its client — its server's sleeps counted, as a realm's fetch's are:
          # `realm_fetch_request`)
          resp = server_timed { rack_fetch_request(request, body, env_extras: env_extras, in_parts: true) }
          # (…nil, a network error, as `rack_fetch` answers one)
          return resp unless hijacked

          # (…of the hop that hijacked it — a redirect's target where one came first — whose URL the response is, and
          # stored in its cookie context)
          answered, redirected = Thread.current[:csim_fetch_target] || [resolve_against_current(request['url'].to_s).to_s, false]
          @hijack_fetch_contexts[id] = {url: answered, redirected: redirected, cookie_context: Thread.current[:csim_fetch_cookie_context], realm: request['clientRealm'].to_i}
          {'handle' => id}
        rescue Exception # rubocop:disable Lint/RescueException
          # (…raised by an app that had taken the connection: nobody is to answer it)
          rack_fetch_async_abort(id)
          raise
        ensure
          Thread.current[:csim_fetch_target]         = nil
          Thread.current[:csim_fetch_cookie_context] = nil
        end
      end

      def rack_fetch_async_abort(id)
        # (…its pipe closed here, so the app's next write fails: a reader stopped before it began closes nothing)
        if (reader = @hijack_fetch_threads.delete(id.to_i))
          reader.kill.join(1)
          reader[:csim_long_poll_pipe].close
        end
        @hijack_fetch_contexts.delete(id.to_i)
        nil
      end

      def hijack_fetch_pending? = hijack_fetch_held? || hijack_fetch_answered?
      # …a hijacked response read but not yet delivered, and a hijacked connection still open: a long poll held until
      # something to say comes, which may be never.
      def hijack_fetch_answered? = !@hijack_fetch_queue.empty?
      def hijack_fetch_held? = !@hijack_fetch_threads.empty?

      # Each hijacked response, as `rack_fetch` would have answered it — its Set-Cookie stored (by the request's cookie
      # context), its body shaped as any response's (response_wire.rs: text, or bytes beside it) — or a network error (nil)
      # where reading it failed: delivered to the realm whose XHR made it, a frame's included; none to a realm gone.
      def deliver_hijacked_fetches
        return 0 unless hijack_fetch_answered?
        raw = drain_queue(@hijack_fetch_queue)
        return 0 if raw.empty?
        catch_up_clocks
        by_realm = Hash.new {|h, k| h[k] = [] }
        raw.each do |r|
          context = @hijack_fetch_contexts.delete(r['handle']) or next
          response =
            unless r['error']
              store_set_cookies(r['headers'], context[:url], context[:cookie_context])
              # (…its body decoded of its content codings as any response's is — one that fails to, a network error)
              body = decode_content_encoding(r['body'].to_s, r['headers'])
              body && Native.response_wire(r['status'].to_i, r['headers'], body, context[:url], redirected: context[:redirected], status_text: r['status_text'], encoded: r['body'].to_s.bytesize)
            end
          by_realm[context[:realm]] << {'handle' => r['handle'], 'response' => response}
        end
        by_realm.each do |realm, responses|
          if realm.zero? then @runtime.call('deliverHijackedFetches', responses)
          elsif @runtime.frame_realm_alive?(realm) then @runtime.realm_call(realm, 'deliverHijackedFetches', responses)
          end
        end
        raw.size
      end

      # …the long polls of the window's document, as it goes: let go of, each connection closed on the app — but those of the
      # windows a navigation of the page leaves.
      private def drop_document_long_polls
        return if @hijack_fetch_contexts.empty?

        kept = @runtime.window_realm_trees
        @hijack_fetch_contexts.reject {|_, context| kept.include?(context[:realm]) }.each_key {|id| rack_fetch_async_abort(id) }
      end

      def reset_hijacked_fetches
        @hijack_fetch_threads.keys.each {|id| rack_fetch_async_abort(id) }
        @hijack_fetch_queue.clear
        @hijack_fetch_contexts.clear
      end

      # MessageBus's `long_polling_interval` defaults to 25 s — its
      # `cleanup_timer` fires after that interval, closing the
      # hijacked connection with an empty `[]` write. Pick a slightly
      # larger wall cap so the close reaches us before our pipe read
      # gives up. Other hijack-using middleware likely behaves
      # similarly; if any need much longer waits, this becomes a per-
      # request option.
      HIJACK_PIPE_MAX_WAIT_S = 30

      # (…`head_request` whether it answers a HEAD request, whose response has no body: http1.rs `framing`)
      private def run_hijacked_pipe_read(id, read_io, queue, head_request)
        buf      = String.new
        ended    = false
        response = nil
        deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + HIJACK_PIPE_MAX_WAIT_S
        loop do
          remaining = deadline - Process.clock_gettime(Process::CLOCK_MONOTONIC)
          break if remaining <= 0
          ready, = IO.select([read_io], nil, nil, remaining)
          break unless ready
          begin
            buf << read_io.read_nonblock(8192)
          rescue EOFError, Errno::EPIPE, Errno::ECONNRESET
            ended = true
            break
          rescue IO::WaitReadable
            next
          end
          # (…a response whole as what was written so far stands — a connection the middleware keeps open after it, as
          # HTTP/1.1's persistent ones are, answered then, not as it closes or is given up on)
          next if IO.select([read_io], nil, nil, 0)
          break if (response = Native.http1_response(buf, false, head_request))
        end
        # (…a connection that ended, or was given up on, before its response was whole is a network error, none made up
        # for it: http1.rs `whole_body`)
        response ||= Native.http1_response(buf, ended, head_request)
        error      = ended ? 'the connection closed before its response was whole' : "no whole response in #{HIJACK_PIPE_MAX_WAIT_S} s"
        queue << (response ? {'handle' => id, **response} : {'handle' => id, 'error' => error})
      rescue StandardError => e
        queue << {'handle' => id, 'error' => "#{e.class}: #{e.message}"}
      ensure
        @hijack_fetch_threads.delete(id)
        begin
          read_io.close unless read_io.closed?
        rescue StandardError
          # pipe already closed by the middleware; ignore.
        end
      end

      # ── Web Workers ────────────────────────────────────────────────
      #
      # `new Worker(url)` in JS lands in `worker_spawn`. The Ruby
      # thread it spawns owns a fresh V8 Context (true
      # isolate, separate microtask queue and timer table), evals the
      # worker script there, and runs an event loop draining timers,
      # microtasks, and the inbox queue from the main thread. Each
      # worker's `workerPostMessage` host fn closes over its
      # handle and routes outgoing messages onto a shared outbox the
      # main settle drains.
      # (…what it takes of the context that makes it — `realm_id`, `client_url`, `client_origin`, `policy`, `csp`, `csp_check`,
      # `creator_key`, `cluster_key`, `site`, `site_for_cookies`, `controller_handle`, `isolated`, `secure`, `origin` — that context's to
      # say: worker_creation.rs. A service worker's are its job's: its registration's site, its job's client's policy, and no
      # `origin`, the window's time now its own)
      # (…`credentials` the credentials mode its options name: a module worker's script and imports are fetched by it, and
      # a shared one's is the mode another connecting to it must be of; a classic one's script is `same-origin`'s)
      def worker_spawn(target, site:, creator_key:, policy:, shared: false, service: false, realm_id: 0, client_url: nil, client_origin: nil, cluster_key: nil, site_for_cookies: nil, controller_handle: 0,
                       script_type: nil, name: '', credentials: nil, isolated: false, secure: true, origin: nil, csp: nil, csp_check: nil,
                       sw_scope: nil, sw_registration: 0, update_via_cache: nil, sw_body: nil, sw_imports: nil, sw_policy: nil, sw_csp: nil, sw_reporting: nil)
        # A NEGATIVE realm_id is the worker-parent convention (a NESTED worker — `new
        # Worker` inside a worker isolate tags -(its own handle)): the spawn runs on the
        # PARENT WORKER's thread, so record the creator, route the child's messages back
        # through the parent's isolate, and die with it (worker_terminate cascade).
        parent_worker = realm_id.negative? ? -realm_id : nil
        # The handle counter is bumped from worker threads too (nested spawns) — lock it.
        handle = @worker_init_lock.synchronize { @worker_seq += 1 }
        # A worker script from a blob: URL in a DIFFERENT storage partition than this
        # context can't be created (cross-partition-worker-creation): the worker would
        # run in the creating context's partition, not the blob's. Deliver an error so
        # Worker/SharedWorker fires `onerror`, and spawn no thread. The handle is still
        # >0 so the JS registers the worker and the queued __error reaches it.
        if target.start_with?('blob:') && @driver.respond_to?(:cross_partition_blob?) && @driver.cross_partition_blob?(target, self, realm_id)
          return worker_fail(handle, 'Worker creation from a cross-partition blob URL is blocked', parent_worker)
        end
        inbox  = WorkerInbox.new(@worker_host, handle)
        outbox = @worker_host
        # This worker's controlling SW (a dedicated/shared worker is a CLIENT: scope match on
        # its script URL, or the creator's controller for an opaque blob:/data: script).
        # Computed once here on the registry-owning thread; run_worker installs it into the
        # isolate and the registry records it below.
        # A SharedWorker connects to the shared worker of its constructor URL and name in its storage key where one runs —
        # HTML "SharedWorker constructor" (worker_host.rs `shared_worker`) — no worker of its own spawned: its realm one
        # more of the worker's owners, its port posted to it as a connection (workers.js). One of another type or credentials
        # mode fails the constructor's worker: an `error` event, no connection (Chrome 156 and Firefox 159 alike); and so
        # does one whose secure context is not as the caller's (HTML, "If workerIsSecureContext is not callerIsSecureContext").
        if shared
          found = @worker_host.shared_worker(handle, target, name, creator_key, site, worker_type(script_type), credentials.to_s, secure, realm_id) do |h|
            !@worker_host.worker_alive?(h) || @worker_host.worker_stopping?(h)
          end
          return worker_fail(handle, 'The shared worker is of another type or credentials mode') if found == -1
          return worker_fail(handle, 'The shared worker is of a secure context where its caller is none, or the other way') if found == -2
          return found unless found == handle
        end
        # (…its script's request blocked by its creator's Content Security Policy — of any URL, a blob: or a data: one's too — a
        # network error: Fetch "main fetch" step 7. A service worker's its job asked of: `sw_update_fetch`)
        return worker_fail(handle, 'The worker is blocked by Content Security Policy', parent_worker) if !service && Native.csp_request_blocked(csp_check, target, shared ? 'sharedworker' : 'worker')
        # (…its controller a worker client's: sw_registry.rs `worker_client_controller_for_ruby`)
        ctrl = service ? 0 : Native.sw_worker_client_controller(@sw_partition, site, target, shared, controller_handle).to_i
        # A module worker's scripts are requested in the credentials mode its options give — its main script and its
        # imports alike — a classic worker's in `same-origin` (HTML "fetch a module worker script graph", "fetch a classic
        # worker script").
        credentials = script_type.to_s == 'module' && !credentials.to_s.empty? ? credentials.to_s : 'same-origin'
        # An HTTP(S) script is fetched on the worker's own thread, as HTML "run a worker" fetches it — in parallel, its creator
        # going on meanwhile — through the service worker whose scope it is in (`worker_script_fetch`): the request its
        # creator's, a same-origin GET of the worker's destination.
        # (…`policy` its creator's referrer policy, its policy container's, which its script's request and its module graph
        # are made under, and a blob: script's worker keeps as its own; a service worker's its job's client's, its own its
        # script resource's response's, `sw_policy`)
        script_fetch = ({client_url: client_url, client_origin: client_origin, referrer_policy: policy, csp: csp_check} if !service && http_url?(target))
        # Any other's bytes are at hand: a service worker's the ones its job fetched and byte-checked (`sw_body`:
        # sw_update_fetch) — exactly those, not a re-fetch that could hit the HTTP cache or a newer server response; its
        # import PROBE results ride along as its script resource map (`sw_imports`: importScripts consume them instead of
        # re-fetching — a 404 the byte-check saw stays a 404) — a blob: or data: URL's resolved on this thread, the
        # window's, whose isolate's blob registry it may be in (V8 isolates are thread-bound).
        body = if service
          sw_body
        elsif !script_fetch
          script, script_mime = local_worker_script(target, client_url)
          # (…none — a blob: URL revoked, a data: one that is none — a network error, which its `error` tells of)
          return worker_fail(handle, 'Worker script could not be loaded', parent_worker) unless script

          Native.csp_response_hashed(csp_check, target, shared ? 'sharedworker' : 'worker', '', script)
          # (…a module one of a JavaScript MIME type alone, as any module is: HTML "fetch a single module script")
          return worker_fail(handle, 'Worker script is not of a JavaScript MIME type', parent_worker) if script_type.to_s == 'module' && !js_mime_type?(script_mime)

          script
        end
        # Register the worker's record BEFORE its thread exists: its host functions (`worker_fns`) fire from the
        # worker thread as early as the script EVAL (a top-level skipWaiting(), the extended
        # counter) and write through its record — created after Thread.new, a fast worker could
        # look itself up before the registry insert and silently drop the write.
        # Its agent record is the engine's (worker_records.rs): what it is — `service` a SERVICE worker's, `realm` the
        # browsing context that created it (a dedicated worker belongs to it and is terminated when it is discarded:
        # terminate_realm_workers), its URL (its script's, after redirects, which a nested worker's script fetch is judged
        # against) — and its clock, which starts at the window's virtual time it was made at — `new Worker()`'s, else the
        # window's now — and is due then: a booting worker runs its script before the window steps past it.
        # Its time origin with it, what its `Date` reads as it is made: its creator's at that time — `new Worker()`'s, else
        # the page's now, its scripts' time among it, where it was held at least — and how far the agent's `Date` scale,
        # which every message's time is on, stands ahead of its maker's `Date` (agent_clock.rs `WorkerClock::anchor_shift`),
        # and the host's clock offset its maker's time origin holds (`travel_to`'s: agent_clock.rs `TimeOrigin`) — the
        # engine's (agent_clock.rs `workerOrigin`); a nested one's virtual time the window's.
        at, epoch, shift, travel = origin || @runtime.call('workerOrigin')
        at = at ? at.to_f : @runtime.clock
        kind   = if service then 'service' elsif shared then 'shared' else 'dedicated' end
        # The host's own record of it, its host I/O: its thread, its inbox, and its own runtime, published by its thread
        # once built, so the session boundary can stop the JS half without waiting for it (see `stop_worker_js`). The
        # lock is per worker rather than the shared counter mutex: the only two things that ever contend for it are that
        # stop and the worker's own dispose, and holding it across a native call must not block anything else in the
        # browser. And its window's engine host, which its agent record is in, where its thread waits in another window's
        # (`await_worker_reply`), and which its thread's requests ask what they carry (`worker_identity`).
        record = {handle: handle, host: @worker_host, thread: nil, inbox: inbox, rt: nil, rt_lock: Mutex.new}
        creator_client = @worker_host.client_id(realm_id)
        uvc            = service ? update_via_cache || Native.sw_update_via_cache(@sw_partition, site, sw_scope) : nil
        window_now     = @runtime.clock
        # Made at once or not at all: its records, its registry entry and its thread with no interrupt between them
        # (Timeout, Thread#raise), and on a raise among them none of it left — a record with no thread is a worker a window's
        # step waits a boot guard for, and one a SharedWorker connects to — nor the boot it was owed.
        made = owed = false
        begin
          Thread.handle_interrupt(Object => :never) do
            # Pending until the worker's initial script has run (see `WorkerHost::BOOTING`).
            @worker_host.owe(WorkerHost::BOOTING, 1)
            owed = true
            # (…the host's record before the engine's: a window's step, which ticks by its inbox what the engine counts due —
            # `run_workers_due` — may come between them, a nested worker made on its parent's thread)
            workers_store(handle, record)
            # (…none where the worker making it was dropped meanwhile, on the window's thread: it would be no one's to
            # terminate — and, dropped with it from here on, none of it left, the client it is by then among it)
            next unless @worker_host.worker_new(handle, kind, parent_worker, parent_worker ? 0 : realm_id, target, at, window_now, epoch.to_f, shift.to_f, travel.to_f)

            # (…what its requests and its realm carry, as it was made: worker_records.rs `Identity`)
            @worker_host.worker_identity(handle, site, site_for_cookies, creator_key, cluster_key, @browsing_context_group.name, isolated, secure, [policy, csp, csp_check])
            # (…a service worker's policy container its script resource's response's, its creator's its job's client's)
            @worker_host.worker_script_policy(handle, sw_policy.to_s, sw_csp, sw_reporting) if service
            # …and the registry's worker, its script URL and TYPE what every realm's ServiceWorker of it reflects (an
            # update()/re-register from any realm parse-checks and respawns as its newest worker's type).
            # (…its bytes the first of its script resource map, which an update is byte-checked against: sw_registry.rs)
            Native.sw_worker_new(@sw_partition, handle, site, target, worker_type(script_type), body.to_s, sw_registration.to_i, @worker_host) if service
            # A dedicated / shared worker is a client of its ORIGIN — type 'worker' / 'sharedworker', frameType 'none' —
            # whether or not a service worker's scope covers its script; only the `controlled` flag turns on that scope
            # match, exactly as it does for a browsing context — a client before its thread runs a script that reads its
            # controller. A service worker is not itself a client of anything.
            sw_note_worker_client(handle, target, shared, ctrl) unless service
            next if @worker_host.worker_stopping?(handle)

            record[:thread] = Thread.new do
              Thread.current.report_on_exception = false
              @worker_host.worker_thread_started(handle)
              # (…its own thread the interruptible one it would have been made outside the mask above: the session boundary's
              # kill its last resort, `stop_worker_wait`)
              Thread.handle_interrupt(Object => :immediate) do
                run_worker(
                  handle, target, body, inbox, outbox,
                  # The record, not `@workers[handle]` looked up later: `terminate_realm_workers` and
                  # `reset_workers` remove entries WITHOUT waiting for the thread, and building the
                  # isolate takes long enough (a fresh context plus ~20 host-fn attaches) for a frame
                  # discarded in that window to leave the lookup empty. A worker whose record it never
                  # found could publish no runtime.
                  record:          record,
                  name:            name,
                  shared:          shared,
                  service:         service,
                  sw_scope:        sw_scope,
                  sw_registration: sw_registration.to_i,
                  controller:      ctrl,
                  script_fetch:    script_fetch,
                  # `new Worker(url, {type: 'module'})` — the observable module/classic split
                  # (importScripts is classic-only) rides into the isolate as a flag.
                  module_worker:   script_type.to_s == 'module',
                  credentials:     credentials,
                  # The creating context's client id — the worker MAIN-SCRIPT fetch's clientId
                  # (the PARENT WORKER's own client id for a nested spawn).
                  creator_client:  creator_client,
                  # The registration's updateViaCache mode — its job's, which commits only once this
                  # evaluation ran — a SERVICE worker's importScripts reads ('none' bypasses the HTTP cache).
                  sw_uvc:          uvc,
                  sw_imports_map:  sw_imports
                )
              end
            end
            made = true
          end
        ensure
          unless made
            # (…its host record, its agent record and identity, and a service worker's registry entry — the job it was made
            # for failed by its caller: `sw_fetch_job`)
            workers_drop(handle)
            @worker_host.worker_unmade(handle)
            unregister_client(@worker_host.worker_client_id(handle.to_i)) unless service
            sw_run(Native.sw_worker_unmade(@sw_partition, handle, nil)) if service
            @worker_host.release(WorkerHost::BOOTING, 1) if owed
          end
        end
        # (…its thread running before its maker's script goes on, building its isolate meanwhile — not only from that
        # script's next call of the host's, as late as the step's end, the lockstep then waiting out its whole boot: with
        # busy workers made in a row under load, the page's `Date` ended 40–50 ms off its virtual clock)
        @worker_host.await_thread_started(handle, WORKER_POLL_INTERVAL) if made
        handle
      end

      # The window's workers by handle — the host's records of them, their threads and inboxes — are written copy-on-write,
      # under the lock: a nested worker is made, and terminated, on its parent's thread while the window's iterates them —
      # which a write in place raises in, as the hash is iterated — and a reader keeps the registry it read.
      private def workers_store(handle, record) = @worker_init_lock.synchronize { @workers = @workers.merge(handle => record) }
      # …and one taken out, its agent record with it — what its thread reads after as asked to stop — the plain messages
      # posted to it it never answered and the requests parked on its activation kept on the host's record for its reap,
      # with what it was (`:owed_posts`, `:parked_fetches`, `:kind`), and the workers it made, which go with it (`:made`).
      private def workers_drop(handle)
        w = @worker_init_lock.synchronize do
          @workers[handle].tap {|r| @workers = @workers.except(handle) if r }
        end
        return nil unless w

        kind, posts, parked, made = @worker_host.worker_drop(handle)
        w.merge!(kind: kind, owed_posts: posts, parked_fetches: parked, made: Array(made))
      end

      # A worker's type, as its options give it: 'classic' where they give none.
      private def worker_type(script_type) = script_type.to_s.empty? ? 'classic' : script_type.to_s

      # Fail a worker that can't be created (blocked / unloadable script): queue an
      # error event so the JS Worker/SharedWorker fires `onerror`, spawn no thread,
      # and return the (still >0) handle so the JS registers the worker and the error
      # reaches it — in its parent worker's isolate for a nested one, which no record
      # of the worker's own names (deliver_worker_messages).
      private def worker_fail(handle, message, parent_worker = nil)
        @worker_host << {handle: handle, kind: '__error', message: message, parent_worker: parent_worker}
        handle
      end

      def worker_post_to_worker(handle, data)
        w = @workers[handle.to_i]
        # A worker whose thread died (script blocked / load raise → __error → onerror) keeps
        # its registry entry until an explicit terminate; a post to it must be a NO-OP (as in
        # real browsers) — counting it would strand `POSTED` forever.
        return Native.structured_drop(@session_partition, data.to_s) unless w && w[:thread]&.alive?
        kind = @worker_host.worker_kind(handle.to_i)
        # Counted globally (what settle reads) AND per worker, so a worker that dies still owing
        # replies can hand back exactly what it holds. A LISTEN-ONLY worker never answers at all,
        # so without the per-worker tally its share is only released by the reset that fires when
        # the LAST worker goes — which never happens while a service worker is registered.
        # (…a shared worker's every message a connection, which it answers through the port, never a reply of its own)
        unless kind == 'shared'
          @worker_host.owe(WorkerHost::POSTED, 1)
          @worker_host.worker_posted(handle.to_i)
        end
        ask_worker(handle.to_i, data.to_s)
      end
      # `message` on the inbox of worker `handle`, due now: taken at the time the window's clock reads, its next step waiting
      # on it (worker_records.rs `asked`), so what its handler sets going — a timer, a request of a service worker's —
      # starts from there, not from wherever the window has got to as the worker's thread comes to it.
      private def ask_worker(handle, message)
        w = @workers[handle] or return

        w[:inbox] << message
        @worker_host.worker_asked(handle)
      end

      # `ServiceWorker.postMessage` from a client window → deliver to the SW's `message` event with
      # `source` = the posting client. Counted as a message owed (released by the worker's
      # `swack`) so settle waits for the SW to process it and any client.postMessage reply.
      # (…the host's to deliver: `sw_host`)
      # (…`sender` the service worker posting it, 0 for a client: `swClientMessage`)
      def service_worker_post_message(handle, data, client_id = nil, client_url = nil, sender = 0)
        return sw_host.service_worker_post_message(handle, sw_host.restamped(data.to_s, self), client_id, client_url, sender) unless sw_host?

        w = @workers[handle.to_i]
        # (…none to a worker whose thread is gone, which would never dispatch it nor let its count go)
        return if !w || sw_redundant?(handle) || !sw_live?(handle)

        @worker_host.owe(WorkerHost::MESSAGE, 1)
        # A message the worker hasn't finished dispatching is a PENDING functional
        # event — it must hold a successor's activation exactly like an unsettled
        # waitUntil: the client posts 'wait' and calls update() in the same turn, so the
        # gate can run before the worker even popped it — counted by the registry, under
        # its lock against the worker thread's release (sw_registry.rs `hold`).
        Native.sw_hold(@sw_partition, handle.to_i, 'message', true)
        ask_worker(handle.to_i, {kind: 'sw_message', data: data.to_s, client: client_id, url: client_url, sender: sender.to_i})
      end

      # One main-script fetch event of a controlled worker dispatched to `sw_handle` — called on the SPAWNING worker's
      # own thread (run_worker), never the main thread: the spawn happens inside a JS host callback (`new Worker()`),
      # where a synchronous wait for an async respondWith deadlocks (the documented worker-interception lesson); a worker
      # thread parking for its reply is free. The reply bypasses the outbox→main-thread route entirely
      # (`WorkerHost#await_reply`, answered by sw_deliver_fetch_response), so delivery needs no main-thread drain;
      # sw_direct_reply still counts the park as a fetch owed so the main thread HOLDS THE VIRTUAL CLOCK over the round trip
      # (see its comment). The reply's JSON, or nil where no worker answered (treated as fall-through); validation and the
      # redirect chain live in worker_script_fetch.
      private def sw_script_fetch_event(sw_handle, url, client_handle, shared:, creator_client:, credentials:)
        sw_host.sw_soft_update_later(sw_handle)
        # The main-script request's CLIENT is the CREATING document (the page that called `new Worker` —
        # worker-interception "correct client Ids"); the worker's own id is what the request will CREATE (the wire's
        # resultingClientId, consumed for non-nav dispatches too).
        req = Native.sw_request(
          kind:                shared ? 'sharedworker' : 'worker',
          url:                 url.to_s,
          credentials:         credentials,
          client_id:           creator_client || @worker_host.worker_client_id(client_handle.to_i),
          resulting_client_id: @worker_host.worker_client_id(client_handle.to_i)
        )
        sw_worker_client_fetch(sw_handle, req, client_handle)
      end
      # …a worker client's request, `client_handle` this window's worker's: the host's to dispatch, the worker its
      # number for it (`sw_realm_key`, a worker's the negative of its handle).
      private def sw_worker_client_fetch(sw_handle, req_json, client_handle)
        sw_host.sw_direct_reply(sw_handle, req_json, sw_realm_key(-client_handle.to_i))
      end

      # A worker's MAIN SCRIPT fetch of `url` (HTTP(S)), on its own thread — `client_handle` its handle — hop by hop as the
      # engine has it (worker_script_fetch.rs `WorkerScriptFetch`): through `sw`, the service worker whose scope it is in,
      # each hop it answers with a redirect re-matched against the registrations and dispatched to that scope's worker
      # (HTTP-redirect fetch re-runs main fetch; worker-interception-redirect Case #3), until one lets a hop through — or
      # none is there to — when the network follows the rest of the chain, no service worker seeing it (Handle Fetch sets
      # the request's service-workers mode to 'none'; Cases #1/#2). Its request its creator's: a same-origin GET
      # of the worker's destination, `credentials` its mode, referred by `client_url` (its creator's URL), of
      # `client_origin` (its creator's, which an about:blank creator's URL does not say; 'null' for an opaque one — a
      # sandboxed frame's — which no script is same-origin with: a network error).
      #
      # Returns {body:, url:, controller:, policy:, csp:, reporting:, timing:, passed:, answered:} — `url` the FINAL RESPONSE URL, which becomes the worker's
      # self.location and the base its importScripts()/fetch() resolve against (a SW respondWith(fetch(elsewhere)) moves
      # it — Case #3's subdir); `controller` the SW that got the LAST fetch event, which controls the worker even where the
      # final URL left every scope, nil for none; `policy` the referrer policy its response sets ('' none), `csp` its CSP list,
      # `reporting` the endpoints it names for reports; `timing` the
      # facts of the response — the network's, a service worker's answer's — where its creator files a Resource Timing
      # entry of it (`WorkerScriptFetch#timed?`, `#answer_timing`) — nil where the final response is no script (an HTTP
      # error, a redirect it cannot follow, a MIME type other than JavaScript's: the worker fails to load), or :error where
      # the load is BLOCKED (a network error, a network-error respondWith, a response type same-origin mode forbids, a
      # cross-origin / non-http Location, a redirect loop) — it must fail the worker start, never fall back to the network.
      # (…`site` the top-level site of its storage key: its record's)
      def worker_script_fetch(url, client_handle, site:, client_url:, client_origin:, credentials:, referrer_policy:, csp:, shared: false, creator_client: nil)
        fetch  = Native::WorkerScriptFetch.new(url.to_s, client_origin.to_s.empty? ? url_origin(client_url).to_s : client_origin.to_s, shared, csp)
        passed = nil
        began  = virtual_clock
        loop do
          current = fetch.begin_hop or return :error
          offered = virtual_clock
          sw      = worker_hop_controller(current, site, client_handle) or break

          # (…the worker's answer judged by the engine: nil where it let the hop through, or gave none — the network's
          # then)
          step, body = fetch.worker_reply(sw, sw_script_fetch_event(sw, current, client_handle, shared:, creator_client:, credentials:))
          passed     = [offered - began, virtual_clock - began]
          next if step == 'follow'
          break unless step

          Native.csp_response_hashed(csp, url.to_s, shared ? 'sharedworker' : 'worker', '', body.to_s) unless step == 'fail'
          return worker_script_answer(step) { worker_script_facts(fetch, body, fetch.answer_timing, passed, answered: true) }
        end
        res = rack_fetch('GET', fetch.target, '', {}, 'follow', 'same-origin', credentials: credentials, client_url: client_url, client_origin: client_origin,
                                                                               referrer_policy: referrer_policy, csp: csp, dest: shared ? 'sharedworker' : 'worker',
                                                                               redirected_from: (url.to_s if fetch.redirected?), redirects: fetch.redirects)
        return :error unless resource_loaded?(res)

        bytes = (res['body_bytes'] || res['body']).to_s
        Native.csp_response_hashed(csp, url.to_s, shared ? 'sharedworker' : 'worker', '', bytes)
        headers = res['headers'] || {}
        policy  = Array(header_field(headers, 'referrer-policy')).join(',')
        fields  = %w[content-security-policy content-security-policy-report-only reporting-endpoints].map {|name| Array(header_field(headers, name)).map(&:to_s) }
        worker_script_answer(fetch.network(res['status'].to_i, res['url'].to_s, Array(header_field(headers, 'content-type')).join(', '), policy, *fields)) {
          worker_script_facts(fetch, bytes, (Native.resource_timing_meta(res) if fetch.timed?), passed)
        }
      end
      # (…`passed` when after its request was made its last hop was offered to a service worker, and that one answered or let
      # it go, as `sw_chain_answer` tells it; `answered` whether it is its answer)
      private def worker_script_facts(fetch, body, timing, passed, answered: false)
        {
          body:       body,
          url:        fetch.target,
          controller: fetch.controller,
          policy:     fetch.referrer_policy,
          csp:        fetch.csp,
          reporting:  fetch.reporting,
          timing:     timing,
          passed:     passed,
          answered:   answered
        }
      end

      # …the service worker whose scope a hop of it is in, nil for none: Handle Fetch's, one still activating waited for ("If
      # activeWorker's state is "activating", wait for activeWorker's state to become "activated"") — on this thread, the
      # event loop of the service workers' host (`sw_host`) going on meanwhile, which the activating worker's clock
      # follows: this one blocked, no worker the window's steps wait on (worker_records.rs `blocked`, as for a service
      # worker's answer: `await_worker_reply`), until the step that makes it activated lets it go on (`activation_out`,
      # `sw_worker_activated`) — and holds that window for it, its script fetched and run at the time the activation came, as
      # a browser's would be, before the window's timers past it. For as long as SW_ACTIVATION_HANG_GUARD of wall time,
      # while it is not asked to stop — no virtual-time or stall exit as a navigation's wait has (`sw_activation_awaited`),
      # which steps the host's loop itself and so knows when it cannot move: this thread steps nothing — then the next
      # worker's, or the network's. (No `sleep`, which SleepHook counts as the time of the server whose fetch this is
      # inside: `server_timed_sleeps`.)
      private def worker_hop_controller(url, site, handle)
        if (activating = sw_activating_controller_for(url, site))
          @worker_host.worker_awaits_activation(handle, activating.to_i)
          begin
            guard = Process.clock_gettime(Process::CLOCK_MONOTONIC) + SW_ACTIVATION_HANG_GUARD
            while sw_activating_controller_for(url, site) && !@worker_host.worker_stopping?(handle) && Process.clock_gettime(Process::CLOCK_MONOTONIC) < guard
              @worker_host.await_resumed(handle, WORKER_POLL_INTERVAL)
            end
          ensure
            @worker_host.worker_unblocked(handle)
          end
        end
        sw_controller_for_navigation(url, site)
      end
      # …what an answer that ended the fetch (`WorkerScriptFetch#worker_reply` / `#network`) gives the worker: its script
      # (the block's), none for a response that is no script, or :error for a network error.
      private def worker_script_answer(step)
        case step
        when 'script' then yield
        when 'fail'   then :error
        when 'not_ok' then nil
        end
      end

      # A controlled document's external classic `<script src>` fetched through its
      # controller (destination 'script'), SYNCHRONOUSLY on the calling (main)
      # thread — the parser blocks on a classic script per HTML, and the navigation
      # path already proved a host-callback block is safe while the worker thread
      # answers (the direct-reply queue needs no main-thread drain; this is what the
      # OLD reverted attempt predated). Returns nil to load from the network
      # (fallthrough at its first hop / dead worker), else the answer its consumer
      # takes (sw_request.rs `SwChain#take`): {'blocked' => true} for a networkError
      # respondWith, the response's facts with its bytes (`binary`) or its text for a
      # served one. An OPAQUE respondWith still EXECUTES (browsers run opaque classic
      # scripts) — its bytes ride the private render channel like the image path.
      # (…`follower` the window whose parser waits on it: `sw_direct_reply`)
      # (…`client` the page's realm as the network judges its requests, `[URL, origin, ancestors' origins, referrer source, CSP check]`:
      # fetch_request.rs `swRequestClient`)
      def sw_script_subresource_fetch(handle, url, client_id, referrer, destination = 'script', mode = 'no-cors', credentials = 'include', binary: false, integrity: '', referrer_policy: nil,
                                      client: nil, follower: self)
        unless sw_host?
          return sw_host.sw_script_subresource_fetch(
            handle,
            url,
            client_id,
            referrer,
            destination,
            mode,
            credentials,
            binary:          binary,
            integrity:       integrity,
            referrer_policy: referrer_policy,
            client:          client,
            follower:        self
          )
        end

        w = @workers[handle.to_i]
        return nil unless w && sw_live?(handle)
        # A worker still ACTIVATING can't be waited for here — this caller blocks the
        # main thread synchronously, and the activation may need main-thread JS to
        # settle (the same deadlock the async fetch path avoids by PARKING). Load
        # from the network instead, exactly what an uncontrolled load did before
        # interception existed; the async-parking treatment is the follow-up.
        return nil unless Native.sw_worker_activated(@sw_partition, handle.to_i)
        # As the engine planned the request (subresource_plan.rs `plan`): by the element's `crossorigin` for a potential-CORS
        # one (absent → no-cors+include, anonymous → cors+same-origin, use-credentials → cors+include), a font's and a CSS
        # module's cors+same-origin, a worker's module preload same-origin — its `integrity` the element's raw attribute,
        # verbatim (event.request.integrity reflects it even when unparseable), its referrer that the policy it is made
        # under sends (its element's `referrerpolicy`, else its policy container's).
        # Hop by hop (sw_request.rs `SwChain`, as a fetch()'s): a redirect the worker answers with followed, the worker's
        # again at its next hop; one it lets through the network's — the request as it was made at the first hop (nil:
        # the caller's own fetch), else the request at that hop, its response a redirected one.
        chain = Native::SwChain.new(
          kind:            'script',
          url:             url.to_s,
          mode:            mode.to_s,
          integrity:       integrity.to_s,
          destination:     destination.to_s,
          credentials:     credentials.to_s,
          client_id:       client_id.to_s,
          referrer_policy: referrer_policy.to_s,
          referrer_source: referrer.to_s,
          client:          client,
          binary:          binary
        )
        sw_chain_answer(chain, -> { follower.virtual_clock }, ->(request) { sw_hop_from_network(request, follower) }) {|wire|
          asked = follower.virtual_clock
          reply = sw_direct_reply(handle.to_i, wire, -handle.to_i, follower:)
          # (…the window on by what the worker's scripts took over it too, as over any answer waited for in place: sw-client.js
          # `interceptFetchSync` — an image's, a script's and a sheet's alike: Chrome 159, and Firefox 162's loads, 2026-12-28)
          follower.clock_at_least asked + time_taken(reply)
          reply
        }
      end

      # The answer of `chain` (`Native::SwChain`), each hop's reply the block's of its wire, which the engine judges and shapes
      # for its consumer (`SwChain#take`): the worker's, or — a hop past the first let through — `network`'s of the request at
      # it; nil where the worker let the first through. With what a Resource Timing entry tells of a chain of hops
      # (`'passed'`): how long after its request was made, on `clock`, the last was offered to the worker, and it answered or
      # let it go — and, for a worker of router rules, how they routed it (`'routed'`), of one let through at the first too:
      # `{'let_go' => true}` beside it, no answer.
      private def sw_chain_answer(chain, clock, network)
        began = offered = clock.call
        hops  = 0
        step  = chain.wire
        while step.is_a?(String)
          offered = clock.call
          hops   += 1
          step    = chain.take(yield(step))
        end
        left = clock.call
        unless step
          at   = chain.fallthrough or return (chain.routed && {'let_go' => true, 'routed' => chain.routed})
          step = chain.network(network.call(JSON.parse(at)))
        end
        step['passed'] = [offered - began, left - began] if hops > 1
        step['routed'] = chain.routed if chain.routed
        step
      end

      # …the network's response to the request at a hop the worker let through (`Native::SwChain#fallthrough`: the request
      # as the host takes one — its referrer, redirect-taint and Sec-Fetch-Site latch the chain's), as the host's fetch gives
      # it (nil, or a body cut short, a network error: `SwChain#network` judges): its server's sleeps counted, the time the
      # window `follower` waits on it (`server_time_waited`).
      private def sw_hop_from_network(request, follower)
        res, slept = server_timed_sleeps { rack_fetch_request(request, '') }
        follower.server_time_waited(slept)
        res
      end

      # A controlled worker's `importScripts(url)`, routed through its SW's fetch event —
      # same synchronous direct-reply shape as the main-script fetch (the CALLING worker's
      # thread parks; never the main thread) — hop by hop as a subresource's (`sw_script_subresource_fetch`).
      # Returns nil to fall through to the network at its first hop, else the answer the import takes
      # (sw_request.rs `SwChain#take`): {'blocked' => true} when the respondWith is a network error / a type the
      # request's mode forbids (importScripts then throws NetworkError), or the response's status, type, headers and
      # text, which the engine's MIME check and eval consume exactly as a network response's (worker_import.rs).
      def sw_import_script_fetch(sw_handle, url, client_handle)
        # (…a no-cors request, as HTML "fetch a classic worker-imported script" leaves it: an opaque answer runs, its errors
        # muted — its type handed on for that, its real status, MIME type and bytes riding the private render channel — a
        # SUBRESOURCE of the worker, the worker itself its client)
        sw_worker_chain(sw_handle, client_handle, kind: 'import', url: url.to_s) {|request| import_fetch(request) }
      end

      # …a worker's request through its controller `sw_handle`, hop by hop (`Native::SwChain`, `params` its request's):
      # the answer its consumer takes, or nil where the worker let its first hop through — a later one's the network's,
      # the request as it stands at it fetched by the block, `network`.
      # (…the worker `client_handle` the request's client, which it refers by where `params` names no other: worker_records.rs
      # `worker_request_client` — and checked by its Content Security Policy where no other's, `csp`, governs it)
      private def sw_worker_chain(sw_handle, client_handle, csp: @worker_host.worker_csp_check(client_handle.to_i), **params, &network)
        client = @worker_host.worker_request_client(client_handle.to_i) or return nil
        chain  = Native::SwChain.new({client_id: @worker_host.worker_client_id(client_handle.to_i), client: [*client, csp], referrer_source: client[3], **params})
        clock  = -> { @worker_host.worker_now(client_handle.to_i).to_f }
        sw_chain_answer(chain, clock, network) {|wire| sw_worker_client_fetch(sw_handle, wire, client_handle) }
      end

      NETWORK_ERROR_REPLY = '{"networkError":true}'
      TIMEOUT_REPLY       = '{"timeout":true}'

      # One synchronous fetch through a service worker, awaited on the CALLING thread — a worker's, or the window's
      # (`WorkerHost#await_reply` — sw_deliver_fetch_response hands the reply over before any outbox routing, so delivery
      # needs no main-thread drain): its reply as the wire carries it, JSON — a network error's where none came
      # (WORKER_ANSWER_GUARD), a timeout's where `timeout_ms` of the worker's time passed first (a sync XHR's `timeout`) —
      # or nil for a worker gone.
      # (…`realm` the client's as the host knows it: a worker's the negative of its handle; `follower` the window whose
      # thread waits, whose clock follows the awaited worker's: `window_follows_awaited_worker`)
      #
      # Counted as a fetch owed for the whole park: it IS a controlled fetch awaiting
      # a respondWith, so the main thread's clock hold (hold_for_sw_fetch) applies — the
      # virtual clock must not outrun this off-thread round trip, or a slow machine's
      # scheduling delay burns a test's virtual timeout while two worker threads trade
      # 50 ms poll slices (the CI-only worker-interception-redirect failures). Bump and
      # release are both here (the direct reply never rides the outbox, so the
      # deliver_worker_messages decrement can't double-count it), self-balancing under
      # `ensure`.
      def sw_direct_reply(sw_handle, req_json, realm, follower: self, timeout_ms: 0)
        w = @workers[sw_handle.to_i] or return nil
        fid   = @worker_host.await_direct
        epoch = @worker_host.owe(WorkerHost::FETCH, 1)
        w[:inbox] << {kind: 'fetch', req: req_json, fetch_id: fid, realm_id: realm}
        # (…asked by another worker, whose wait the window's event loop goes on beside: the asked one due now, to take it at
        # the window's time — set once it is in the inbox, so the tick that clears it comes behind it: worker_records.rs)
        @worker_host.worker_asked(sw_handle.to_i) unless Thread.current == @main_thread
        reply = await_worker_reply(fid, sw_handle.to_i, budget: WORKER_ANSWER_GUARD, follower:, timeout_ms:)
        # (…one given up on, a sync XHR's timeout among them, its fetch terminated)
        sw_fetch_abort(sw_handle, fid, realm, '') if reply.nil? || reply.equal?(TIMEOUT_REPLY)
        reply || NETWORK_ERROR_REPLY
      ensure
        if fid
          @worker_host.forget_reply(fid)
          sw_fetch_event_over(sw_handle.to_i, realm, fid)
          # (…none where the host let go of everything owed meanwhile, a reset's: what this released would be another's)
          @worker_host.release_from(WorkerHost::FETCH, 1, epoch)
        end
      end
      # The reply to `fetch_id` a thread waits for in place (`WorkerHost#await_direct`, `#await_navigation`), awaited for
      # WORKER_ROUND_TRIP_BUDGET with the GVL released, a poll interval at a time — nil where none came, or the wait was
      # let go of meanwhile (a session's reset).
      # (…where the window's thread waits here, its event loop stopped, no window step comes to move the awaited worker's
      # clock: it moves on real time meanwhile — its agent record's `awaited`, which its thread reads (worker_records.rs) — and the
      # window's clock follows it after (`window_follows_awaited_worker`). Where another worker's thread waits — a
      # dedicated worker's main script a service worker answers — the window's event loop goes on, and the awaited worker
      # with it, in the lockstep: nothing of the window's touched from that thread, whose isolate is not the page's; the
      # waiting worker, blocked, its timers unable to run, no worker the window's steps wait on (worker_records.rs
      # `blocked`), nor one the window's settle parks for: `worker_awaits_worker?`)
      # (…`budget` the wall seconds it waits; `follower` the window whose clock follows, with nothing delivered meanwhile —
      # a direct reply's caller is a script still running, a sync XHR's `send()`, which no task may run inside: what the
      # worker posted waits for that window's next step — or, none, this one, delivering at once: a navigation's)
      # The worker's time the wait took is its own — from when it took the request (`took`) to its answer — and what the
      # wait gives up on is judged by it: `timeout_ms` of it (a sync XHR's `timeout`, TIMEOUT_REPLY), ANSWER_VIRTUAL_MS of
      # it (worker_records.rs); and, a window waiting inside its script (`follower`), a worker that can do nothing more on
      # its own (`worker_stalled?`): what it waits for that window's, which cannot run — the deadlock, ended at once.
      # (…`stops_window` a wait that holds up its window's event loop, nothing of the window's able to run meanwhile — a
      # script's `follower`, a navigation's — so what the worker's time and a stall are said to do above go for it)
      # (…`worker` the awaited one's handle)
      private def await_worker_reply(fetch_id, worker = nil, budget: WORKER_ROUND_TRIP_BUDGET, follower: nil, timeout_ms: 0, stops_window: !follower.nil?)
        waiting = Thread.current[:csim_worker_record] unless Thread.current == @main_thread
        waiting[:host].worker_blocked(waiting[:handle], fetch_id) if waiting
        @worker_host.wait_begin(worker, fetch_id, stops_window, !waiting) if worker
        stalled   = 0
        timed_out = nil
        began     = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        deadline  = began + budget
        # (…the window's event loop stopped, the jobs the worker may be waiting on run here, a poll a short one while one is
        # under way, and what the worker scheduled reaches them: `step_sw_jobs_in_place`)
        in_place = stops_window && !waiting && Thread.current == @main_thread
        was_in_place = @sw_waiting_in_place
        @sw_waiting_in_place = true if in_place
        while (left = deadline - Process.clock_gettime(Process::CLOCK_MONOTONIC)).positive? && @worker_host.awaiting?(fetch_id)
          if in_place
            # (…the guard not spent on a job's fetch, on this thread: the worker can't be waited on while that waits on the app)
            stepping = Process.clock_gettime(Process::CLOCK_MONOTONIC)
            step_sw_jobs_in_place
            deadline += Process.clock_gettime(Process::CLOCK_MONOTONIC) - stepping
          end
          job_under_way = in_place && Native.sw_job_under_way(@sw_partition)
          reply = @worker_host.await_reply(fetch_id, [left, job_under_way ? WORKER_RESUME_POLL : WORKER_POLL_INTERVAL].min)
          # (…a worker waiting on the network — its own fetch, on its own thread — is no hang, however long that takes)
          deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + budget if worker && @worker_host.on_network?(worker)
          # (…the worker's time it took so far, to its answer where that is out)
          spent = worker && @worker_host.wait_spent(worker, fetch_id, !reply.nil?)
          # (…seen so twice running, a poll apart: its state read between its steps)
          stalled = spent && stops_window && !waiting && !job_under_way && worker_stalled?(worker) ? stalled + 1 : 0
          case Native.sw_answer_wait(!reply.nil?, worker ? @worker_host.worker_gone?(worker) : false, spent, timeout_ms.to_f, stalled)
          when 'answer' then return reply
          when 'timeout'
            timed_out = timeout_ms.to_f
            return TIMEOUT_REPLY
          when 'give up' then break
          end
        end
        # A wait that ran out on a hang, a handler spinning: its isolate ended, so no later request waits it out too — a dead
        # worker routes nothing (a user agent's own "the service worker is unresponsive": Chrome after 62 s, Firefox after
        # 60 s, measured). A wait a worker's thread makes leaves it to the window.
        hung = in_place && worker && @workers.key?(worker) && @worker_host.worker_kind(worker) == 'service' &&
               Native.sw_hung(left <= 0, @worker_host.worker_at_inbox?(worker), @worker_host.on_network?(worker))
        nil
      ensure
        if in_place
          @sw_waiting_in_place = was_in_place
          # (…a navigation's window, no script on its stack, told at once; a script's at its next step)
          tell_held_realms unless follower
        end
        waiting[:host].worker_unblocked(waiting[:handle]) if waiting
        moved, follow = worker ? @worker_host.wait_end(worker, fetch_id, timed_out, !waiting) : [0, nil]
        if waiting
          # (…a worker's script waiting inside a sync XHR: its clock on by the time the answer took, as a window's is —
          # its virtual clock by exactly that, its `Date` too, the real time the wait took none of its script time:
          # agent_clock.rs `agentWait`)
          waiting[:clock_moved_by]&.call(moved) if moved.positive?
        elsif follow
          window_follows_awaited_worker(follow, follower, moved)
        end
        # (…ended once the wait's time is taken off its record, which the termination drops)
        worker_terminate(worker) if hung
      end
      # …whether worker `handle` can answer nothing more of its own accord: waiting on its inbox, which is empty, with no
      # timer set, nor a socket or event stream it reads.
      private def worker_stalled?(handle)
        @worker_host.worker_stalled?(handle, worker_reading?(handle))
      end
      # …the time the awaited worker moved on while the window waited — a service worker's `respondWith` timer — passed
      # for the window too: its clock moved to the worker's, no task of its run; and what the worker posted meanwhile
      # delivered at once, each a task queued at that time — before the page's timers due after it, after those due
      # before it, which are overdue now and run first: in the order of their times (`worker_due_within`).
      # (…`follower` a window inside running script: its clock alone moved, by the time the worker spent on the request
      # (`moved`) — the worker's clock is its host window's, another window's for a pop-up, whose time is none of this one's
      # — what the worker posted delivered at its next step: after the timers overdue by then, which that step runs first,
      # HTML ordering no task sources against each other)
      # (…`at` where on the window's clock the worker stands, the last wait on it over: worker_records.rs `wait_end`)
      private def window_follows_awaited_worker(at, follower = nil, moved = 0)
        if follower
          follower.clock_moved_by(moved)
        elsif clock_at_least(at)
          deliver_worker_messages
        end
      end
      # This window's virtual clock, where it stands.
      def virtual_clock = @runtime.clock
      # …this window's clock moved on by `ms`, no task of its run.
      def clock_moved_by(ms) = ms.positive? && clock_at_least(@runtime.clock + ms)
      # …this window's clock moved to `at` where it stands before it, no task of its run: whether it moved.
      def clock_at_least(at)
        return false unless at > @runtime.clock

        @runtime.realm_direct_call(0, 'clockAtLeast', at)
        true
      end

      # A controlled client's fetch → the controlling SW's `fetch` event. Counted as a fetch
      # owed (released by the `fetch_response`) so settle waits for the SW's
      # respondWith. If the handle is dead, return false so the client falls back to the network.
      # (…the host's to dispatch, the realm by the session's number for it: `sw_realm_key`)
      def service_worker_controller_fetch(handle, req_json, fetch_id, realm_id = 0)
        return sw_host.service_worker_controller_fetch(handle, req_json, fetch_id, sw_realm_key(realm_id)) unless sw_host?

        w = @workers[handle.to_i]
        # (…none to a worker whose thread is gone, which would never answer: the network's)
        return false if !w || sw_redundant?(handle) || !sw_live?(handle)
        sw_soft_update_if_stale(handle)
        # (…`req_json` the request its event is made of, the engine's: sw_request.rs)
        req = req_json.to_s
        # Handle Fetch: "If activeWorker's state is activating, wait for it to become
        # activated" — a controlled client's fetch against a worker whose activate
        # waitUntil hasn't settled PARKS on the record (fetch-waits-for-activate; a client
        # can be controlled that early via clients.claim()). NOT counted pending yet: the
        # clock hold a pending fetch engages would starve the client timers the activation
        # itself is waiting on. Flushed — with the count — as it is activated
        # (flush_sw_deferred_fetches), or as a network fallthrough if the worker dies.
        # The engine's (worker_records.rs `fetch_parked`), under its lock: this runs on the calling client's thread (main
        # for a page, a worker thread for a controlled worker) and races the main thread's flush.
        return true if @worker_host.fetch_parked(handle.to_i, @sw_partition, req, fetch_id.to_i, realm_id.to_i)

        # (…a CONTROLLED WORKER's fetch reaches here on the WORKER's thread — host fns run on their caller — which the
        # count, an atomic, takes as the main thread's release does)
        @worker_host.owe(WorkerHost::FETCH, 1)
        # fetch ids are per-realm (so they collide across realms) — carry the ORIGINATING realm so
        # the response is delivered back to it, not the main realm (realm 0 = main/top window).
        # (…the event dispatched at the time it was fetched at, a timer its answer waits on due before the request's own
        # timeout: not as late as the window's clock had run on, a fast-forward to that timeout among it)
        ask_worker(handle.to_i, {kind: 'fetch', req:, fetch_id: fetch_id.to_i, realm_id: realm_id.to_i})
        true
      end

      # A controlled client's SYNCHRONOUS request — a sync XHR, a page's or a worker's — → the controlling SW's `fetch`
      # event, its answer awaited in place on the calling thread (`sw_direct_reply`): Handle Fetch is the request's whatever
      # its caller waits on. Its wire JSON, or nil for the network — a worker gone, or one still activating that the wait
      # for it gives up on (`sw_activated_in_place`).
      # (…`timeout_ms` the XHR's `timeout`, 0 for none: TIMEOUT_REPLY once that much of the worker's time passed)
      def service_worker_sync_fetch(handle, req_json, realm_id, timeout_ms = 0)
        sw_host.sw_dispatch_sync_fetch(handle, req_json, sw_realm_key(realm_id), self, timeout_ms.to_i)
      end
      # …the host's dispatch of it, `follower` the window whose script waits.
      def sw_dispatch_sync_fetch(handle, req_json, realm_key, follower, timeout_ms)
        w = @workers[handle.to_i]
        return nil if !w || sw_redundant?(handle) || !sw_live?(handle) || !sw_activated_in_place(handle, follower)

        sw_direct_reply(handle, req_json.to_s, realm_key.to_i, follower:, timeout_ms:)
      end
      # Handle Fetch: "If activeWorker's state is activating, wait for activeWorker's state to become activated" — waited
      # for in place here, where the caller's script waits too: until the worker has run its `activate` event out (its
      # 'activate' phase posted, worker_records.rs `activate_done` — the registry's state follows at the window's next step, which no task
      # of a script on the stack may wait for), as long as it is at work. A client its `clients.claim()` controls is
      # controlled while it is activating, and the claim and the phase reach the window in separate drains where the
      # worker's thread is slow — a step between them, and a sync XHR of the page's went to the network, its worker
      # bypassed. The worker's time runs on for it meanwhile, to its next timer at once (`answering`, as for an answer
      # awaited in place), and the window's clock follows by as much (`follower`). One whose `activate` waits on the window
      # is given up on — stalled (no message, no timer of its own), or ACTIVATION_IN_PLACE_MS of its time gone (one
      # polling the window with a timer, whose time then runs on in a few ms of real time) — the request the network's as
      # before: the window's thread may hold what it waits for.
      private def sw_activated_in_place(handle, follower = nil)
        return true if Native.sw_worker_activated(@sw_partition, handle.to_i)

        handle   = handle.to_i
        began    = @worker_host.activation_wait_begin(handle)
        activated = false
        begin
          deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + WORKER_ROUND_TRIP_BUDGET
          stalled  = 0
          loop do
            case @worker_host.activation_wait(handle, began, worker_reading?(handle))
            when 'activated', 'give up' then break
            when 'stalled' then break if (stalled += 1) >= 2
            else stalled = 0
            end
            break unless Process.clock_gettime(Process::CLOCK_MONOTONIC) < deadline

            Simulated.pause WORKER_RESUME_POLL
          end
        ensure
          activated, moved = @worker_host.activation_wait_end(handle, began)
          # (…the window whose script waits, its clock on by the worker's time the wait took — not a worker's thread's — given
          # up on or not, as a browser's page would have been held that long: left behind, the worker's next answer lifted
          # the page's clock by it, 1,315 ms after a request the network answered in 2)
          follower.clock_moved_by(moved) if follower && Thread.current == @main_thread
        end
        activated
      end

      # A controlled client's fetch the worker `handle` was asked aborted — its signal's, an XHR's, its document's — or the
      # streaming respondWith body it answers with cancelled (`response.body.cancel()`), for `reason`, the wire of its abort
      # reason ('' for none): the worker told behind the request itself, at the time it was aborted at, the abort its
      # request's signal's or its source stream's `cancel()` (workers.js `swFetchAborted`); its answer, a stream's
      # terminal frame, still releases the fetch.
      def sw_fetch_abort(handle, fetch_id, realm_id, reason)
        return sw_host.sw_fetch_abort(handle, fetch_id, sw_realm_key(realm_id), reason) unless sw_host?

        w = @workers[handle.to_i]
        return Native.structured_drop(@session_partition, reason.to_s) unless w
        return if @worker_host.parked_fetch_aborted(handle.to_i, fetch_id.to_i, realm_id.to_i, reason.to_s)

        ask_worker(handle.to_i, {kind: 'fetch_abort', fetch_id: fetch_id.to_i, realm_id: realm_id.to_i, data: reason.to_s})
      end

      # Run the NETWORK LEG of a race-network-and-fetch-handler route — called by the worker (its own thread) just before
      # dispatching the fetch event, the leg run synchronously right here; the winner is decided later by comparing the
      # time its server took (`WorkerHost#race_winner`) against the handler's measured dispatch time — deterministic under
      # any scheduler, where a first-delivery-wins thread race lost the "server faster" leg whenever a saturated runner
      # starved the leg thread past the handler's 200 ms busy-wait. Sequential-on-one-thread makes the race
      # scheduling-independent; simultaneity is restored at DECISION time: the leg's cost is its server's sleeps, counted
      # (`server_timed_sleeps`, as a script's fetch counts them: an app's `sleep`, a WPT handler's modeled `time.sleep`),
      # the handler's its real dispatch-to-respondWith span, and whichever is smaller wins (sw_deliver_fetch_response / the
      # fetch_stream hook / the parked nav loop all ask the same `race_winner`). For a NAVIGATION (negative id) the parked
      # nav thread decides as its reply comes in (its leg by realm 0). Direct-reply fids (worker main-script fetches) are
      # not raced.
      # The leg is Handle Fetch's "fetch given request": `request` the request itself as the network takes it
      # (fetch_request.rs `fetchRequest` of the worker's `event.request`) — its method, headers, credentials, mode,
      # referrer, and no body: only a GET is raced (sw_router.rs `route`) — and a response of no ok status wins no race:
      # the handler serves ("server faster, but not found" uses the handler's 200), unless it answers nothing, where that is
      # the response there is, asked for once. Its client the request's
      # (`client`: the page's URL, origin and ancestors, which its cookies and Fetch Metadata are judged by —
      # sw_request.rs), not the worker realm the request was described in; a navigation's none, whose verdicts it carries.
      # A navigation's redirect (its mode `manual`, Fetch hands it to the navigation) is no ok status: the handler's answer
      # is the one the navigation takes, as any.
      private def sw_race_network(fetch_id, realm_id, request, client)
        fid = fetch_id.to_i
        return if WorkerHost.direct?(fid)

        request = request.to_h
        if (client = client&.to_h)
          request = request.merge('clientUrl' => client['url'], 'clientOrigin' => client['origin'], 'ancestors' => client['ancestors'] || [])
        end
        r, slept = server_timed_sleeps {
          begin
            rack_fetch_request(request, '')
          rescue StandardError
            nil
          end
        }
        return unless r

        @worker_host.race_leg(fid.negative? ? 0 : realm_id.to_i, fid, Native.race_leg_wire(r), (200..299).cover?(r['status'].to_i), slept)
        nil
      end

      # `fetch(…, {keepalive: true})`: the request is dispatched EAGERLY on a detached
      # host thread at fetch() time, so it survives the death of the realm that issued
      # it (the whole point — an unload/pagehide handler's beacon must reach the server
      # after its iframe is removed; the WPT keepalive family stashes a token the NEXT
      # page polls for). Its answer is delivered to the issuing realm as it comes, if that realm is still there — a
      # window's by the window's drain (`deliver_keepalives`), a worker's by its inbox. Threads are NOT killed on
      # per-visit rebuild — surviving navigation is the contract — only at session
      # reset (reset_workers), when the Rack app itself goes away. The Fetch keepalive
      # quota — 64 KiB of in-flight request payload, each fetch group's: its client's document's (keepalive.rs) — is
      # enforced at start: -1 = over quota, the caller rejects with TypeError synchronously, like a browser.
      def keepalive_start(request, body)
        # The quota reserves the PAYLOAD size: a text body arrives as its UTF-8 String and
        # any other as its BINARY bytes, so either way that is the String's byte count.
        size = body.to_s.bytesize
        id   = nil
        # ONE critical section for reserve + spawn: a reset between them would
        # leave the spawned thread unregistered for the boundary drain.
        @keepalive_lock.synchronize do
          # (…its fetch group its client's: its document's realm, or a worker — whose realm id is its own isolate's — by its
          # handle, negated)
          group = (worker = Thread.current[:csim_worker_handle]) ? -worker.to_i : request.to_h['clientRealm'].to_i
          id    = Native.keepalive_reserve(@keepalive_session, group, size) or return -1

          spawn_app_request_thread do
            r = nil
            begin
              # (…its site for cookies the request's client's, its frame's ancestors named in it: nothing asked of a realm
              # off the main thread)
              r = begin
                rack_fetch_request(request, body.to_s)
              rescue StandardError
                nil
              end
            ensure
              # (…under `ensure`: an escaping non-StandardError (or a kill) must not strand the reservation for the
              # session, nor leave a live page's promise unanswered forever)
              keepalive_answered id, r
            end
          end
        end
        id
      end
      # …its answer come (`r`, rack_fetch's, nil a network error): a worker's into its inbox, a realm's for the window's
      # next drain — none of a request let go meanwhile (a reset's, a page's document gone). Its reservation is let go as its
      # client takes the answer, on its own event loop, not here on the request's thread: a script that begins two fetches
      # in one task finds the first one's bytes in flight still, however soon the app answered it.
      private def keepalive_answered(id, r)
        @keepalive_lock.synchronize do
          group = Native.keepalive_answered(id) or return
          if group.negative?
            ask_worker(-group, {kind: 'keepalive', id: id, response: r})
          else
            @keepalive_done << [id, group, r]
          end
        end
      end
      # …whether one is answered, or under way for a client still there to take its answer, which a settle waits for: the
      # page's document that made it, a frame's — loading or loaded — or a worker's.
      def keepalive_pending?
        !@keepalive_done.empty? || Native.keepalive_groups(@keepalive_session).any? {|group| keepalive_client_there?(group) }
      end
      private def keepalive_client_there?(group)
        return true if group.zero?

        group.positive? ? @runtime.frame_realm_present?(group) : @workers.key?(-group)
      end
      # …and the answers come, each to its realm on a task of its own (fetch.js `deliverKeepalive`) — one of a frame still
      # loading kept until its document is there to take it, one of a realm gone, or let go meanwhile, dropped: how many
      # delivered.
      def deliver_keepalives
        return 0 if @keepalive_done.empty?

        done = @keepalive_lock.synchronize { @keepalive_done.slice!(0..) }
        later, done = done.partition {|_, realm, _| !realm.zero? && !@runtime.frame_realm_alive?(realm) && @runtime.frame_realm_present?(realm) }
        @keepalive_lock.synchronize { @keepalive_done.unshift(*later) } unless later.empty?
        done.each do |id, realm, r|
          next unless Native.keepalive_release(id)

          @runtime.realm_call(realm, 'deliverKeepalive', id, r) if realm.zero? || @runtime.frame_realm_alive?(realm)
        end
        done.size
      end
      # …the page's document gone, and its frames with it: what they have under way answers no one, and nothing waits for
      # it — whatever numbers the next document's realms take.
      private def keepalive_document_gone
        @keepalive_lock.synchronize do
          Native.keepalive_retire_page @keepalive_session
          @keepalive_done.reject! {|_, realm, _| realm >= 0 }
        end
      end

      # A report of a page's or a worker's to be sent (reporting.js, `Content-Security-Policy`'s `report-uri`), which nothing
      # waits for (`ReportDelivery`): no settle, no find.
      def send_report(request, body) = @reports.push(request.to_h, body.to_s)
      def await_reports(timeout) = @reports.await(timeout)

      # A SW `fetch` event's respondWith result (or its fallthrough). A reply a thread waits for in place — a NAVIGATION
      # fetch's (negative id — see service_worker_navigation_fetch), a controlled worker's main script's (sw_direct_reply)
      # — is handed straight to it (`WorkerHost#answer`), off the general outbox, so it never interleaves with the
      # client-fetch / message reply protocol; one whose waiter already gave up is DROPPED — outboxing it would release a
      # fetch owed it never counted, eating another fetch's settle barrier. A client fetch (positive id) rides the outbox,
      # tagged with the originating realm.
      # A RACED client fetch resolves exactly once, HERE, at the handler's arrival (`WorkerHost#race_winner`): the
      # pre-fetched network leg wins when the time its server took undercuts the handler's measured dispatch span, or
      # the handler fell through — its wire replaces the handler's. The leg is consumed either way, so nothing lingers
      # and a later fetch reusing this per-VM id is safe. (A navigation's waiter decides its own, as its reply comes in.)
      # KNOWN LIMIT (deliberate): the decision happens at HANDLER-outcome time, so a respondWith promise that never
      # settles strands a won network leg until reset and the fetch hangs like a plain fetch-event route (real Chromium
      # resolves with the network response the moment it arrives). Every vendored handler answers promptly and the nav
      # path has a budget backstop; build a delivery-on-timeout (with a late-respondWith tombstone) only if a real
      # consumer hits this.
      # A worker's answer's wire JSON with the time it took in it, `took`.
      private def with_took(resp, took)
        return resp unless took.positive? && resp.start_with?('{')

        resp == '{}' ? %({"took":#{took}}) : %({"took":#{took},#{resp[1..]})
      end
      # …and that time, read back.
      private def time_taken(reply) = reply.to_s[/\A\{"took":([\d.e+-]+)/, 1].to_f
      # (…`spent` the time the worker spent on it from when it was due to take it, which the client's clock is on by from
      # its ask when the answer reaches it; `took` the time from its event's dispatch, which a client waiting in place is
      # on by: sw-client.js)
      private def sw_deliver_fetch_response(handle, fetch_id, resp, outbox, realm_id = 0, spent = 0.0, took = 0.0)
        fid = fetch_id.to_i
        sw_fetch_event_over(handle, realm_id.to_i, fid)
        if fid.negative? || WorkerHost.direct?(fid)
          # (…a worker waiting on it in place let go on, which a step of its window's waits for — whichever window's worker
          # it is; its answer out: the worker's time back on the window's, the window on with it — not run on past it while
          # the waiting thread wakes — the answer's time what its waiter counts to: worker_records.rs `answered_in_place`)
          # (…a direct fetch id the session's SW host's — which every service worker is spawned on and every in-place wait
          # asks (`sw_direct_reply`) — so unique across the windows)
          sw_browsers.each {|b| b.worker_answer_out(fid) }
          @worker_host.answered_in_place(handle.to_i, fid)
          # (…the time it took carried to the waiter: sw-client.js `interceptFetchSync`)
          @worker_host.answer(fid, with_took(resp, took))
          return
        end
        # (…the network's as long after its ask as its server took, no sooner than the handler was through)
        win, slept = @worker_host.race_winner(realm_id.to_i, fid, resp)
        resp = win if win
        took = [took, slept].max if win
        outbox << {handle: handle, kind: 'fetch_response', fetch_id: fetch_id, resp: resp, realm_id: realm_id, spent: spent, took: took}
      end

      # …a worker of this window's waiting in place on the answer to `fetch_id` let go on — or on service worker `sw`'s
      # activation.
      def worker_answer_out(fetch_id) = @worker_host.resume_awaiting(fetch_id)
      def worker_activation_out(sw) = @worker_host.activation_out(sw)

      # A fetch event the worker `handle` holds as it takes it, until it answers (its response's head, for a stream) or the
      # request gives up on it, by the registry (`fetch_event_for_ruby`): an event pending, which holds a successor at Try Activate and
      # the registration at Try Clear — a handler's own `unregister()` still answers its request — their wakeup where one waits.
      private def sw_fetch_event_begun(handle, realm, fid) = Native.sw_fetch_event(@sw_partition, handle, realm, fid, true)
      private def sw_fetch_event_over(handle, realm, fid)
        sw_job_event({try_activate: true}) if Native.sw_fetch_event(@sw_partition, handle.to_i, realm, fid, false)
      end

      # The registrations the session's map holds (sw_registry.rs), `[scope, registered, activating, serving, id, top-level
      # site]` in the order made — and the scope the worker `handle` serves or activates at.
      private def sw_regs = Native.sw_registrations(@sw_partition)
      # (…and whether there is any: none, and no navigation has a registration to match — what it asks before working
      # out the storage key it would match by, rule 3)
      private def sw_registered? = Native.sw_any(@sw_partition)

      # Whether the service worker `handle` is redundant, which Run Service Worker fails for: no message, port message or
      # fetch reaches it — a fetch goes to the network. Its isolate is ended only after the realms are told (sw_run,
      # try_clear_uninstalls), and a `statechange` listener of theirs can reach it in between.
      private def sw_redundant?(handle) = Native.sw_worker(@sw_partition, handle.to_i)&.[](2) == 'redundant'

      # Update Worker State: the worker `handle` in `state`, which every global's ServiceWorker of it takes, its
      # `statechange` fired (and, activated, a client it now controls has its `ready`) — where that is a change. Each a task of
      # its own event loop: a worker's queued as it is told — the block's task queued behind it — a realm's run here.
      # (…its registration's versions told first, as the registry's step has them — Service Workers "Update Registration
      # State" before "Update Worker State" — each environment's object taking them in a task of its own event loop, in the
      # order of the host's steps)
      private def sw_update_worker_state(handle, state)
        changed = Native.sw_set_worker_state(@sw_partition, handle.to_i, state.to_s)
        versions = changed && sw_registration_versions(handle)
        # (…each part whatever an earlier one raised: the state is the registry's already, and a worker never asked for its
        # activate event would leave its registration activating for good)
        each_regardless([
          lambda {
            next unless changed

            sw_tell_workers('swRegistrationVersions', *versions) if versions
            sw_tell_workers('swWorkerStateChanged', handle.to_i, state.to_s)
          },
          -> { yield if block_given? },
          lambda {
            next unless changed

            sw_tell_realms('swRegistrationVersions', *versions) if versions
            sw_tell_realms('swWorkerStateChanged', handle.to_i, state.to_s)
          }
        ], &:call)
      end
      # …`[registration, installing, waiting, active]` of worker `handle`'s registration, nil for none.
      private def sw_registration_versions(handle)
        registration = Native.sw_worker(@sw_partition, handle.to_i)&.last
        return nil unless registration&.positive?

        [registration, *sw_versions_now(registration)]
      end
      # …registration `id`'s versions `[installing, waiting, active]` as the registry has them now, and each one's state
      # after them (nil for none): what an object of it, or of a worker of it, a realm makes as it is told starts from.
      private def sw_versions_now(id)
        handles = Native.sw_versions(@sw_partition, id).to_a
        handles + handles.map {|h| h && Native.sw_worker(@sw_partition, h)&.[](2) }
      end

      # ── The Register, Update and Unregister jobs (Service Workers §8) ──
      # A client's register() and a registration's update() or unregister() schedule a job at its scope, which the
      # registry runs (sw_registry.rs `run_job`); the host fetches its script and spawns its worker.

      # The job of a client (`job`, sw_objects.rs `swJob`: a register()'s, Start Register's checks passed, or a registration's
      # update() or unregister()), scheduled — by the Browser that hosts the session's service workers, its client the
      # session's number for it (`sw_realm_key`): its number, an equivalent job's the one before it, or nil for an update() of
      # a registration with no worker. Asked on the thread of the global that asks — a worker's own, the registry behind its
      # lock — what it makes the host do on the main thread's (`sw_run_here`).
      def sw_schedule_job(job)
        return sw_host.sw_schedule_job(job.merge('realm' => sw_realm_key(job['realm']))) unless sw_host?

        id, cmds = Native.sw_schedule_job(
          @sw_partition,
          *job.values_at('kind', 'site', 'scope', 'scriptURL', 'updateViaCache', 'type', 'registration', 'realm', 'creatorKey', 'referrer', 'policy', 'csp')
        )
        sw_run_here(cmds) if id
        id
      end
      # What the registry makes the host do, on the main thread: at once there, from a worker's thread as a job event.
      private def sw_run_here(cmds)
        return sw_run(cmds) if Thread.current == @main_thread

        sw_job_event({cmds: cmds}) unless cmds.empty?
      end

      # …left on a worker's thread, the window's wait on its outbox woken (no message: the marker is dropped as it is drained),
      # a wait in place polling for it instead, its outbox to stand as it is.
      private def sw_job_event(event)
        @sw_job_events << event
        @worker_host << {kind: 'sw_job_event'} unless @sw_waiting_in_place
      end
      # What a worker's thread left of a job — the commands of one it scheduled, its worker's evaluation, a fetch event's end,
      # a hold let go that Try Clear and Try Activate wait on — taken, in order.
      private def run_sw_job_events
        drain_queue(@sw_job_events).each do |e|
          if e[:cmds] then sw_run(e[:cmds])
          elsif e[:try_activate]
            try_clear_uninstalls
            sw_try_activate
          # (…as late on the window's clock as its module graph's servers took, a task of the platform's then — at once
          # where the window waits in place for its worker, which runs no task)
          elsif e[:after].to_f.positive? && !@sw_waiting_in_place
            @runtime.call('swJobEvaluatedAfter', e[:handle], !!e[:ok], e[:msg].to_s, e[:after].to_f)
          else sw_job_evaluated(e[:handle], e[:ok], e[:msg])
          end
        end
      end
      # …and, a window waiting in place for a worker's answer that may be waiting on a job (`await_worker_reply`), the jobs
      # run there: a job's run is a task of the window's, which cannot run — and needs none of it, what it tells the window
      # told it after (`sw_tell_realms`). The task, where one is queued, then finds it run (sw_registry.rs `run_job`).
      private def step_sw_jobs_in_place
        run_sw_job_events
        Native.sw_queued_jobs(@sw_partition).each {|id| sw_run_job(id) }
      end

      # A non-subresource request's Handle Fetch, whatever it comes to — a fetch event, a router's source, no listener to
      # dispatch to — with the registration it matches: its Soft Update, once that has come to something ("If shouldSoftUpdate
      # is true, then in parallel run the Soft Update algorithm").
      def sw_soft_updating(url, site)
        yield
      ensure
        handle, = Native.sw_match_worker(@sw_partition, site.to_s, url.to_s, 'served')
        sw_soft_update_later(handle) if handle
      end
      # …a little after it, the page that navigation made under way, as SW's "the user agent may call this as often as it
      # likes" leaves open: a timer of its registration's active worker (workers.js `swSoftUpdateLater`), on the clock of a
      # window that may have gone on to another page by then — and of the worker that replaces that one before it is due.
      def sw_soft_update_later(handle)
        timer = Native.sw_soft_update_later(@sw_partition, handle.to_i) or return

        ask_worker(timer, {kind: 'sw_told', fn: 'swSoftUpdateLater', args: []})
      end
      # …a subresource request's, where the registration of the worker that answers it is stale.
      private def sw_soft_update_if_stale(handle)
        sw_run_here(Native.sw_soft_update_if_stale(@sw_partition, handle.to_i, cookie_now))
      end

      # …and run (`swRunJob`).
      def sw_run_job(id) = sw_run(Native.sw_run_job(@sw_partition, id.to_i))

      # …its script fetched and byte-checked (sw_update_fetch), and a changed one's worker spawned, the job
      # waiting for its evaluation (sw_job_evaluated).
      private def sw_fetch_job(id)
        scope, script_url, update_via_cache, script_type, creator_key, site, client_referrer, client_policy, client_csp = Native.sw_job(@sw_partition, id)
        return unless scope

        fetched = begin
          sw_update_fetch(Native::ServiceWorkerUpdate.new(@sw_partition, id, cookie_now), script_url, script_type, client_referrer, client_policy, client_csp)
        rescue Exception => e # rubocop:disable Lint/RescueException
          # (…a fetch that raised fetched nothing: the job fails as one the network failed does, its promises rejected and its
          # scope's queue let go, before the raise goes on — as a spawn that raised does, below — that raise, whatever
          # failing the job raises)
          begin
            sw_run(Native.sw_job_fetched(@sw_partition, id, 'raised', false, nil).last)
          ensure
            raise e
          end
        end
        registration, cmds = Native.sw_job_fetched(@sw_partition, id, fetched['error'], !!fetched['changed'], (cookie_now if fetched['checked']))
        sw_run(cmds)
        return unless registration

        handle = begin
          worker_spawn(
            script_url,
            service:          true,
            creator_key:      creator_key,
            site:             site,
            sw_scope:         scope,
            sw_registration:  registration,
            script_type:      script_type,
            update_via_cache: update_via_cache,
            sw_body:          fetched['body'],
            sw_imports:       fetched['imports'],
            sw_policy:        fetched['referrer_policy'],
            sw_csp:           fetched['csp'],
            sw_reporting:     fetched['reporting'],
            policy:           client_policy,
            csp_check:        client_csp
          ).to_i
        rescue Exception => e # rubocop:disable Lint/RescueException
          # (…a spawn that raised made no worker — none of it is left: `worker_spawn` — so the job fails as Run Service
          # Worker's failure does, its promise rejected and its scope's queue let go, before the raise goes on)
          begin
            sw_run(Native.sw_job_spawned(@sw_partition, id, nil))
          ensure
            raise e
          end
        end
        sw_run(Native.sw_job_spawned(@sw_partition, id, (handle if handle.positive?)))
      end

      # The client realm `key` is (by its session number) controlled by another worker now, the registry's (a claim, Activate's
      # replacement: sw_registry.rs) — Notify Controller Change: its `controllerchange`, a worker client's a task of its own
      # event loop.
      private def sw_controller_told(key)
        browser, realm = sw_window_realm(key)
        sw_with_realms { browser&.sw_controller_changed(realm) }
      end
      def sw_controller_changed(realm)
        return realm_told(realm, 'swControllerChanged') unless realm.negative?

        ask_worker(-realm, {kind: 'sw_told', fn: 'swControllerChanged', args: []})
      end

      # The job's worker `handle` evaluated its script, `ok` or not (`message`).
      # (…public: sw-client.js `swJobEvaluatedAfter`'s task takes it as late as its graph's servers took)
      def sw_job_evaluated(handle, ok, message) = sw_run(Native.sw_job_evaluated(@sw_partition, handle.to_i, !!ok, message.to_s))

      # ── A version's lifecycle (Service Workers §8 Install, Try Activate, Activate) ──
      # The registry takes each step (sw_registry.rs `step`) — the registration's versions moved, and
      # the worker's state, before any `statechange` (each realm runs its microtasks after each
      # broadcast, so a listener finds the registration as the step leaves it) — and answers what the
      # host is to do for it, in order (`sw_run`): tell the realms, end an isolate, have a worker fire
      # its activate event, queue the next step as a task of the platform's on the window's event
      # loop (sw-client.js swQueueStep, which calls sw_step back), so an observer sees every
      # state between. A step waiting on the worker's own phase is queued as that ends (sw_phase_ended); one
      # waiting at Try Activate is taken at once as that is tried again.

      # The worker `handle`'s lifecycle gone on with where it waits at Try Activate.
      private def sw_try_activate_worker(handle) = sw_run(Native.sw_try_activate(@sw_partition, handle.to_i))

      # …and its queued step taken.
      def sw_step(handle) = sw_run(Native.sw_step(@sw_partition, handle.to_i))

      # What a job's or a lifecycle's step has the host do (sw_registry.rs `Cmd`), in order — each a task's effect the
      # registry's state is committed for already, so a page a broadcast runs may take another step in between.
      # (…every one of them, and every part of one, whatever one raised — the next job's run queued, a job's promises settled,
      # a worker asked for its install event: one passed by would hold its scope's queue for good, every later job there
      # waiting on it — the first raise going on after)
      private def sw_run(cmds)
        each_regardless(cmds) do |kind, n, *args|
          case kind
          when 'state'         then sw_update_worker_state(n, *args)
          when 'terminate'     then worker_terminate(n)
          when 'update_found'
            each_regardless([
              -> { sw_tell_workers('swRegistrationUpdateFound', n) },
              -> { ask_worker(args[0], {kind: 'sw_install'}) },
              -> { sw_tell_realms('swRegistrationUpdateFound', n) }
            ], &:call)
          when 'activate'      then sw_update_worker_state(n, 'activating') { ask_worker(n, {kind: 'sw_activate'}) }
          when 'soft_update'   then sw_soft_update_later(n)
          when 'controller'    then sw_controller_told(n, *args)
          when 'queue_step'    then @runtime.call('swQueueStep', n)
          when 'continue'      then sw_run(Native.sw_continue(@sw_partition, n))
          when 'try_clear'     then try_clear_uninstalls
          when 'try_activate'  then sw_try_activate
          when 'activated'     then sw_worker_activated(n)
          when 'retry_navs'
            each_regardless([
              -> { sw_tell_realms('swRetryDeferredNavs') },
              -> { sw_with_realms { sw_browsers.each(&:sw_navigations_due!) } }
            ], &:call)
          when 'queue_job'     then @runtime.call('swQueueJob', n)
          when 'fetch'         then sw_fetch_job(n)
          # (…with its registration's versions as this step leaves them, which an object of it a realm makes as the promise
          # resolves starts from — the next version's later steps reaching it after, in order: `swRegistrationVersions`)
          when 'settled'       then sw_broadcast('swJobSettled', n, *args, *(args[0].to_i.positive? ? sw_versions_now(args[0].to_i) : []))
          end
        end
      end
      # Each of `items` taken by the block, whatever an earlier one raised: the first raise goes on once they all were.
      # (…but a signal, an exit or no memory goes on at once: what is left is not to be done after an interrupt)
      private def each_regardless(items)
        raised = nil
        items.each do |item|
          yield item
        rescue SignalException, SystemExit, NoMemoryError
          raise
        rescue Exception => e # rubocop:disable Lint/RescueException
          raised ||= e
        end
        raise raised if raised

        nil
      end

      # The still-activating worker whose registration — the one matched: a longer, already-active scope covering `url`
      # dispatches at once — covers `url`, which it handles fetches for, so a request to it waits for its activation; nil
      # for none, for one activated already, and for a dead one, which can't answer (the
      # engine's: sw_registry.rs `match_worker_for_ruby`, "activating").
      private def sw_activating_controller_for(url, site) = Native.sw_match_worker(@sw_partition, site.to_s, url.to_s, 'activating')&.first

      # …a step of the host's event loop for it: its workers' answers delivered; a worker at work — not parked on its
      # inbox, or with something in it — waited on (its outbox); a worker's timer come due waited on too, which it fires
      # as it next polls its inbox; else its clock moved to the next time anything of its is due — its page's timers, its
      # workers' (a worker's clock follows the window's) — at once, with no wall time per virtual one. The virtual ms it
      # advanced; nil where nothing of its is due nor at work: its workers parked, with no timer.
      def step_sw_activation
        taking_window_tasks do
          next 0 if deliver_worker_messages.positive?
          # (…a claim or a phase held for the window's step taken by one: `apply_controller_changes`)
          if controller_changes_held?
            @runtime.run_loop_step(0)
            next 0
          end

          worker = sw_next_timer_at&.-(@runtime.clock)
          if worker_drive_pending? || !sw_workers_parked? || worker&.<=(0)
            park_worker_reply(Process.clock_gettime(Process::CLOCK_MONOTONIC) + WORKER_POLL_INTERVAL)
            next 0
          end
          due = [@runtime.next_timer_delay_ms, worker].compact.select {|t| t >= 0 }.min
          next unless due

          step = due.ceil
          @runtime.run_loop_step(step)
          # (…a rendering update the page asked for, due "now", runs at the next rendering opportunity, which a step of no
          # time does not reach: a frame on)
          if step.zero? && @runtime.next_timer_delay_ms.zero?
            step = FRAME_STEP_MS
            @runtime.run_loop_step(step)
          end
          step
        end
      end
      # Whether every live service worker is parked on its inbox, nothing in it — its event loop with no task running —
      # and nothing reading for it off its thread: an EventSource's or a WebSocket's reader, which pushes what it reads
      # into that inbox (worker_records.rs `sw_parked`).
      private def sw_workers_parked? = @worker_host.sw_parked?(reading_workers)
      # …and every live worker of any kind.
      private def workers_parked? = @worker_host.workers_parked?(reading_workers)
      private def worker_reading?(handle) = reading_workers.include?(handle)
      # …the workers something reads for off their threads: a socket's or an event stream's reader, or a keepalive fetch's
      # request, whose answer the app gives on a thread of its own (`keepalive_start`) — each worker's fetch group its
      # handle, negated. (Read under the lock its answer is put in the worker's inbox under, so a worker is either still
      # read for or has the answer queued.)
      private def reading_workers
        sources = @event_source_lock.synchronize { @event_source_workers.filter_map {|id, h| h if @event_source_threads[id]&.alive? } }
        keepalives = @keepalive_lock.synchronize { Native.keepalive_groups(@keepalive_session) }.filter_map {|group| -group if group.negative? }
        sources | @websocket_lock.synchronize { @websocket_workers.values } | keepalives
      end
      private def sw_next_timer_at = @worker_host.sw_next_timer_at

      # One virtual time for the window's event loop and its workers' — service, dedicated, shared — the window's: a
      # worker's clock follows it (`worker_clock_step`), and a step of the window's that a worker's timer falls within
      # stops there (V8Runtime#run_loop_step, which goes on to the step's end) — `worker_due_within`, the ms from now to
      # it, a frame at least (FRAME_STEP_MS: a worker due sooner runs what is due by then in one go, a round trip a frame
      # at most — a deliberate gap, a service worker's 10 ms timer answering at 16, kept as steps any finer are more
      # worker round trips per virtual second: ruled 2026-12-21), nil for none (none at all for a window with no live
      # worker, the common case: one hash read) — the worker then running what is due (`run_workers_due`) and what it
      # posted delivered, before the window goes on. So a worker's `setInterval` posting to a page is heard at its own
      # times, between the page's timers, not in a burst a poll of real time later.
      # (…`waited` the real time the step's barriers took so far: a worker that keeps them waiting a round-trip budget in
      # all — one busy in a long call — cut for no more, the step going on to its end, its tick taken as it comes)
      # Returns [the ms, the real time its own runs took of the step's budget].
      def worker_due_within(max_ms, waited = 0.0)
        return [nil, 0.0] if @workers.empty? || max_ms <= 0 || waited >= WORKER_ROUND_TRIP_BUDGET

        # (…what is due already — a timer the window moved past since the worker last ran, a request waiting, a worker an
        # answer let go on — run first, at the window's time now: what it runs may leave another due now, a request one
        # worker makes of another, a round of each at most WORKER_DUE_NOW_ROUNDS)
        # (…the rounds one wait, their deadlines from its start)
        # (…and what a worker posted since — one that caught up to the window's last step on its own, its timer due then
        # run on its idle poll — delivered first, at the window's time now: before the step goes past it to a timer of the
        # page's that its answer would have beaten, a request's timeout)
        deliver_worker_messages unless @worker_host.outbox_empty?
        start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        spent = 0.0
        WORKER_DUE_NOW_ROUNDS.times do
          break unless worker_resuming? || ((due_at = worker_next_timer_at) && due_at <= @runtime.clock)

          spent += run_workers_due(start)
        end
        at = worker_next_timer_at or return [nil, spent]
        due = [(at - @runtime.clock).ceil, FRAME_STEP_MS].max
        [(due if due < max_ms), spent]
      end
      # …each live worker with a timer due by the window's time now ticked — its due timers run on its thread — and
      # waited for, a bounded wait (WORKER_ROUND_TRIP_BUDGET), then what they posted delivered.
      # A worker inside a long call is waited for — its own `Date.now()` advances, so a spin ends — a round-trip budget
      # at most: one that leaves a tick unanswered that long (an endless loop) runs on its own from then, catching up to
      # the window's clock as it polls — the one way a worker loses the lockstep — until it has answered every tick it was sent
      # (worker_records.rs `lagging`). An answer that comes after the window stopped waiting is none to the next tick: each
      # counted (`ticks`).
      # What it returns is the real time the wait took of workers RUNNING their scripts — the step's round-trip budget
      # (`worker_due_within`'s `waited`) — a booting worker's none of it.
      # (…`start` when the wait began: a pass of several runs one wait — `worker_due_within`)
      # …those a task of a spin of the event loop asked something — "the end"'s wait on a deferred script (timers.js
      # `spinUntil`) — run to the window's time now, the clock the spin moved on to, as a step's caller runs them
      # (V8Runtime#run_loop_step).
      # (…and the session's service workers, where another window hosts them (`sw_host`): a fetch of this window's page they
      # answer is asked as this window's step stops at it, and answered before it goes on from there — not a step of this
      # window's clock later, as the host's own deliveries came to it)
      def spin_serve_workers = run_workers_due
      def run_workers_due(start = Process.clock_gettime(Process::CLOCK_MONOTONIC))
        return run_own_workers_due(start) if sw_host? || !sw_registered?

        sw_host.run_hosted_workers_due(start) + run_own_workers_due(start)
      end
      # …the host's run to its own time, its tasks taken as the deliveries of the asking window's take them
      # (`step_sw_work`): none while it is busy.
      def run_hosted_workers_due(start) = window_busy? || @ticking ? 0.0 : taking_window_tasks { run_own_workers_due(start) }
      private def run_own_workers_due(start)
        now = @runtime.clock
        # (…each counted and sent with no interrupt between — Timeout, Thread#raise: one counted and never sent, its worker
        # never answers)
        due = Thread.handle_interrupt(Object => :never) {
          @worker_host.lockstep_due(now).each {|h| @workers[h]&.dig(:inbox)&.push({kind: 'tick', to: now}) }
        }
        return 0.0 if due.empty? && !@worker_host.resuming?

        began   = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        booting = due.reject {|h| @worker_host.worker_ran_for(h) }
        # (…each answer waited for — one blocked meanwhile on another worker's answer, which the window's steps let it make,
        # waits on the window: not lagging — then a worker the ticks' work let go on (one waiting in place on a service
        # worker's answer the tick gave — `await_worker_reply`: a main script, a sync XHR — its `resuming`), until it waits
        # again, on its inbox or on another answer: what it does with the answer it does at the time the answer came, not
        # as late as the window has gone on by when its thread gets to it — worker_records.rs `lockstep_await`)
        @worker_host.lockstep_await(due, began - start)
        deliver_worker_messages
        finished = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        # (…from when the last of those due booting as it began ran its script — none of it where one still has not)
        running = booting.empty? ? began : booting.map {|h| (ran = @worker_host.worker_ran_for(h)) ? finished - ran : finished }.max
        finished - [running, began].max
      end
      WORKER_RESUME_POLL = 0.001
      WORKER_DUE_NOW_ROUNDS = 4
      # …whether a worker an answer let go on is still at work on it (worker_records.rs `resuming`).
      private def worker_resuming? = @worker_host.resuming?
      # …whether a worker of this window's waits in place on another worker's answer (`await_worker_reply`) — one the
      # window's steps bring, the answering worker's timers running at the window's time.
      private def worker_awaits_worker? = @worker_host.awaits_worker?
      # …and whether a settle waits on a reply a worker owes (`settle`): one is owed and not yet posted, and its worker may
      # post it without the window's time moving.
      private def worker_reply_awaited? = worker_reply_pending? && @worker_host.outbox_empty? && !worker_awaits_worker? && !workers_parked?
      # …the soonest time, on the window's clock, a live worker of this window's in the lockstep is due at (nil for none):
      # its next timer's — or now, where another worker asked it something it waits on in place that no tick of the
      # window's has followed yet (worker_records.rs `due_at`).
      private def worker_next_timer_at = @worker_host.lockstep_next_at(@runtime.clock)
      # …whether the window's clock has a timer to move on to: the page's, or one of a worker of its own, whose clock is the
      # window's — the timer of an `install` a service worker's `waitUntil` waits on, which a matcher's wait for what the
      # page does once it is activated moves on to as to a timer of the page's.
      private def timers_pending? = @timers_active || (!@workers.empty? && !worker_next_timer_at.nil?)

      # The navigations deferred on an activating worker, made again — each as a navigation intent of this window's, as
      # it next takes its tasks (`consume_sw_deferred_navigations`), where it is still its navigable's ongoing navigation
      # — once the registry says a worker activated or died (`retry_navs`): every window's, a worker being any window's.
      def sw_navigations_due!
        @sw_navigations_due.concat(@sw_deferred_navigations)
        @sw_deferred_navigations.clear
      end
      def consume_sw_deferred_navigations
        until @sw_navigations_due.empty?
          navigation, host = @sw_navigations_due.shift
          # (…none of a navigable gone since — a window closed, a frame removed — its navigation let go)
          gone = host.kind == :window ? !window_history(host.realm) : host.kind == :frame && !@runtime.frame_realm_alive?(host.realm)
          next navigation.close if gone

          navigation.resume
          navigate_with(navigation, host)
        end
      end

      # Release the subresource fetches Handle Fetch parked while `handle` was 'activating'
      # (or, for a worker that died without activating, fall them through to the network so
      # their clients' pending fetch entries settle). The pending counter is bumped only
      # here, at real dispatch — a parked fetch must not engage the main thread's clock
      # hold (hold_for_sw_fetch), whose wait would starve the very client timers the
      # activation is parked on.
      # (…the worker due now, as by any request: `service_worker_controller_fetch`)
      # (…`record` a reaped worker's, which holds what was parked on it as it left the registry: `workers_drop`)
      private def flush_sw_deferred_fetches(handle, record: nil, fallthrough: false)
        w    = record || @workers[handle.to_i]
        list = record ? record.delete(:parked_fetches) : @worker_host.fetches_unparked(handle.to_i)
        return if list.nil? || list.empty?

        alive = !fallthrough && sw_live?(handle)
        list.each do |req, fetch_id, realm_id, aborted|
          @worker_host.owe(WorkerHost::FETCH, 1)
          if alive && w
            ask_worker(handle.to_i, {kind: 'fetch', req:, fetch_id:, realm_id:})
            ask_worker(handle.to_i, {kind: 'fetch_abort', fetch_id:, realm_id:, data: aborted}) if aborted
          else
            Native.structured_drop(@session_partition, aborted) if aborted
            sw_deliver_fetch_response(handle.to_i, fetch_id, WorkerHost::FALLTHROUGH, @worker_host, realm_id)
          end
        end
      end

      # Re-run every frame navigation a realm parked on an activating registration
      # (the engine keeps the frames, frame_navigation.rs `takeSwDeferredFrames`; the retry rebuilds each frame through
      # the normal path, which re-consults the — now settled — registration state).
      private def retry_deferred_navigations = sw_run(Native.sw_retry_navs(@sw_partition))

      # ── The session's service workers, hosted by one window's Browser ──
      # A registration, its workers, its jobs and its clients are the session's — each of a storage key, not of a window
      # (sw_registry.rs keeps every one by its key, in the driver's partition) — so a service worker is ONE isolate
      # whichever window's script began it: hosted by the session's primary window's Browser (Driver#sw_host), which
      # lasts as long as the session, every other window's Browser asking it. What a worker answers reaches the window
      # it is for by the session's number for the realm it is for (`sw_realm_key`, a client's the registry's: the realm
      # it noted itself as), which names that window (Driver#browser_of_window) — dropped where the window is gone — and
      # what every realm is told every window's (`sw_tell_realms`).
      def sw_host = (@sw_host ||= (@driver.respond_to?(:sw_host) && @driver.sw_host) || self)
      private def sw_host? = sw_host.equal?(self)
      # The Browsers whose realms the session's service workers reach.
      private def sw_browsers = @driver.respond_to?(:window_browsers) ? @driver.window_browsers : [self]

      # The session's number for realm `realm` of this window (a negative one a worker client's, by its handle:
      # sw_registry.rs `realm_key`)…
      def sw_realm_key(realm) = Native.sw_realm_key(@window_number, realm.to_i)
      # …and `[browser, realm]` one names, nil where its window is gone.
      private def sw_window_realm(key)
        window, realm = Native.sw_realm_owner(key.to_i)
        browser = window == @window_number ? self : (@driver.browser_of_window(window) if @driver.respond_to?(:browser_of_window))
        [browser, realm] if browser
      end

      # This window's Browser closing: its clients forgotten — each no client any more, which may let a waiting worker
      # activate or an unregistered registration clear (Handle Service Worker Client Unload) — and the ports its
      # isolates held, a message to one held for its next holder.
      private def sw_window_gone
        sw_host.sw_clients_unloaded if Native.sw_forget_window(@sw_partition, @window_number)
        Native.port_forget_window(@session_partition, @window_number)
      end

      # A message's wire from window `from` — its own, or a worker's of it — with its time (workers.js `encodeMessage`'s
      # `a`, the last of it) moved onto this window's `Date`: each window's runs on a virtual clock of its own, which may
      # stand far from another's, so a time crosses by the distance between the two as their last steps and the moves of
      # their clocks since left them — the engine's (window_mail.rs `restamped`). A service worker's answer carries no time
      # at all, but the lengths of it (timers.rs `swAnswered`).
      def restamped(data, from)
        return data if from.nil? || from.equal?(self) || !data.is_a?(String)

        Native.message_restamped(data, from.clock_date, clock_date)
      end
      # This window's `Date` as its last step and the moves of its clock since left it, before any offset
      # (V8Runtime#clock_date).
      def clock_date = @runtime ? @runtime.clock_date : 0.0

      # Call a host fn in realm `realm` of this window (0: its page), where it is still alive — what the session's service
      # workers tell a client, from whichever window's step delivers it: the script it runs may change the document, which
      # a find of this window's then reads afresh (`invalidate_find_cache`), its own settle having run none of it.
      def realm_told(realm, fn, *args)
        invalidate_find_cache
        return @runtime.call(fn, *args) if realm.zero?

        @runtime.realm_call(realm, fn, *args) if @runtime.frame_realm_alive?(realm)
      end
      # …a realm's pending fetch answered (`fn` its response's or a stream frame's) — a worker client's (a negative
      # realm: the worker's handle) by its inbox, as `to_worker`, where it is one a worker client takes.
      # (…taken at the time it came, before a timer of its own the window's next step reaches: its request's timeout)
      def sw_fetch_answered(realm, fn, fetch_id, payload, to_worker)
        return ask_worker(-realm, to_worker.merge(fetch_id: fetch_id)) if realm.negative? && to_worker

        realm_told(realm, fn, fetch_id, *payload)
      end

      # Call a host fn in every realm of every window's (`broadcast_to_realms`): what changes the registration state
      # each holds objects of.
      private def sw_broadcast(fn, *args)
        sw_tell_workers(fn, *args)
        sw_tell_realms(fn, *args)
      end
      # (…another window's, a task of that window's event loop, behind what it was told before — a claim's `controllerchange`
      # among it; this one's at once, the step that tells it a task of its own already: sw-client.js `swToldLater`)
      private def sw_tell_realms(fn, *args)
        sw_with_realms do
          sw_browsers.each {|b| b.equal?(self) ? b.broadcast_to_realms(fn, *args) : b.broadcast_to_realms('swToldLater', fn, *args) }
        end
      end
      # …whatever tells a realm of them: at once, or, its window waiting in place, none of whose tasks can run, a script perhaps
      # on its stack, as that wait ends.
      private def sw_with_realms(&told)
        return told.call unless @sw_waiting_in_place

        @sw_realm_tells << told
      end
      private def tell_held_realms
        return if @sw_waiting_in_place || @sw_realm_tells.empty?

        tells = @sw_realm_tells
        @sw_realm_tells = []
        tells.each(&:call)
      end
      # …the session's workers, a task of each one's own event loop: every global's objects are the registry's alike, and a
      # worker's jobs settle as a window's do.
      private def sw_tell_workers(fn, *args) = sw_browsers.each {|b| b.workers_told(fn, args) }
      def workers_told(fn, args)
        # Snapshot: a live worker thread can insert into @workers (a nested spawn) mid-walk.
        @workers.to_a.each do |h, w|
          ask_worker(h, {kind: 'sw_told', fn: fn, args: args}) if w[:thread]&.alive?
        end
      end

      # Call a host fn in EVERY live browsing context of this window — the main realm and each frame/window realm.
      # Service-worker registration state is per-realm (each has its own registration objects), so
      # anything that changes it has to reach all of them (`sw_broadcast`).
      def broadcast_to_realms(fn, *args)
        # (…from whichever window's step tells it: `realm_told`)
        invalidate_find_cache
        @runtime.call(fn, *args) rescue nil
        @runtime.frame_realm_ids.each do |rid|
          @runtime.realm_call(rid, fn, *args) if @runtime.frame_realm_alive?(rid)
        rescue StandardError
          nil
        end
        nil
      end

      # Try Clear Registration for each registration unregistered (sw_registry.rs `try_clear`).
      private def try_clear_uninstalls = sw_run(Native.sw_try_clear(@sw_partition))

      # The requests of SW "Update", which `fetch` decides (service_worker.rs `ServiceWorkerUpdate`): the MAIN script, carrying
      # `Service-Worker: script` — servers gate SW scripts on it; imported scripts must NOT (service-worker-header) — of
      # destination "serviceworker", mode "same-origin", the job's client of the script's origin, which a registration's
      # scope and script are; and, where it comes back byte-identical, each imported script the newest worker noted — each
      # referred by the job's client (`client_referrer`, '' for a Soft Update's, of none) under the referrer policy of its
      # policy container, `client_policy`, a module worker's imports by its script (KNOWN LIMIT: by the module that imports
      # each, HTML's — the ones noted do not say which), in the credentials mode of its type. What they made of it,
      # `fetch.outcome`.
      private def sw_update_fetch(fetch, script_url, script_type, client_referrer, client_policy, client_csp)
        credentials = sw_script_credentials(script_type)
        # (…blocked by its client's Content Security Policy — `client_csp`, the check of its requests, nil for none — a
        # SecurityError, as WPT has it, `worker-src/service-none.https.sub.html`, and Chrome 159 and Firefox 162, where
        # Update makes any network error of its script a TypeError; what `register()` makes of its document's CSP is under
        # an open issue, w3c/ServiceWorker#755)
        return {'error' => 'blocked'} if Native.csp_request_blocked(client_csp, script_url.to_s, 'serviceworker')

        response = rack_fetch('GET', script_url.to_s, '', {'Service-Worker' => 'script'}, 'manual', 'same-origin', cache_mode: fetch.cache_mode, client_origin: url_origin(script_url.to_s).to_s,
                                                                                                                  referrer: client_referrer, referrer_policy: client_policy, credentials: credentials, dest: 'serviceworker')
        Native.csp_response_hashed(client_csp, script_url.to_s, 'serviceworker', '', response['body'].to_s) if resource_loaded?(response)
        fetch.script_response(response)
        referrer = script_type.to_s == 'module' ? script_url.to_s : client_referrer
        while (import = fetch.next_import)
          url, cache_mode, cors, dest = import
          fetch.import_response(rack_fetch('GET', url, '', {}, 'follow', cors, cache_mode: cache_mode, client_url: script_url.to_s, referrer: referrer, referrer_policy: client_policy, credentials: credentials, dest: dest))
        end
        fetch.outcome
      end
      # The credentials mode a service worker's scripts of type `script_type` are requested in: a module one's graph is
      # fetched in "omit" (Service Workers "Update": "fetch a module worker script graph given …, "omit""; Chrome alike).
      private def sw_script_credentials(script_type) = script_type.to_s == 'module' ? 'omit' : 'same-origin'

      # Whether a Content-Type is a JavaScript MIME type's ("fetch a classic worker script" requires one; a service worker
      # script with any other fails with a SecurityError) — the engine's (script.rs), the type extracted as Fetch does.
      private def js_mime_type?(content_type)
        Native.javascript_content(content_type.to_s)
      end

      # Whether service worker `handle`'s thread is there to answer.
      def sw_live?(handle) = Native.sw_worker_live(@sw_partition, handle.to_i)

      # Terminate every dedicated / shared worker a discarded browsing context created. A worker
      # is owned by its creating context: when that context goes away the worker is terminated,
      # so it must stop being a service-worker client too (worker_terminate unregisters it).
      # Without this a frame's worker outlives its frame — a leaked thread AND a leaked client.
      def terminate_realm_workers(realm_id)
        rid = realm_id.to_i
        return nil if rid.zero?

        discard_workers(@worker_host.workers_doomed([rid], false))
      end

      # …and every one the window's document — and its frames, and their workers — created, as a navigation replaces
      # it (HTML: a worker's owner set emptied). Only a service worker outlives its clients.
      # (…not those of the windows it opened, which outlive it: v8_runtime.rb `window_realm_trees`)
      private def terminate_document_workers
        discard_workers(@worker_host.workers_doomed(@runtime.window_realm_trees.to_a, true))
      end
      # …whether worker `handle` is a service worker.
      private def service_worker?(handle) = @worker_host.worker_kind(handle) == 'service'

      # (…`doomed` the engine's: those whose owners are gone — worker_host.rs `workers_doomed` — and their NESTED workers
      # with them)
      private def discard_workers(doomed)
        doomed.each do |handle|
          w = workers_drop(handle) or next
          discard_workers(w[:made])
          # Everything `worker_terminate` does EXCEPT waiting for the thread. That wait is two
          # blocking joins with a `Thread#kill` between them, and this runs on the frame-disposal
          # path — which a frame-heavy app takes on every navigation, so a join here is a
          # per-navigation stall on the main thread (rule 3). Asking the worker to stop is enough:
          # it breaks its own poll loop and the thread exits on its own.
          # The reap must still happen, and happen HERE: it releases the reply-pending counters the
          # worker still holds and resets them once the last worker is gone, without which
          # `polling?` stays true for the rest of the session.
          detach_worker(handle, w)
          # …and stop the JS half, which `detach_worker`'s inbox message cannot: a worker inside a
          # call reads no messages. This does NOT block — a mutex and one `terminate` — so it does
          # not reintroduce the per-navigation stall the joins were removed to avoid.
          stop_worker_js(w)
          # Racing the still-live thread is benign: a fallback reply it also answers is dropped
          # (the client's pending-fetch entry is one-shot), and the only real cost is that a blob
          # URL minted in the moment between the revoke and the thread noticing `:terminate` can
          # leak — far cheaper than stalling every navigation.
          reap_worker(handle, w)
        end
        nil
      end


      # A browsing context as a service-worker client, in the registry every service worker's Clients read and its own
      # `navigator.serviceWorker` asks its controller of (sw_registry.rs) — a client of its ORIGIN, not of one registration,
      # so `matchAll({includeUncontrolled: true})` sees it either way. Reported by the realm itself (js/src/sw-client.js) as
      # its document is created — `controller_handle` the worker HTML "create and initialize a Document object" gave it (0
      # none) — and again once it has loaded (nil: its controller kept), as only the realm knows its URL and frame type.
      # (…`site` the top-level site of its storage key: its top-level traversable's)
      def sw_note_client(realm_id, url, frame_type, controller_handle = nil, origin = nil, site: '')
        note_client(@worker_host.client_id(realm_id.to_i), realm_id.to_i, url, 'window', frame_type, controller_handle, origin, site)
      end

      # A dedicated / shared WORKER that a service worker controls is a client too — with no
      # visibilityState or focus (those are WindowClient's), `frameType` 'none', and its script
      # URL. Keyed by worker handle, which outlives nothing else and is unique per worker.
      # (…its origin its script URL's — a blob: worker's its creator's, the blob URL entry's environment's — none an opaque
      # one, which no service worker sees: worker_records.rs `worker_client_origin`)
      # (…`controller_handle` the worker that controls it, 0 none: its creator's, or the one its main script's fetch ended at)
      def sw_note_worker_client(handle, url, shared, controller_handle)
        origin = @worker_host.worker_client_origin(handle, url.to_s)
        note_client(@worker_host.worker_client_id(handle.to_i), -handle.to_i, url, shared ? 'sharedworker' : 'worker', 'none', controller_handle.to_i, origin, @worker_host.worker_partition(handle).to_s)
      end

      # (…`origin` the client's own — a window's its document's, which an about:blank one inherits — what a service worker
      # filters the clients it sees by; `realm` the realm it is, a worker client's the negative of its handle, which the
      # registry keeps by the session's number for it: what a worker's message to it is delivered by)
      private def note_client(client_id, realm, url, type, frame_type, controller_handle, origin, site)
        settled = Native.sw_note_client(@sw_partition, client_id.to_s, sw_realm_key(realm), site.to_s, url.to_s, type.to_s, frame_type.to_s, origin&.to_s, controller_handle&.to_i)
        # (…a navigation's reserved client execution ready now, its document committed: what `clients.get` of it waits on)
        sw_host.sw_client_settled(client_id) if settled
        # (…and, a window's, its window's focus chain as it stands: a new realm may be on it)
        focus_changed if type.to_s == 'window'
        nil
      end

      # Navigate a client's browsing context on behalf of `WindowClient.navigate()`, then answer the
      # worker waiting on it. The reply carries where the client ENDED UP:
      #   url   — the final URL, when the result is same-origin (the promise resolves with the client)
      #   ''    — the result is CROSS-ORIGIN, which the spec resolves with null rather than handing
      #           back a client this worker has no business seeing
      #   error — a context we can't navigate, a TypeError rejection
      # (…navigables.rs `client_navigation`: whether it is navigated at all)
      # Queued, not performed here: `deliver_worker_messages` runs inside the `@ticking` guard, and
      # navigating rebuilds a realm (a top-level one rebuilds the whole context). Doing that
      # mid-drain would pull the rug from under the rest of the batch — the sw_msgs / claims /
      # fetch_resps still to be delivered would address realms that no longer exist — and from any
      # node handle an in-flight find is holding. `drain_pending_navigation` is where every other
      # navigation intent lands, well clear of the V8 call we are inside.
      # (…queued in the registry for the window whose client it is — sw_registry.rs `queue_client_nav_for_ruby` — which
      # takes it as it steps, whichever window's poll steps it: `steps_pending?`, the host's deliveries
      # `deliver_sw_client_navs`)
      def consume_pending_sw_client_nav
        return unless sw_registered? && Native.sw_client_navs_queued(@sw_partition, @window_number)

        Native.sw_take_client_navs(@sw_partition, @window_number).each do |handle, client_id, url, nav_id|
          perform_sw_client_navigate(handle, client_id, url, nav_id)
        end
        nil
      end
      # …the ones queued for the session's other windows, taken by each as the host delivers what its workers did (its
      # settle's, its poll's, its step in the background): the worker that asked waits on it there, and another window's
      # event loop runs only as one is stepped.
      private def deliver_sw_client_navs
        return 0 unless sw_registered? && sw_host? && @driver.respond_to?(:several_windows?) && @driver.several_windows?

        background_windows.sum {|b| b.take_sw_client_navs }
      end
      # …how many windows took one: 1 this one, or 0 — none in the middle of its own tick, whose realm the navigation would
      # rebuild under it (the host stepped in the background by it: `step_background_windows`).
      def take_sw_client_navs
        return 0 if window_busy? || @ticking || (@sw_navigations_due.empty? && !(sw_registered? && Native.sw_client_navs_queued(@sw_partition, @window_number)))

        taking_window_tasks do
          consume_pending_sw_client_nav
          consume_sw_deferred_navigations
        end
        1
      end

      private def perform_sw_client_navigate(handle, client_id, url, nav_id)
        realm_id = @worker_host.client_realm(client_id.to_s)
        return sw_navigate_reply(handle, nav_id, '', '', 'the client is not a navigable browsing context') if realm_id.nil?

        verdict = @runtime.client_navigation(realm_id, url)
        return sw_navigate_reply(handle, nav_id, '', '', "cannot navigate a top-level client to #{url}") if verdict == 'refused'
        return sw_navigate_reply(handle, nav_id, '', '', nil) if verdict == 'blocked'

        landed_realm = navigate_client_realm(realm_id, url)
        return sw_navigate_reply(handle, nav_id, '', '', nil) if verdict == 'opaque'

        landed = client_realm_url(landed_realm)
        # A document of another origin than the worker's — an opaque one a sandbox makes too — is reported as "no client":
        # the spec resolves navigate() with null rather than handing back a client this worker has no business seeing
        # (sw_registry.rs `client_nav_visible_for_ruby`).
        origin = document_origin(landed_realm)
        return sw_navigate_reply(handle, nav_id, '', '', nil) unless Native.sw_client_nav_visible(@sw_partition, handle.to_i, origin == 'null' ? nil : origin)

        # The client id is realm-derived, so the rebuild MOVED it. Reply with the id of the context
        # as it is NOW — handing back the pre-navigation id would give the worker a client whose
        # postMessage is silently dropped and whose focus() would point the focus chain at a
        # discarded realm (see the sw_clientid_model note).
        sw_navigate_reply(handle, nav_id, landed, @worker_host.client_id(landed_realm.to_i), nil)
      rescue StandardError => e
        sw_navigate_reply(handle, nav_id, '', '', "navigation failed: #{e.message}")
      end

      def sw_navigate_reply(handle, nav_id, url, client_id, error)
        return sw_host.sw_navigate_reply(handle, nav_id, url, client_id, error) unless sw_host?

        ask_worker(handle.to_i, {kind: 'client_navigate_result', nav_id: nav_id.to_i, url: url.to_s, client: client_id.to_s, error: error.to_s})
        nil
      end

      private def client_realm_url(realm_id)
        (realm_id.to_i.zero? ? page_url : frame_realm_url(realm_id)).to_s
      end

      # Re-navigate the browsing context behind a client id — the main window or a frame realm — its request carrying
      # the transient activation its document has (no driver `visit`'s: no address bar began it) — and the realm of the
      # document it is at then, a navigation's another than it was at.
      private def navigate_client_realm(realm_id, url)
        # (…HTML "navigate": an entry of its own, but for the URL its document is at already)
        replace = replaces_entry?(nil, realm_id, url)
        if realm_id.zero?
          navigate url, referer: nil, initiator: nil, user_activated: source_activated?(0), history_handling: replace ? 'replace' : 'push'
          return 0
        end

        return navigate_window_realm(realm_id, 'location', [url, replace]) || realm_id if @runtime.window_key(realm_id)

        nav = @runtime.frame_realm_navigable(realm_id)
        navigate_frame_realm realm_id, url, handling: replace ? :replace : :push
        (navigable_realm(nav) unless nav.zero?) || realm_id
      end

      # Drop a client whose realm was disposed (frame navigated away / removed) so
      # matchAll stops returning a dead client. No-op for an unregistered realm.
      def sw_unregister_client(realm_id)
        unregister_client(@worker_host.client_id(realm_id.to_i))
        # Prune the disposed realm's adopted id AFTER the record removal consumed it
        # (WorkerHost#client_id resolves through it). Realm ids are never reused
        # (rusty's per-isolate counter is monotonic), so a stale pair is only growth —
        # but frame-realm churn is real (Discourse), so drop it eagerly.
        @worker_host.forget_client(realm_id.to_i)
        nil
      end

      # How far the host's clock (`Time.now`, which a test's `travel_to` moves) stands off the real one, read as `real_ms`
      # — the same read the document's time origin is taken from — in milliseconds: what a window's document's time origin
      # holds as the host boots it (agent_clock.rs `WindowClock#travel_taken`).
      def time_travel_offset_ms(real_ms) = @runtime.window_clock.travel_taken(host_clock_s(real_ms), real_ms)
      # …and what a document this isolate loads into a window the page opened holds: its opener's offset, where the host's
      # clock has not moved since (`WindowClock#travel_kept`).
      def window_travel_offset_ms
        real_ms = Process.clock_gettime(Process::CLOCK_REALTIME, :float_millisecond)
        @runtime.window_clock.travel_kept(host_clock_s(real_ms), real_ms)
      end
      # The clock a suite set for its pages (`pw_page.clock.install(time:)`, Driver::FakePlaywrightPage): `time` now, going
      # on at real time from here. A document loaded from now on, until the session's reset, takes its `Date` from it
      # instead of from the host's clock; the document loaded already keeps its own.
      def install_page_clock(time)
        @page_clock = [time.to_f * 1000, Process.clock_gettime(Process::CLOCK_REALTIME, :float_millisecond)]
      end
      # (…the time a document's `Date` begins at, read as the real clock reads `real_ms`, in seconds: the suite's clock for
      # its pages where it set one, else the host's)
      private def host_clock_s(real_ms) = @page_clock ? (@page_clock[0] + real_ms - @page_clock[1]) / 1000 : Time.now.to_f

      # A document loaded, its client reported: the reserved client its navigation made of it let go of where the report
      # made it none — a document of an opaque origin (a CSP-sandboxed one) is no client — `clients.get` of it then none.
      def sw_document_loaded(realm_id) = discard_reserved_client(@worker_host.client_id(realm_id.to_i))
      # A navigation's reserved client let go of, its navigation having made no document of it — none where its document
      # adopted it (`run_navigation`).
      private def discard_reserved_client(id)
        sw_host.sw_client_settled(id) if Native.sw_discard_reserved_client(@sw_partition, id)
      end
      # …and either way, every service worker of the session told: a `clients.get` of it each waits on settles
      # (workers.js `swClientSettled`) — to the client, or to none.
      # (…and what was posted to it meanwhile put back on the outbox, for the next delivery to route — its document's realm
      # alive by then, its queue taking it — or to drop, the client discarded)
      def sw_client_settled(id)
        @workers.each {|h, w| ask_worker(h, {kind: 'sw_client_settled', id: id.to_s}) if w[:thread]&.alive? && service_worker?(h) }
        @worker_host.outbox_release(id.to_s)
        nil
      end
      # A service worker's message to client `e[:client]`, to the realm the registry says it is — none for a gone one's.
      private def sw_client_message_route(e)
        browser, realm = (key = Native.sw_client_owner(@sw_partition, e[:client].to_s)) && sw_window_realm(key)
        return Native.structured_drop(@session_partition, e[:data].to_s) unless browser

        browser.sw_client_message_told(realm, browser.restamped(e[:data], self), e[:handle])
      end

      private def unregister_client(client_id)
        sw_host.sw_clients_unloaded if Native.sw_forget_client(@sw_partition, client_id.to_s)
        nil
      end
      # …clients gone (the host's to step its workers' lifecycles: `sw_host`). A departed client may have been the last
      # one USING an unregistered registration — cleared before anything activates (Handle Service Worker Client Unload:
      # Try Clear Registration, then Try Activate), so an unregistered registration's waiting worker goes redundant, not
      # active; and losing a controllee can be what finally lets a worker parked in `waiting` activate (the
      # non-skipWaiting half of "try activate").
      def sw_clients_unloaded
        try_clear_uninstalls
        sw_try_activate
        nil
      end

      # Try Activate again for every worker standing at it — cheap when none does, as on the ordinary client-churn
      # path (rule 3).
      private def sw_try_activate
        Native.sw_try_activate_waiting(@sw_partition).each {|h| sw_try_activate_worker(h) }
      end

      # Handle Service Worker Client Unload for the outgoing document and its frames, as a navigation replaces them:
      # each no longer a client — which may let a waiting worker activate, or an unregistered registration clear. (…not
      # the windows it opened, which outlive it: v8_runtime.rb `window_realm_trees`)
      private def sw_unload_document_clients
        [*(@runtime.frame_realm_ids - @runtime.window_realm_trees), 0].each {|rid| sw_unregister_client(rid) }
      end

      # The focus moved to another BROWSING CONTEXT (HTML "focused area of the top-level traversable" — the engine's:
      # navigables.rs `set_focused_realm`), which feeds `WindowClient.focused` — the registry's, which a service worker
      # reads (it can't query the browser): this window's focus chain (navigables.rs `focus_chain`), by the session's
      # numbers for its realms, the window with the system focus the driver's (Driver#switch_to_window).
      def focus_changed
        chain = @runtime.realm_direct_call(0, 'focusChain') || []
        Native.sw_set_focus(@sw_partition, @window_number, chain.map {|realm| sw_realm_key(realm) })
        nil
      end

      # One fresh reserved-client id (Service Workers "create a new environment settings
      # object" for a navigation, `FetchEvent.resultingClientId`): minted once per navigation
      # CHAIN, re-minted when a redirect hop crosses origins (a reserved client is origin-bound —
      # navigation-redirect tags 'a'→'x' across the hop), and ADOPTED by the committed document's
      # realm (`sw_adopt_client_id`) — a document no navigation fetched (an initial about:blank, a
      # blob: or an error document) one of its own. Its number the process's, unique across
      # sessions: an adopted id names one realm only. Every client id — a realm's, a worker's, a reserved one — is minted
      # by the engine, in this window's space (worker_host.rs `client_id`).
      def mint_resulting_client_id = @worker_host.reserved_client_id

      # The client id of a realm of this window's, a frame's that adopted none too (sw-client.js `clientId`).
      def client_id(realm_id) = @worker_host.client_id(realm_id.to_i)

      # The committed document's realm ADOPTS the navigation's reserved client id (the
      # reserved client BECOMES the document's client). A rebuild of the same frame re-adopts
      # under the new realm id, the page's next document under realm 0 again; the superseded
      # alias is dropped so a stale id resolves nothing.
      def sw_adopt_client_id(realm_id, client_id)
        cid = client_id.to_s
        return if cid.empty?

        @worker_host.adopt_client(realm_id.to_i, cid)
        nil
      end

      # A service worker's message to client `client_id` of this window, from worker `handle`: to a worker CLIENT (a
      # dedicated/shared worker the SW controls) its own isolate's `navigator.serviceWorker` — not a browsing context,
      # nor the worker's creator-facing `self.onmessage`, where a bare 'message' would land — else to the realm the id
      # names. A `client.postMessage` to a controlled IFRAME reaches THAT frame's navigator.serviceWorker, not the top
      # window (postmessage-to-client); one to a discarded frame realm is dropped, as a real browser drops a message to
      # a gone client.
      # (…`realm` the client's, a worker client's the negative of its handle)
      def sw_client_message_told(realm, data, handle)
        if realm.negative?
          ask_worker(-realm, {kind: 'sw_client_message', data: data, handle: handle})
        else
          realm_told(realm, 'swDeliverClientMessage', data, handle)
        end
        nil
      end

      # ── Cross-isolate MessagePort channels ──
      # A channel's two ends, each held by a realm (`[:realm, id]`) or a worker (`[:worker, handle]`) of a window — the
      # session's channels, every window's, in the engine (port_channels.rs, the session's partition), which says where
      # each message is to go: this window delivers it to its holder, of whichever window's that is
      # (`deliver_port_message`). An end taken by one of this window's isolates…
      def port_end_here(end_id, (kind, id))
        Native.port_end_here(@session_partition, end_id.to_s, kind.to_s, @window_number, id.to_i).each do |data|
          deliver_port_message([kind, id], end_id.to_s, data)
        end
        nil
      end
      # …given up by it, with the messages it had received and not delivered (`held`): held for its next holder — or
      # that one's, where it has taken the end already.
      def port_end_gone(end_id, held, (kind, id))
        (holder, messages) = Native.port_end_gone(@session_partition, end_id.to_s, Array(held).map(&:to_s), kind.to_s, @window_number, id.to_i)
        messages&.each {|data| port_delivered(holder, end_id.to_s, data) }
        nil
      end
      # A message that reached an end's holder after it had given the end up — it was on its way — for the holder now.
      def port_redeliver(end_id, data)
        holder = Native.port_redeliver(@session_partition, end_id.to_s, data.to_s)
        port_delivered(holder, end_id.to_s, data.to_s) if holder
        nil
      end
      # A port closed at its end: nothing more is delivered to it.
      def port_end_closed(end_id)
        Native.port_end_closed(@session_partition, end_id.to_s)
        nil
      end
      # A message posted at end `from`, for the holder of the other.
      # (…whether a worker of this window took it: what the poster's step waits for — timers.js `askedWorker`)
      def port_post(from, data)
        to, holder = Native.port_post(@session_partition, from.to_s, data.to_s)
        port_delivered(holder, to, data.to_s) if holder
        holder&.first&.to_sym == :worker && holder[1] == @window_number
      end
      # …to the holder the engine names, `[kind, window, id]`, of whichever window's — none of a window gone.
      private def port_delivered((kind, window, id), end_id, data)
        browser = window == @window_number ? self : (@driver.browser_of_window(window) if @driver.respond_to?(:browser_of_window))
        browser&.deliver_port_message([kind.to_sym, id], end_id, browser.restamped(data, self))
      end
      # …into its holder of this window: a realm's port (realm 0 the main one; a discarded frame's, nowhere), or a
      # worker's by its inbox — counted like an sw_message, which the worker acks once its handler ran, so a settle
      # waits out its reply.
      def deliver_port_message((kind, id), end_id, data)
        if kind == :worker
          w = @workers[id]
          # (…a worker gone, or redundant: nothing reads it, what its wire holds let go of — clone.rs `drop_wire`)
          return Native.structured_drop(@session_partition, data.to_s) if !w || !w[:thread]&.alive? || sw_redundant?(id)

          @worker_host.owe(WorkerHost::MESSAGE, 1)
          ask_worker(id, {kind: 'port_msg', end: end_id, data: data})
        elsif id.zero?
          @runtime.call('portEndDeliver', end_id, data)
        elsif @runtime.frame_realm_alive?(id)
          @runtime.realm_call(id, 'portEndDeliver', end_id, data)
        else
          Native.structured_drop(@session_partition, data.to_s)
        end
      end

      # A frame container's own attribute navigation — the bridge's realmHooks.frameWindow build of its `src` (HTML
      # "process the iframe attributes": navigate, its source document the container's node document) — fetched as any
      # navigation that makes a request is (navigate.rs, `run_navigation`): made by the container's document — a srcdoc
      # one referring as its own container's does — under the policy the container's `referrerpolicy` attribute sets,
      # else that document's (`navigation_source`); a reload by the document reloading (`initiator_realm`), referred as
      # its entry's request was (`referrer`: frame_response.rs, session_history.rs `frame_reload_referrer`; Chrome: the
      # container's attribute none of its), and one that takes up a session history entry likewise — either's
      # Sec-Fetch-Site measured from the initiator origin that entry keeps, where it does (`kept_origin`). Its hops through a service worker that controls it where every ancestor is a
      # secure context (`secure_ancestors`, the JS caller's chain), matched in the frame's container's top-level site. A
      # request into the scope of a worker still activating waits for it — but a caller in a script (`defer_ok`: the
      # iframe build) can't block for it, the settling message perhaps this very page's script's to send:
      # `{'deferred' => true, 'offered'}`, the caller parking its build until its activation makes it again
      # (swRetryDeferredNavs), offered to that worker then (`offered_at`). Returns rackFetch's response wire shape (the JS frame builder reads body / headers / url /
      # redirected / charset), `{'error' => true, 'url'}` for a failed navigation (respondWith network error / redirect
      # loop / a blocked opener policy), its URL the hop it failed at — or `{'no_document' => true}` for one that made
      # none: a 204 / 205, a hand-off, a `download` (saved by the container's document, `download_realm`).
      def frame_navigation_fetch(
        url,
        container_realm:,
        referrer: nil,
        is_reload: false,
        secure_ancestors: true,
        defer_ok: false,
        dest: 'iframe',
        embedder: nil,
        referrer_policy: nil,
        initiator_realm: nil,
        kept_origin: nil,
        sandbox: nil,
        download_realm: container_realm,
        user_activated: false,
        replaces_realm: nil,
        offered_at: nil
      )
        # (…a `data:` URL's here only one that makes no document — frame_response.rs: saved as a download is below)
        if url.to_s.match?(/\Adata:/i)
          from_document(download_realm.to_i) { save_data_url(url.to_s, sandbox: sandbox) } if download_realm
          return {'no_document' => true, 'download' => true}
        end
        # (…the container's document's, referring as itself, where the document reloading is gone)
        initiator = navigation_source(initiator_realm) if initiator_realm
        replays   = initiator || !initiator_realm
        navigation = new_navigation({
          kind:         'container',
          url:          url.to_s,
          initiator:    initiator || navigation_source(container_realm, referrer_policy),
          referrer:     (referrer if replays),
          kept_origin:  (kept_origin if replays),
          activated:    user_activated,
          reload:       is_reload,
          defers:       defer_ok,
          ancestors:    @runtime.realm_direct_call(0, 'ancestorDocuments', container_realm.to_i, true),
          dest:         dest.to_s,
          embedder:     embedder
        }) {
          replaced = replaces_realm ? sw_replaced_document(replaces_realm) : [mint_resulting_client_id, document_origin(container_realm)]
          [secure_ancestors, blob_partition_site(container_realm.to_i), replaced]
        }
        run_navigation(navigation, NavigationHost.new(kind: :container, realm: container_realm.to_i, sandbox: sandbox, download_realm: download_realm, times: NavigationTimes.new(offered_at)))
      end
      # A navigation (navigate.rs `Navigation`) of `params`, with what every one takes of the session — the space its
      # reserved client ids are made in, its cookie jar, whether its default host is the loopback one's stand-in — and, where a service worker registration could answer it, what
      # the block gives of it, read only then — none for an `<object>`'s or an `<embed>`'s, whose requests no worker is asked
      # (Service Workers "Handle Fetch": a potential-navigation-or-subresource one's destination "embed" or "object") — whether its navigable may be controlled at an HTTPS URL, the top-level site
      # a frame's registration is matched in (none a top-level one's: each URL's own), and the document it replaces.
      private def new_navigation(params)
        sw = sw_registered? && !%w[embed object].include?(params[:dest])
        controlled, site, replaces = yield if sw
        Native::Navigation.new(
          params.merge(
            sw:           ([@sw_partition, controlled, site] if sw),
            replaces:     replaces,
            client_space: @client_space,
            jar:          @cookie_jar,
            loopback:     loopback_stand_in?
          )
        )
      end
      # …its response, as the frame builder reads it (`frame_navigation_fetch`): of its last hop `hop` (`document` its body)
      # where its step makes a document (navigation_commit.rs `Step`).
      private def container_response(fetch, host, (step, *), hop, document, navigated)
        target = fetch.target
        # (…a network error's the URL it was at — its last hop's: HTML "create navigation params by fetching" sets the
        # entry's URL to each URL a redirect goes on to, the error document committed at that one; Chrome and Firefox,
        # measured 2026-11-01, traverse back to the last URL they requested)
        failed = {'error' => true, 'url' => target}
        case step
        when 'error'
          return failed
        # (…none made where a redirect hands it off, nor of a 204 / 205: the frame stays at the document it is at, its
        # entry its response's: frame_response.rs)
        when 'none'
          response = Native.response_wire(hop.status.to_i, hop.headers, '', target, redirected: fetch.redirected?, status_text: hop.status_text) if [204, 205].include?(hop&.status.to_i)
          return {**response, 'no_document' => true, **container_timing(fetch, host.times)} if response

          return {'no_document' => true}
        # (…nor of a download, handed off — saved — the frame staying at the document it is at: HTML "navigate"; the
        # frame builder's, whose container's document `download_realm` is)
        when 'download'
          if host.download_realm
            from_document(host.download_realm.to_i) { save_downloaded_response(target, hop.headers, hop.rack_body || [hop.document.to_s], sandbox: host.sandbox) }
            hop.rack_body = nil
            return {'no_document' => true, 'download' => true}
          end
          document = hop.document || take_rack_body(hop)
        end
        # (…a response the host cannot hand on — a NUL in a header — a network error at its URL, as one of no response is)
        # (…a PDF's body none of its document's, unread: closed with the hop)
        out = Native.response_wire(hop.status.to_i, hop.headers, step == 'inline' ? '' : document.to_s, target, redirected: fetch.redirected?, status_text: hop.status_text, cached: hop.cached, encoded: hop.encoded_size) or return failed
        # The final reserved client id — the JS frame builder hands it to the new realm
        # (create_frame_realm tells the realm its client id + records the adoption).
        out['resulting_client_id'] = hop.client_id
        # (…the type its body said, where it did — and whether it is a PDF, its viewer's inline content: frame_response.rs)
        out['document_type'] = hop.document_type if hop.document_type
        out['inline'] = true if step == 'inline'
        # (…and the method its last request was made with: a POST's a GET where a redirect made it one, a 307 / 308's a POST
        # still — the resource its entry keeps — and the Referer it sent, a service worker's as the network's would have:
        # the referrer of the document it makes)
        out['method'] = fetch.request_method
        out['navigated'] = navigated
        out.merge!(container_timing(fetch, host.times))
        sent = fetch.referrer
        out['referrer'] = sent if sent
        out
      end

      # …what the entry its container's document files of it is told (frame_response.rs): of its hops, the last one's time with
      # a service worker, and whether that one's answer it is.
      private def container_timing(fetch, times)
        redirected, responded, = times.took(server_slept)
        return {'timing' => fetch.timing(redirected, responded, times.interim)} unless times.worker

        dispatched, left, routed = times.worker
        # (…its redirects' time before that hop was offered)
        {'timing' => fetch.timing(0.0, responded, times.interim), 'worker' => [redirected, redirected + left, dispatched.nil?, routed], 'answered' => times.answer}
      end

      # HTML "navigate" as the engine runs it (navigate.rs `Navigation`), one algorithm for every navigable's navigation
      # that makes a request — the page's, a window's `window.open` made in this isolate, a frame's, a container's own
      # attribute navigation (its build's: `frame_navigation_fetch`) — its steps run as it gives them, each answered: the
      # host keeps its I/O alone — the Rack app's hop (`dispatch_navigation_hop`), a service worker's round-trip
      # (`service_worker_navigation_fetch`), the documents it makes (`navigation_committed`) — and the realms it asks.
      # `host` what its steps read of the navigable it navigates (`NavigationHost`). What its commit returns: a window's
      # next realm, a container's response.
      # A navigation parked on a service worker still activating (`defer`) is kept as it is, to go on once the worker
      # activates or dies (`consume_sw_deferred_navigations`) — and a frame's whose server takes its time, to go on with the
      # step's `answer` as the event loop comes to its response (`await_response`).
      private def run_navigation(navigation, host, answer = nil)
        awaited = false
        hop     = host.hop ||= NavigationHop.new
        host.times ||= NavigationTimes.new
        while (command = navigation.next(answer, cookie_now))
          answer, slept = navigation_step_timed(navigation, host, hop, *command)
          next unless slept.positive? && !host.superseded

          await_response navigation, host, answer, slept
          awaited = true
          return
        end
        host.result
      ensure
        unless awaited
          close_rack_body(hop.rack_body) if hop&.rack_body
          navigation.close unless navigation.deferred?
        end
      end
      # …a step of it, and how long the server it asked slept — counted, for a navigation its response is awaited of
      # (`NavigationHost#slept`), the rest's having run on the event loop.
      private def navigation_step_timed(navigation, host, hop, command, *args)
        return [run_navigation_step(navigation, host, hop, command, *args), 0.0] unless host.slept && %w[network read_body].include?(command)

        answer, slept = server_timed_sleeps(host.slept) { run_navigation_step(navigation, host, hop, command, *args) }
        host.slept   += slept
        [answer, slept]
      end
      # A frame's navigation whose response, `answer`, is in at `due` on the window's clock, its server having slept until
      # then: the event loop runs on meanwhile with nothing nested in it, so that any number of frames' servers answer side by
      # side, each navigation landing in its own time, and a page or a frame navigated on is so at once (Chrome 159 and Firefox
      # 162, 2026-12-29). `container` its frame's, by its parent's realm and its handle there, `source` the realm of the
      # document that made it (`from_document`).
      AwaitedNavigation = Struct.new(:navigation, :host, :answer, :due, :container, :source)
      private def await_response(navigation, host, answer, slept)
        parent    = @runtime.frame_realm_parent(host.realm)
        container = [parent, frame_container_handle(host.realm, parent)]
        # (…the real time it took none of a script's)
        @runtime.call 'agentExcuse', slept
        @awaited_navigations << AwaitedNavigation.new(navigation, host, answer, @runtime.clock + slept, container, @source_realm)
        @runtime.call 'responseAwaited', slept
        nil
      end
      # …those whose response is in by now gone on with, in the order they came: none of a frame gone since, and one that a
      # navigation begun since ended making nothing (navigate.rs `superseded`).
      private def take_awaited_navigations
        while (awaited = @awaited_navigations.select {|a| a.due <= @runtime.clock }.min_by(&:due))
          @awaited_navigations.delete awaited
          host = awaited.host
          next let_go_of_awaited_navigation(awaited) unless @runtime.frame_realm_alive?(host.realm)

          begin
            invalidate_find_cache
            from_document(awaited.source) { run_navigation(awaited.navigation, host, awaited.answer) }
          rescue StandardError => e
            log_console('warn', "frame navigation failed: #{e.message}")
          ensure
            frame_navigation_finalized(*awaited.container)
          end
        end
      end
      # …and those there are waited for as the driver's command that planned them ends, or a poll that ran a task which did: as a
      # driver of a browser waits for the frames it navigated — a frame of the event loop's at a time, what its tasks plan taken
      # as they do. (…none that will make nothing, its frame gone or navigated on, and none begun since: a frame that reloads
      # itself is never done)
      private def wait_for_awaited_navigations
        return if @awaited_navigations.empty? || @waiting_for_responses || @ticking || @event_loop_running || !@runtime.at_top_level?

        waited_for = @awaited_navigations.dup
        begin
          # (…what the loop's tasks plan taken with it set, waiting in turn for nothing)
          @waiting_for_responses = true
          while (due = waited_for.select {|a| @awaited_navigations.include?(a) && awaited_navigation_ongoing?(a) }.map(&:due).min)
            now = @runtime.clock
            tick_real_time(step_ms: (due - now).clamp(1, FRAME_STEP_MS).ceil, drain: false)
            drain_pending_navigation
            break if @runtime.clock == now
          end
        ensure
          @waiting_for_responses = false
        end
      end
      private def awaited_navigation_ongoing?(awaited) = awaited.navigation.ongoing? && @runtime.frame_realm_alive?(awaited.host.realm)
      # …all of them let go, their documents gone.
      private def let_go_of_awaited_navigations
        @awaited_navigations.each {|awaited| let_go_of_awaited_navigation(awaited) }.clear
      end
      private def let_go_of_awaited_navigation(awaited)
        close_rack_body(awaited.host.hop.rack_body)
      rescue StandardError => e
        log_console('warn', "frame navigation failed: #{e.message}")
      ensure
        awaited.navigation.close
      end
      # What a navigation's hops hold of the last one's response: its status, headers and body — a Rack one unread
      # (`rack_body`) or a service worker's bytes (`document`) — its reserved client id and the MIME type its document is
      # made as where its body said it (`document_type`, MIME Sniffing's computed type: its headers left as the server
      # sent them), the reason phrase it came with (`status_text`: `said_reason_phrase`), its body's size as the
      # server sent it (`encoded_size`), whether it came of a cache (`cached`: 'cache', or
      # 'validated' there), and what a GET sent to the network
      # presented, which the HTTP cache stores its response by.
      NavigationHop = Struct.new(
        :status,
        :headers,
        :rack_body,
        :document,
        :client_id,
        :document_type,
        :status_text,
        :encoded_size,
        :cached,
        :presented,
        :embedded
      )
      # When a navigation's steps were, in ms, as its document's timing and its container's entry of it have them
      # (navigation_timing.rs, resource_timing.rs): its hops one after another, each a service worker's, where one could
      # answer it — offered to it, waited for until it activated, answered or let go (Service Workers "Handle Fetch") — or,
      # let go or none's, the network's, told by how long the navigation's servers had slept (`Browser#server_slept`).
      class NavigationTimes
        # The last hop's time with the service worker it was offered to, `[its fetch event's dispatch, its answer or its
        # letting go, how that one's rules routed it]` — the times since it was offered, the first nil where the worker was
        # gone in the wait for it, the last nil where it has no rules (sw_router.rs `Routed`) — nil for one offered
        # to none; what the last response is: a service worker's own (`'made'`), one of the network's it handed on
        # (`'relayed'`), nil the network's; and when the navigation began, on its window's clock (agent_clock.rs
        # `navigationClock`), nil where no worker was asked — and when the last hop was offered to one there.
        attr_reader :worker, :answer, :began, :offered_at

        # (…`offered_at` the first hop's, where a container's navigation parked then: `container_deferred`)
        def initialize(offered_at = nil)
          @redirected = 0.0
          @offered_at = offered_at
          @began      = offered_at
        end

        # A hop offered to a service worker at `now`, of the navigation's window (one it waits on already offered then), its
        # servers having slept `slept`, `counted` of it no time of that clock's.
        def offered(now, slept, counted)
          return if @offered_at && !@worker

          hop_ended slept
          @offered_at = now
          @began ||= now + counted - @redirected
        end

        # …which took it up as its fetch event was `dispatched`, and answered it with the head of a response `left` ms after
        # it was offered, its body in `received` after that — or let it go then, `answer` nil.
        def answered(dispatched, left, received, answer, routed = nil)
          @worker   = [dispatched, left, routed]
          @received = received
          @answer   = answer
        end

        # A hop asked of the network, at `slept` — `now` where it had waited for a worker — its response's headers in at
        # `responded`, and the first interim response ahead of it at `interim`, nil for none.
        def asked(slept, now = nil)
          if waiting?
            # (…the worker it waited on gone, or not activated in the wait: let go of then)
            answered nil, now - @offered_at, 0.0, nil
          elsif @asked_at || @answer
            hop_ended slept
          end
          @asked_at   = @responded_at = slept
          @interim_at = nil
        end
        def responded(slept, interim) = (@responded_at, @interim_at = slept, interim)
        def waiting? = !@offered_at.nil? && @worker.nil?

        # How long its redirects took, its last response's headers after them — past its time with a service worker — and its
        # body after those, at `slept`.
        def took(slept)
          return [@redirected, 0.0, @received] if @answer
          return [@redirected, 0.0, 0.0] unless @asked_at

          [@redirected, @responded_at - @asked_at, slept - @responded_at]
        end

        # …and the first interim response to its last request after that, nil for none, or for a service worker's answer.
        def interim = @interim_at && !@answer ? @interim_at - @asked_at : nil

        private def hop_ended(slept)
          @redirected += @worker[1] if @worker
          @redirected += @received if @answer
          @redirected += slept - @asked_at if @asked_at
          @worker = @answer = @asked_at = @interim_at = @offered_at = nil
        end
      end
      # What a navigation's host steps read of its navigable (`run_navigation`): its kind (:page, :window, :frame,
      # :container) and realm (0 the page), its session history, the initiating document's realm and the URL it referred
      # by as it began (a local scheme's document's origins: `inherited_opener_policy`, document_init.rs `creator`), and
      # what its commit makes of it — a window's plan, a traversal's form state, a container's sandbox — and of one whose
      # response is awaited (`await_response`) how long its servers have slept, `superseded` one that is to make nothing of it.
      NavigationHost = Struct.new(
        :kind,
        :realm,
        :history,
        :initiator,
        :source,
        :by_user,
        :plan,
        :restored,
        :sandbox,
        :download_realm,
        :started,
        :hop,
        :times,
        :result,
        :slept,
        :superseded,
        keyword_init: true
      )
      # One step of it (navigate.rs `Navigation#next`), run: its answer.
      private def run_navigation_step(navigation, host, hop, command, *args)
        case command
        when 'flush'
          host.started = true
          return unless @timers_active

          # (…nil where what an earlier flush planned is being taken: this one goes on whatever its own plans, which are
          # let go — `restore_flushed_nav_intents` — so a page whose every task navigates again gets somewhere)
          flush_outgoing_page_init
          @runtime.call('flushedReload') == true unless @restoring_flushed_nav_intents
        when 'prompt'
          host.started = true
          navigation_prompt(host, *args)
        when 'wait_sw'
          hop_offered host
          sw_activation_awaited(*args)
        when 'defer'
          Native.sw_defer_navigation(@sw_partition)
          @sw_deferred_navigations << [navigation, host]
          nil
        when 'begin_entry'
          begin_frame_entry(host.realm, args[0], replace: args[1])&.token
        when 'begin'
          host.started = true
          navigation_begun(navigation, host)
          nil
        when 'policy' then navigation_policy(host)
        when 'blob'
          blob = blob_snapshot(args[0])
          blob && [blob[:type], blob[:bytes].to_s]
        when 'awaited' then @runtime.realm_call(host.realm, 'navigationAwaited') == true
        when 'sw_fetch'
          target, request = args
          sw_host.sw_soft_updating(target, request[:site]) { navigation_worker_hop(hop, host, target, request) }
        when 'network' then navigation_network_hop(hop, host.times, *args)
        when 'kept'
          # (…the response its session history entry kept of a POST: http_cache.rs `Posted`)
          hop.status, hop.headers, hop.document = args
          hop.cached = 'cache'
          [hop.status, hop.headers]
        when 'read_body'
          # (…its content codings undone as the network's body is read — a worker's its Response's already — false a
          # network error where they fail to decode)
          unless hop.document
            hop.document = take_rack_body(hop)
            store_document(navigation.target, hop)
          end
          hop.document || false
        when 'coop_facts' then coop_facts(host.realm)
        when 'report'
          args[0].each {|request, body| send_report(request, body) }
          nil
        when 'discard_client'
          discard_reserved_client(args[0]) if args[0]
          nil
        when 'superseded'
          # (…its reserved client discarded, as one of no document is — a frame's navigation made none — its body let go
          # unread: Rack's close contract)
          close_rack_body(hop.rack_body) if hop.rack_body
          hop.rack_body = nil
          discard_reserved_client(args[0]) if args[0]
          frame_navigation_made_no_document(host.realm) if host.kind == :frame
          nil
        when 'unmodeled'
          log_console('warn', "window-realm navigation to #{navigation.target} not modeled; ignoring")
          nil
        when 'deferred'
          Native.sw_defer_navigation(@sw_partition)
          hop_offered host
          host.result = {'deferred' => true, 'offered' => host.times.offered_at}
          nil
        when 'leave_frames'
          request_frames_left
          nil
        when 'commit'
          step, hop.client_id, type, = args
          hop.document_type = type if type
          host.result = navigation_committed(navigation, host, step, args[3], args[4])
          # (…its body the commit's, read or saved: closed by it)
          hop.rack_body = nil
          nil
        end
      end
      # …a hop's request to the service worker that controls it (`sw_fetch`): its response `[status, headers, URL]`, its body
      # the document's — nil where it falls through to the network, false a network error (`Native.sw_navigation_answer`).
      # Its Rack body before it let go.
      private def navigation_worker_hop(hop, host, target, request)
        times = host.times
        close_rack_body(hop.rack_body) if hop.rack_body
        hop.rack_body = hop.document = hop.presented = nil
        hop.cached = nil
        # (…none with no `fetch` listener, nor one gone in the wait for it)
        handle, scope = sw_host.sw_navigation_match(target, request[:site])
        return unless handle

        hop_offered host
        # (…how long it waited since, the worker's window's clock another's than this one's where that is another window)
        waited = navigation_clock - times.offered_at
        asked  = Process.clock_gettime(Process::CLOCK_MONOTONIC, :float_millisecond)
        answer, kind, dispatched, left, received, routed = sw_host.service_worker_navigation_fetch(target, handle, scope, waited, **request)
        # (…back at the navigation no earlier than it came: agent_clock.rs `navigationAnswered` — the real time it took none
        # of a script's here, whose clock that is)
        @runtime.call 'agentExcuse', Process.clock_gettime(Process::CLOCK_MONOTONIC, :float_millisecond) - asked
        @runtime.call 'navigationAnswered', times.offered_at + left + received if left
        hop.status, hop.headers, hop.document, url = answer if answer
        # (…let go with no word of it: a worker stalled, or gone in the wait)
        times.answered dispatched || waited, left || navigation_clock - times.offered_at, received || 0.0, kind, routed
        answer && [hop.status, hop.headers, url]
      end
      # …offered to one now, or as its wait for one still activating began.
      private def hop_offered(host)
        host.times.offered navigation_clock, host.slept || server_slept, Thread.current.thread_variable_get(:csim_server_slept)&.fetch(:slept) || 0.0 unless host.times.waiting?
      end
      # This window's clock, on the scale its agent's messages carry their times on (agent_clock.rs `navigationClock`).
      def navigation_clock = @runtime.call('navigationClock').to_f
      # The destinations of a navigation's request, as a service worker that makes it again has them.
      NAVIGATION_DESTINATIONS = %w[document iframe frame embed object].freeze
      # …and to the network (`network`): its response `[status, headers]`, its body held unread — nil a network error (a
      # host the app does not serve one by default: `dispatched`).
      # (…one the HTTP cache has its answer where it may be, `cacheable` — any but a reload's and one that began as a POST:
      # Chrome 159 and Firefox 162, a page a prefetch or a script fetched as one navigated to before, a `visit`'s too —
      # with no request where it is fresh, else once the server, asked with its validators, says it is not modified (RFC 9111
      # §4.3); `embedded` a frame's under another site's page)
      private def navigation_network_hop(hop, times, target, method, headers, body, content_type, cookie_context, cacheable, embedded)
        close_rack_body(hop.rack_body) if hop.rack_body
        hop.rack_body = hop.document = nil
        times.asked server_slept, (navigation_clock if times.waiting?)
        env = navigation_hop_env(target, method, headers, body: body, content_type: content_type, cookie_context: cookie_context)
        hop.presented = method == 'GET' ? presented_fields(env, target) : nil
        hop.embedded = embedded
        kept = cached_document(target, hop) if cacheable && hop.presented
        hop.cached = nil
        return answer_from_cache(hop, kept, 'cache') if kept&.fresh?

        validators = kept&.revalidation_headers
        apply_request_headers(env, validators) if validators
        resets   = @http_cache.resets
        response = dispatch_navigation_hop(target, env, method, body: body) or return nil
        times.responded *response.values_at(4, 5)
        hop.status, hop.headers, hop.rack_body, hop.status_text, = response
        app_served(target) if reaches_app?(target)
        if hop.status == 304 && validators&.any?
          close_rack_body(hop.rack_body)
          hop.rack_body = nil
          @http_cache.refresh(target, kept, hop.headers, hop.presented, resets)
          # (…its cookies the engine's to store, as any response's: the cache keeps none)
          cookies         = header_field(hop.headers, 'set-cookie')
          status, headers = answer_from_cache(hop, kept, 'validated')
          return [status, cookies ? headers.merge('set-cookie' => cookies) : headers]
        end
        # (…a redirect stored as it is followed, no body of its own read)
        if hop.presented && hop.status.between?(300, 399) && Native.http_fresh(hop.status, hop.headers)
          @http_cache.store(target, hop.status, hop.status_text, hop.headers, '', nil, hop.presented, embedded, @http_cache.resets)
        end
        [hop.status, hop.headers]
      end
      # What the HTTP cache has of `target` that may answer the GET of `hop` — none of before the session's last reset
      # (http_cache.rs `lookup_page`), nor where another site's page asked for one of the two and not for the other
      # (http_cache.rs `Stored::embedded`).
      private def cached_document(target, hop)
        return if network_refused?(target)

        kept = @http_cache.lookup_page(target) or return
        kept if kept.embedded? == hop.embedded && (!kept.varies? || kept.answers?(hop.presented))
      end
      # …and `hop` answered by it.
      private def answer_from_cache(hop, kept, cached)
        hop.cached = cached
        hop.status, hop.headers, hop.document, hop.encoded_size, hop.status_text = kept.status, kept.headers, kept.body.dup, kept.encoded, kept.status_text
        [hop.status, hop.headers]
      end
      # …let go of, where the page at `url` refreshes itself (location.js `declarativeRefresh`).
      def forget_cached_document(url) = @http_cache.forget(url.to_s)

      # …and a document's response, its body read, kept there where it may be: its next navigation's, or a script's fetch of
      # it.
      private def store_document(target, hop)
        return unless hop.document && hop.presented && !hop.rack_body.is_a?(CutShortBody)

        @http_cache.store(target, hop.status.to_i, hop.status_text, hop.headers, hop.document.dup, hop.encoded_size, hop.presented, hop.embedded, @http_cache.resets)
      end
      # …its Rack body read: its content codings undone, nil where they fail to decode — the bytes as they came kept as its
      # body, which a download its sniffing found saves as one the response declared does (`save_downloaded_response`),
      # cut short where they came so.
      private def take_rack_body(hop)
        body = hop.rack_body
        raw  = read_rack_body(body)
        hop.rack_body = body.is_a?(CutShortBody) ? CutShortBody.new(raw) : [raw]
        hop.encoded_size = raw.bytesize
        decode_content_encoding(raw, hop.headers)
      end
      # Handle Fetch: "If activeWorker's state is "activating", wait for activeWorker's state to become "activated"" — a
      # request into the scope of a worker still activating waits for it (an address-bar one too, Chrome's as measured),
      # whichever window's and whatever navigates — the host's event loop stepped to whatever of its is due next
      # (`step_sw_activation`), whose clock the worker's follows, its `activate` handler's waitUntil settling as that clock
      # moves — as long as the worker is at work: running a task, its handler's or a fetch's. Whether it activated (or
      # died): false where it can't finish so — the host has a script on the stack; the worker is parked with nothing of
      # its own to do (waiting on something only another document can give it); or SW_ACTIVATION_VIRTUAL_MS of the
      # session's time, or SW_ACTIVATION_HANG_GUARD of wall time, passed — which parks the navigation (navigate.rs
      # `defer`), made again where it still is its navigable's ongoing one once the worker activates or dies (the
      # registry's `retry_navs`: `sw_navigations_due!`) — or, a redirect's hop, which no deferral makes again, goes on.
      private def sw_activation_awaited(url, site)
        waited = 0
        guard  = Process.clock_gettime(Process::CLOCK_MONOTONIC) + SW_ACTIVATION_HANG_GUARD
        while sw_activating_controller_for(url, site)
          advanced = sw_host.step_sw_activation
          next if advanced && (waited += advanced) <= SW_ACTIVATION_VIRTUAL_MS && Process.clock_gettime(Process::CLOCK_MONOTONIC) < guard

          return false
        end
        true
      end
      # …whether its navigable's document may be unloaded (HTML "check if unloading is canceled"): the page's and a
      # window's `beforeunload` (and their frames'), a frame's — one gone since none — for a navigation to `url`.
      private def navigation_prompt(host, url)
        case host.kind
        when :page
          may_unload = prompt_page_to_unload(url: url) != false
          # (…a link it followed before that one going on: navigation_plan.rs `Displaced`)
          @runtime.call 'navigationDeclined' unless may_unload
          may_unload
        when :window then @runtime.realm_call(host.realm, 'promptToUnload', false, url) != false
        when :frame then @runtime.frame_realm_alive?(host.realm) && prompt_to_unload_frame(host.realm, url: url) ? true : false
        end
      end
      # …it goes on to its request: the page's URL changes it leaves behind.
      private def navigation_begun(navigation, host)
        invalidate_find_cache
        return unless host.kind == :page

        # A full-document navigate also clears the pushState transition queue: any URLs we'd queued during the prior page's
        # lifetime are stale once we cross a real document boundary. The pinned user-action baseline is likewise scoped to
        # the prior document — drop it so it can't match (and wrongly suppress) a transition on the new page. While it is
        # in progress (and the loaded page's bootstrap JS is running synchronously inside loadDocument), any
        # `history.pushState`/`replaceState` chain belongs to that load — intermediates recorded so a polling matcher can
        # walk them.
        note_url_changes
        @recent_urls&.clear
        @recent_urls_last_push_at = nil
        @action_url_baseline = nil
        @navigating       = true unless navigation.replay?
        @response_awaited = true
        note_url_changes
      end
      # …the opener policy a document of a local scheme it makes inherits (coop.rs `inherited`): of the document that made
      # the navigation, which its entry keeps for a replay (navigation_commit.rs `Commit::local_policy`).
      private def navigation_policy(host)
        if host.kind == :page
          inherited_opener_policy(@source_realm, navigated: @session_history, source: host.source)
        else
          inherited_opener_policy(host.initiator, navigated: host.history, navigated_realm: host.realm, source: host.source)
        end
      end
      # …and the step it ends in (navigation_commit.rs `Step`), taken: the document it makes, a download, none — its last
      # hop's response, where it made one (`blob` a local scheme's `[type, bytes]` where it is a blob's; `made` what a
      # top-level one's document is made of besides its response, `Step::made`).
      private def navigation_committed(navigation, host, step, blob, made)
        @response_awaited = false if host.kind == :page
        name, = step
        hop = host.hop if host.hop&.status
        if hop&.rack_body && !%w[document download].include?(name)
          close_rack_body(hop.rack_body)
          hop.rack_body = nil
        end
        # (…a document's body read as its response was: `read_body`)
        document = hop.document if hop && name == 'document'
        blob &&= {type: blob[0], bytes: blob[1]}
        navigated = document_navigated(navigation, step, hop, host, document, blob)
        made[:navigated] = navigated if made
        case host.kind
        when :page
          commit_page_navigation(navigation, step, hop, document, blob, made, host.initiator)
        when :window then commit_window_navigation(navigation, host, step, hop, document, blob, made)
        when :frame then commit_frame_navigation(host.realm, navigation, step, hop, document, host.restored, navigated)
        when :container then container_response(navigation, host, step, hop, document, navigated)
        end
      end
      # …how it came to that document, as the document's timing has it (navigation_timing.rs): its response's body sizes, as
      # it came and as it is read — a local scheme's the one, a worker's too — and its servers' time; none for one no
      # response made.
      private def document_navigated(navigation, (name, _, payload), hop, host, document, blob)
        body    = document || payload || blob&.fetch(:bytes)
        decoded = body.is_a?(String) ? body.bytesize : 0
        times   = hop ? host.times : NavigationTimes.new
        navigation.navigated(%w[document inline blob_document].include?(name), (hop&.encoded_size || decoded).to_f, decoded.to_f, times.took(host.slept || server_slept), times.interim, hop&.cached, times.worker, times.answer, times.began)
      end

      # Whether a service worker may control a navigation of realm `realm_id`'s own navigable — the engine's
      # (navigables.rs `sw_may_control_navigation`: a secure context by its top-level creation URL, no origin a sandbox
      # makes opaque) — none of a frame realm gone (whose answer the main realm's would stand in for).
      private def sw_may_control_frame_navigation?(realm_id)
        id = realm_id.to_i
        return false if id.positive? && !@runtime.frame_realm_alive?(id)

        @runtime.realm_call(id, 'swMayControlNavigation') == true
      end

      # The active fetch-handling worker controlling a navigation to `url`. nil when uncontrolled
      # or the SW is known to have no fetch listener (→ load from the network).
      private def sw_controller_for_navigation(url, site) = sw_navigation_match(url, site)&.first

      # …and the scope of the registration it is of, [handle, scope] — whose navigation preload state applies: the
      # engine's (sw_registry.rs `match_worker_for_ruby`, "navigation"). A worker whose fetch-handler snapshot is still unknown
      # (published from its thread after its initial eval, which a navigation into a freshly-activated registration can
      # beat) routes — the dispatch falls through if it turns out to have none; one known to have none (messaging/push
      # only) doesn't, unless it registered Static Routing rules (static-router-no-fetch-handler), nor does a dead one,
      # which would stall the navigation for the full round-trip budget with no one to answer.
      def sw_navigation_match(url, site)
        handle, _, _, scope = Native.sw_match_worker(@sw_partition, site.to_s, url.to_s, 'navigation')
        handle && [handle, scope]
      end

      # Route a navigation request (document / iframe load) to its controlling SW's `fetch`
      # event and BLOCK for the respondWith result. Mirrors settle's bounded wait: the main
      # thread releases the GVL awaiting its reply (`WorkerHost#await_reply`), so the worker thread
      # runs the handler and hands it over. Navigation ids are NEGATIVE so the response is handed
      # to this wait (sw_deliver_fetch_response), not the general outbox. Returns the response the
      # navigation takes, `[status, headers, bytes]` (SW served the document), false a network error
      # (`Native.sw_navigation_answer`), or nil to load from the network (no controller, no
      # respondWith, or one whose answer never comes: what it waits for can't — the window waits here — the worker's time
      # past ANSWER_VIRTUAL_MS (worker_records.rs), or a hang past WORKER_ANSWER_GUARD. SW says Handle Fetch waits as long
      # as that takes; Chrome and Firefox give up and load from the network, measured 2026-11-07: Chrome after 310 s of a
      # `respondWith` that never settles and 62 s of a handler that spins, Firefox after 60 s of either, the network's page
      # committed).
      # (…`origin_url` the initiating document's URL where it is not the referrer source's — an about:blank one's creator's
      # — whose origin is the request's initiator and whose site the preload's Sec-Fetch-Site compares)
      # With when, in ms since the request was offered to the worker, `waited` ms ago, its fetch event was dispatched, the
      # head of its answer — or its letting the request go — came, and how long after that the rest did: none where no
      # answer came.
      def service_worker_navigation_fetch(
        url,
        handle,
        preload_scope,
        waited,
        site:,
        is_reload: false,
        is_history: false,
        referrer_source: nil,
        referrer_policy: nil,
        method: 'GET',
        body: nil,
        content_type: nil,
        site_seed: nil,
        origin_null: false,
        cookie_context:,
        network_headers:,
        dest: 'iframe',
        cookie_cross_site: false,
        navigation_cross_site: false,
        client_id: nil,
        replaces_client_id: nil,
        resulting_client_id:,
        origin_url: referrer_source
      )
        w = @workers[handle] or return
        # Navigation Preload: when the controlling registration has it enabled, issue the parallel
        # preload request NOW (main thread, before dispatching the event) and hand the response to the
        # SW as `event.preloadResponse`. GET only (the feature does not support other methods). The SW
        # that serves `respondWith(event.preloadResponse)` echoes this response back — the server is hit
        # exactly once. One that FALLS THROUGH makes this return nil and the caller fetch from the network
        # — a second hit, as the spec has it: "Create Fetch Event and Dispatch" returns null where
        # respondWith was never called, and main fetch goes on to the network; the preload response is no
        # fall-through's.
        # `dest` distinguishes a TOP-LEVEL navigation ('document') from a frame's ('iframe'):
        # the preload request must report the navigation's own Sec-Fetch-Dest; its cookies are
        # the navigation hop's (`cookie_context`).
        enabled, header = Native.sw_navigation_preload(@sw_partition, site.to_s, preload_scope) if preload_scope && method.to_s.upcase == 'GET'
        # (…its server's sleeps counted: the worker's own time, on which the preload comes in beside its handler — workers.js
        # `preloaded`)
        preload, slept  = server_timed_sleeps { navigation_preload_response(url, network_headers, header, cookie_context: cookie_context) } if enabled
        # A form submission navigates with the form's method + encoded body (a POST nav the SW reads via
        # `event.request.text()`); the Content-Type the form's enctype implies rides its headers.
        req = Native.sw_request(
          kind:                  'navigate',
          url:                   url.to_s,
          method:                method.to_s,
          headers:               content_type.to_s.empty? ? {} : {'Content-Type' => content_type.to_s},
          body:                  body.to_s,
          # The navigation's real destination — 'document' for a top-level navigation, 'iframe' for a frame's
          # (event.request.destination distinguishes them, and a passthrough re-fetch reports it as Sec-Fetch-Dest + gates
          # the Lax cookie exception, which is top-level-only).
          destination:           dest.to_s,
          reload:                is_reload,
          history:               is_history,
          # The navigation's referrer is the initiating document, resolved under ITS Referrer-Policy (the document default
          # absent a meta/header — strict-origin-when-cross-origin — so a same-origin nav keeps the full URL), and
          # `event.request.referrerPolicy` the resolved policy, never the empty string a bare Request would carry
          # (fetch-event-referrer-policy "default referrer policy"). A SW that re-issues the request
          # (`fetch(event.request)`) computes Sec-Fetch-Site / Origin against this referrer's origin.
          referrer_source:       referrer_source,
          referrer_policy:       referrer_policy.to_s,
          # A passthrough `fetch(event.request)` re-fetch reports the navigation's OWN request metadata to the server,
          # independent of the referrer (which Referrer-Policy may reduce): the initiator origin (the navigating frame's —
          # the request's origin for the Origin header) and the redirect chain's latched Sec-Fetch-Site seed / Origin
          # taint accumulated by the network hops before the SW intercepted the final URL.
          initiator:             url_origin(origin_url),
          site_seed:             site_seed,
          origin_null:           origin_null,
          # The ancestor-chain cookie verdict of the frame this navigation commits into (RFC 6265bis site-for-cookies). A
          # property of the TARGET FRAME, not the request: it survives a SW's `new Request(event.request, init)` rewrite —
          # unlike the initiator, which the copy resets to the SW's own origin.
          cookie_cross_site:     cookie_cross_site,
          # Whether the hop intercepted is cross-site for cookies (navigation_fetch.rs `Nav::cookies`: by its initiator's
          # site, an opaque initiator's, a user's reload's verdict, the frame's): a passthrough `fetch(event.request)`
          # re-issues the navigation's request and is judged as it was; a rewrite resets it, the request then the
          # worker's own.
          navigation_cross_site: navigation_cross_site,
          # The request's client's id (`event.clientId`): the document that began the navigation, HTML's source snapshot
          # params' fetch client — none of a user's, by the address bar; the document it replaces
          # (`event.replacesClientId`), HTML's request "replaces client id": its navigable's active document's, none of a
          # frame's first; and its RESERVED client id (`event.resultingClientId`): one per navigation chain, re-minted
          # across a cross-origin redirect hop, adopted by the committed document (mint_resulting_client_id /
          # sw_adopt_client_id).
          client_id:             client_id,
          replaces_client_id:    replaces_client_id,
          resulting_client_id:   resulting_client_id,
          # The Navigation Preload response (nil unless preload is enabled), surfaced to the handler as
          # `event.preloadResponse`.
          preload:               preload,
          preload_slept:         slept.to_f
        )
        fetch_id = @worker_host.await_navigation
        asked    = navigation_clock
        reply    = begin
          w[:inbox] << {kind: 'fetch', req:, fetch_id:, asked:}
          await_worker_reply(fetch_id, handle, budget: WORKER_ANSWER_GUARD, stops_window: true)
        ensure
          @worker_host.forget_reply(fetch_id)
          sw_fetch_event_over(handle, 0, fetch_id)
        end
        # A race-network-and-fetch-handler route's pre-fetched network leg (the worker fetched it just before dispatching
        # the handler — see sw_race_network) wins where the time its server took undercuts the handler's measured span,
        # or the handler fell through; one the SW never answered within budget is the network's answer already in hand
        # (otherwise nil → the caller loads from the network itself). What the navigation takes of either — a network
        # error, an opaque redirect's real redirect written in — the engine's (`Native.sw_navigation_answer`).
        # (…the leg's response in as long after the event as its server took: it was fetched beside it)
        leg, slept = @worker_host.race_winner(0, fetch_id, reply || WorkerHost::FALLTHROUGH)
        return [Native.sw_navigation_answer(leg, true), 'relayed', waited, waited + slept, 0.0, Native.sw_answer_routed(leg)] if leg

        dispatched, head, answered = Native.sw_answer_times(reply).map {|at| waited + at - asked }
        answer = Native.sw_navigation_answer(reply, false)
        [answer, (answer[3] ? 'relayed' : 'made' if answer), dispatched, head, answered && answered - head, Native.sw_answer_routed(reply)]
      end

      def worker_terminate(handle)
        # A parent worker takes its NESTED workers with it (their Worker objects lived in
        # its isolate — no one can reach them once it's gone).
        w = workers_drop(handle.to_i)
        return unless w

        w[:made].each {|nested| worker_terminate(nested) }
        detach_worker(handle.to_i, w)
        # Most clean shutdowns are <10 ms; the kill is the fallback
        # for blocked workers. Join again AFTER the kill so the thread is actually
        # dead before we revoke its URLs — `Thread#kill` is async, and a worker
        # still running a `createObjectURL` could otherwise re-register a URL after
        # the revoke and leak it.
        # `&.`: a record inserted by worker_spawn before its Thread.new has `thread: nil`
        # for one statement — treat it as already gone, like every other liveness check.
        w[:thread]&.join(WORKER_TERMINATE_GRACE)
        # Still there: it is inside JS (or a host fn), where the `:terminate` message cannot reach
        # it and a kill cannot land. Stop the JS half, and only then fall back to the kill.
        if w[:thread]&.alive?
          stop_worker_wait(w)
          w[:thread].join(WORKER_TERMINATE_GRACE)
        end
        reap_worker(handle.to_i, w)
      end

      # Ask a worker to stop and stop treating it as a client. Split out of `worker_terminate` so the
      # realm-disposal path can do it WITHOUT the thread joins below (see terminate_realm_workers).
      # A dedicated / shared worker is a service-worker client (worker_spawn registers it), and a
      # terminated one must stop showing up in matchAll — the same leak sw_unregister_client
      # prevents for a disposed realm. A no-op for a SERVICE worker, which is never a client.
      private def detach_worker(handle, w)
        unregister_client(@worker_host.worker_client_id(handle.to_i))
        w[:inbox] << :terminate
      end

      # Stop the worker's JS half, from the thread that wants it gone. `Thread#kill` cannot do this
      # job, in two different ways: a kill that lands while the thread is inside V8 running JS is
      # not delivered until that call RETURNS, and a kill that lands inside a HOST FUNCTION does not
      # kill the thread at all — it surfaces as `RustyRacer::RuntimeError: Error: Fatal` from the
      # call in flight and the thread runs on, with CRuby already treating it as killed so a second
      # kill is a no-op (rusty_racer 0.2.3's documented contract; 0.2.2 tried to make the kill mean
      # something there and segfaulted the suite instead).
      #
      # `Isolate#terminate` is the tool for that half — thread-safe by design, non-blocking, and
      # already how the call-timeout watchdog stops a runaway. Measured: a worker inside a 400 ms
      # spin on a repeating timer made `reset!` take 4.0 s every time; with this it is 0.0 s in 4
      # runs out of 5.
      private def stop_worker_js(w)
        return unless w && (lock = w[:rt_lock])
        # Set the flag FIRST: it is what stops a worker that is between calls right now, and
        # `terminate` cannot help there — there is nothing running to terminate, and the flag it
        # sets does not survive to the next call. Measured, without it: one tick in four landed
        # between calls and then spent 4.0 s inside a single `drain_timers` (its 50 ms budget is
        # checked BETWEEN callbacks, and one callback here runs 400 ms).
        @worker_host.worker_stop(w[:handle])
        # `try_lock`, not `synchronize`: the only other holder is the worker's own `ensure`,
        # disposing the isolate — which is the outcome this method wants, and which takes long
        # enough (watchdog shutdown, thread join, isolate drop) to blow the caller's grace.
        return unless lock.try_lock
        begin
          w[:rt]&.terminate
        ensure
          lock.unlock
        end
      rescue StandardError
        nil
      end

      # Ask, and keep asking for one grace period, until the worker's thread is gone — then kill as
      # the last resort. The RE-ask is what makes this reliable: `terminate` only bites while the
      # isolate is actually executing, so a stop that arrives while the worker is in Ruby (between
      # its own JS calls, in a host fn, at its inbox) does nothing, and the worker is free to enter
      # another seconds-long call. Re-asking every few ms means whichever call it enters next is
      # the one that ends.
      private def stop_worker_wait(w)
        t = w[:thread]
        return if t.nil?
        # Nothing to re-ask — this worker never got as far as publishing a runtime. Waiting out the
        # grace there is pure delay; `Thread#kill` lands on a thread that is not inside a call.
        unless worker_runtime_published?(w)
          t.kill if t.alive?
          return
        end
        deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + WORKER_TERMINATE_GRACE
        while t.alive? && (left = deadline - Process.clock_gettime(Process::CLOCK_MONOTONIC)) > 0
          stop_worker_js(w)
          t.join(left < 0.005 ? left : 0.005)
        end
        t.kill if t.alive?
      end

      private def worker_runtime_published?(w)
        w[:rt_lock].synchronize { !w[:rt].nil? }
      rescue StandardError
        false
      end

      # A message to a worker that no isolate will read — a postMessage's wire, or a message of the inbox that carries one
      # (a service worker's, a port's, a client's, an abort's reason): what its wire holds let go of (clone.rs `drop_wire`).
      UNREAD_MESSAGE_KINDS = %w[sw_message port_msg sw_client_message fetch_abort].freeze
      private_constant :UNREAD_MESSAGE_KINDS
      private def drop_unread_message(msg)
        data = msg.is_a?(Hash) ? (msg[:data] if UNREAD_MESSAGE_KINDS.include?(msg[:kind])) : msg
        Native.structured_drop(@session_partition, data) if data.is_a?(String)
      end

      # What a worker's inbox still holds as it will read no more — its thread ended (its own `close()`, a raise), or the
      # worker reaped: each message's wire let go of, and each answer owed for one posted to `host` — a service worker's
      # message and a port's acknowledged, a broadcast's, a controlled fetch fallen through to the network.
      private def drain_unread_inbox(handle, inbox, host)
        until inbox.empty?
          msg = begin
            inbox.pop(true)
          rescue ThreadError
            break
          end
          drop_unread_message(msg)
          next unless msg.is_a?(Hash)

          case msg[:kind]
          when 'sw_message', 'port_msg' then host << {handle: handle.to_i, kind: 'swack'}
          when 'broadcast'  then host << {handle: handle.to_i, kind: 'bcack'}
          when 'fetch'      then sw_deliver_fetch_response(handle.to_i, msg[:fetch_id].to_i, WorkerHost::FALLTHROUGH, host, msg[:realm_id].to_i)
          end
        end
      end

      # Everything that must happen once a worker is out of `@workers`, whether or not we waited for
      # its thread: drain what it will never answer, release the counters it still holds, and revoke
      # what it created. Load-bearing — the counter reset at the end only fires when the LAST worker
      # goes, so skipping this path leaves `polling?` stuck true for the rest of the session and
      # every later negative assertion burns the full wait.
      private def reap_worker(handle, w)
        @worker_host.shared_forget(handle.to_i) if w[:kind] == 'shared'
        # A worker that dies still 'activating' releases what Handle Fetch parked on its
        # activation: deferred subresource fetches fall through to the network (queue pushes
        # + counter under the lock — safe from any thread), and a marker rides the outbox so
        # the MAIN thread forgets it as an activating worker and replays deferred
        # frame navigations — a reap can run on a worker thread (a parent worker's nested
        # Worker#terminate cascade), where mutating the map races
        # sw_activating_controller_for's iteration and broadcast_to_realms may not enter
        # realms at all. Same outbox pattern as sw_try_activate.
        flush_sw_deferred_fetches(handle, record: w, fallthrough: true)
        if w[:kind] == 'service'
          # (…no request goes to it any more: the registry's matching skips it, its liveness ended as it left the
          # registry — worker_records.rs `Liveness`, the registry's worker's too)
          @worker_host << {handle: handle.to_i, kind: 'sw_reaped'}
        end
        # Its agents gone: the locks it held let go, its IndexedDB connections closed (agents.rs `drop_owner`).
        Native.agents_drop_owner(w[:agent_owner]) if w[:agent_owner]
        # Hand back every plain postMessage this worker still owes a reply for — queued OR already
        # consumed by a listen-only handler that will never answer. Only a reply releases these,
        # and a dead worker sends none; leaving them counted pins `worker_pending?` (and so
        # `polling?`) true for the rest of the session, making every later negative assertion wait
        # out the full timeout.
        @worker_host.release(WorkerHost::POSTED, w.delete(:owed_posts).to_i)
        # The dead worker never answers what was still queued in its inbox: post the matching
        # fallback replies so the reply-pending counters drain (a controlled fetch falls back to
        # the network) instead of taxing every later settle's bounded wait. Mid-dispatch deaths
        # are covered by the `ensure` acks in run_worker; only a respondWith parked on a worker
        # timer that never fires can still strand a fetch (the client promise then just never
        # settles, like a real dead SW).
        drain_unread_inbox(handle, w[:inbox], @worker_host)
        # A streaming respondWith whose worker died mid-body never emits its terminal frame: error the
        # client's stream (so a pending body read rejects, not hangs); the fetch each open stream still
        # holds is released with it, so settle can reach idle.
        @worker_host.streams_gone(handle.to_i).each do |key, fetch_id|
          browser, realm = sw_window_realm(key)
          browser&.sw_fetch_answered(realm, 'swFetchStreamError', fetch_id, nil, nil)
        end
        # A registration whose active worker this was routes no later navigation to it (it falls
        # through to the network instead).
        Native.sw_forget_worker(@sw_partition, handle.to_i)
        # A blocked worker that never returned messages leaves what it was posted owed
        # for good; let go of all of it when no workers remain so `polling?` can
        # short-circuit again.
        if @workers.empty?
          @worker_host.clear
          @clock_holds.settle(true, true, false)
        end
        # The worker is gone — revoke the blob URLs it created.
        revoke_worker_blobs(handle.to_i)
        # A dead SERVICE worker's holds are let go (the registry's holds read none of a worker
        # marked dead, and its scopes were just dropped): that is a hold-clearing
        # transition like any other, so it must post its wakeup — a candidate parked on a
        # now-dead outgoing worker would otherwise only resume on unrelated client churn.
        # Rides the outbox (thread-safe; sw_try_activate is a no-op where nothing waits).
        @worker_host << {handle: handle.to_i, kind: 'sw_try_activate'} if w[:kind] == 'service'
      end

      def deliver_worker_messages
        tell_held_realms
        run_sw_job_events
        return 0 if @workers.empty? && @worker_host.outbox_empty?

        # A drain of the outbox, as the commands the engine makes of it, in the order a delivery takes them
        # (worker_delivery.rs `outbox_take`): what changes routing, then what changes a client's control (its claims and
        # phases held there for the window's next step), the lifecycle's wakeups, and then what reaches script. A message
        # to a navigation's reserved client is held there until it settles (`sw_client_settled`).
        taken, commands = @worker_host.outbox_take(@sw_partition)
        held_before = false
        commands.each do |verb, e, first|
          case verb
          # A worker-originated BroadcastChannel post, fanned out on the main thread (no reply: its 'bcack' acknowledges
          # one the worker delivered).
          when :broadcast then broadcast_from_worker(e[:handle], e[:name], e[:data], e[:origin])
          # A worker taking a MessagePort channel's end, or giving one up — in the order it did — before the messages, so a
          # port message carried in the same drain can already route.
          when :port_here      then port_end_here(e[:end], [:worker, e[:handle]])
          when :port_gone      then port_end_gone(e[:end], e[:held], [:worker, e[:handle]])
          when :port_closed    then port_end_closed(e[:end])
          when :port_redeliver then port_redeliver(e[:end], e[:data])
          # `WindowClient.navigate()` — only QUEUED here (see consume_pending_sw_client_nav): the worker posted what comes
          # after it first, and a navigation discards the realm they address; queued, the realm rebuild stays out of the
          # `@ticking` guard.
          when :sw_client_navigate
            next if Native.sw_queue_client_nav(@sw_partition, e[:handle].to_i, e[:client].to_s, e[:url].to_s, e[:nav_id].to_i)

            sw_navigate_reply(e[:handle], e[:nav_id], '', '', 'the client is not a navigable browsing context')
          # What a job a worker scheduled makes the host do, and a service worker's script-evaluation outcome, which makes it
          # its registration's installing worker — before an install-phase `skipWaiting()` in the same drain is taken
          # (skip-waiting "both active and waiting" hang).
          when :run_jobs then run_sw_job_events
          # What changes a client's control — the drain's claims and lifecycle phases — held for the window's next step, in
          # the order the workers made them, after the jobs ran (which may have taken what was held); its phases no claim
          # orders applied at once where nothing is held (`apply_controller_changes` below). And what is held now, which a
          # port or client message below waits on.
          when :hold
            held_before = controller_changes_held?
            sw_phases_ended(@worker_host.changes_hold(e, first))
          # A reaped SERVICE worker (posted by reap_worker, possibly from a worker thread): the activation-parking state it
          # can no longer satisfy, and the jobs waiting on it (sw_registry.rs `job_worker_gone_for_ruby`).
          when :sw_reaped
            h = e[:handle].to_i
            Native.sw_forget_activating(@sw_partition, h)
            retry_deferred_navigations
            sw_run(Native.sw_job_worker_gone(@sw_partition, h))
          # `skipWaiting()` — Try Activate again for the worker (the flag is host state, recorded before this marker was
          # even queued — sw_registry.rs `may_activate` reads it).
          when :sw_skip_waiting
            h = e[:handle].to_i
            sw_try_activate_worker(h)
            # (…one that events of the worker it is to replace still hold: its `skipWaiting()` is over all the same)
            ask_worker(h, {kind: 'sw_skip_waited'}) if Native.sw_try_activate_waiting(@sw_partition).include?(h)
          # A worker's extended-lifetime work drained to 0 — a successor parked in `waiting` may now activate (the
          # waitUntil half of Try Activate; the controllee half fires from unregister_client) — and a deferred
          # unregister's clear, which it may have held, tried first, as at a client's unload (unregister_client).
          when :try_activate
            try_clear_uninstalls
            sw_try_activate
          # A worker's port → the other end of its channel: a realm's, a worker's, or none yet (held for it — a client
          # decodes a transferred port in a client message after it). One posted after a claim is causally after it, as a
          # client message is: the claim taken effect first (claim-shared-worker-fetch's 'PASS', posted on a port once
          # `clients.claim()` resolved).
          when :port_msg
            apply_controller_changes if controller_changes_held? && (held_before || first)
            port_post(e[:end], e[:data])
          # A service worker → client message, to the realm of the client it names (`e[:handle]` the sending worker, so
          # its `source` is exact): a controlled IFRAME's, not the top window's (postmessage-to-client); a client gone,
          # or an id naming nothing we know, dropped, as a real browser discards a message to a gone client. One posted
          # after a claim is causally after it — `clients.claim()` sets each client's active worker before its promise
          # resolves — the claim taken effect first.
          when :sw_client_msg
            apply_controller_changes if controller_changes_held? && (held_before || first)
            @runtime.run_due_by(e[:at]) if e[:at]
            sw_client_message_route(e)
          # A worker's thread ended: its port ends closed, after what it posted on them (port_channels.rs `forget_worker`).
          when :ports_forget then Native.port_forget_worker(@session_partition, @window_number, e[:handle].to_i)
          # A controlled fetch's respondWith result → the pending fetch of the realm that issued it (fetch ids are
          # per-realm); a NEGATIVE realm id names a WORKER client (-worker handle, realmHooks.swInterceptFetch), whose
          # response rides its inbox; a realm of another window's by the session's number for it (`sw_realm_key`).
          when :fetch_response
            browser, realm = sw_window_realm(e[:realm_id])
            browser&.sw_fetch_answered(realm, 'swControllerFetchResponse', e[:fetch_id], [e[:resp], e[:spent].to_f, e[:took].to_f], {kind: 'sw_fetch_response', resp: e[:resp], spent: e[:spent].to_f, took: e[:took].to_f})
          # A streaming respondWith frame, in emission order (per fetch: start → chunk* → close/error), so the client
          # reassembles the body stream; the span from its head to its terminal frame kept open, so worker_terminate can
          # error a body its worker died mid-stream — before it is delivered, which runs the page: what it does at the
          # head, an abort, finds it open.
          when :fr_start, :fr_chunk, :fr_close, :fr_error
            @worker_host.stream_framed(verb, e[:handle].to_i, e[:realm_id].to_i, e[:fetch_id].to_i)
            browser, realm = sw_window_realm(e[:realm_id])
            browser&.sw_fetch_answered(realm, STREAM_FRAME_FNS[verb], e[:fetch_id], [e[:payload], e[:spent].to_f, e[:took].to_f], nil)
          # What the answers let go of. A reply to a broadcast or a message refreshes the message-wait budget
          # (drain_pending_message_reply), so the next reply in a sequence waits afresh instead of inheriting a spent
          # deadline — here, at the single delivery point, whichever drain path delivered it (hold_for_sw_fetch's too).
          when :released then @clock_holds.reset(ClockHolds::MESSAGE) if @worker_host.drain_released(*e)
          # A NESTED worker's messages: its Worker object lives in the PARENT worker's isolate, so they ride the parent's
          # inbox — taken at the time they were posted at, as a window's post to a worker is: the parent asked, the
          # window's step waiting on it (`worker_post_to_worker`), not as late as its next poll of real time (rvmod
          # `p_wrelT`).
          when :to_parent
            inbox = @workers.dig(e, :inbox) or next
            inbox.push({kind: 'nested_worker_msgs', events: first})
            @worker_host.worker_asked(e)
          # The rest go to the main realm, which fans out to frame realms; each fires from its OWN task, its checkpoint
          # before the next (HTML: the message event is fired from a queued task) — workers.js `deliverWorkerEvent`, the
          # batch handed over at once.
          when :to_owner then @runtime.call('deliverWorkerMessages', e)
          end
        end
        taken
      end

      # Window-first: what a service worker changes of its clients' control — its `clients.claim()`, a lifecycle phase (the
      # 'activate' one makes it the worker serving its scope) — is applied at a step boundary of the window's event loop
      # (V8Runtime#run_loop_step: `apply_controller_changes`), never by a read or a command of the host's that merely
      # drained the outbox. A worker runs on its own thread, so when its claim reaches the outbox is a matter of real time,
      # not of the window's: were a command's drain to apply it, a script that command runs at the same virtual time — one
      # appending a `<video>` whose fetch the claim would route — would find its client controlled or not as the thread
      # scheduler had it. Held, the command's script runs first, at the time it was issued, and the claim takes effect
      # with the window's next step: what a page reads of its control (its realm's `navigator.serviceWorker.controller`)
      # and what routes its fetches — the registry's record of its client's controller, both — move, at a time of the
      # window's. The spec allows either order against what the window does
      # meanwhile — the claim's controller change is a task queued from the worker's parallel steps — and this is the one
      # no machine's load can change. It does not against what the WORKER does after it: `clients.claim()` resolves only
      # once every client's active worker is set, so a message the worker posts to a client after it is causally later,
      # and the claim takes effect before that message is delivered (deliver_worker_messages).
      # The phases ride with the claims, in order, so a claim is in place before the 'activated' after it is observable
      # (the activation.https flake); a phase with no claim held before it is applied at once, as nothing of the window's
      # orders it. (…held by the engine as it takes a drain, which says what is applied at once: worker_delivery.rs
      # `changes_hold`)
      # The held ones, applied in the order they were held. (…a held one is work pending (`worker_drive_pending?`), which a settle
      # steps for)
      def apply_controller_changes
        held = @worker_host.changes_take
        return if held.empty?

        held.each do |claims, phases|
          apply_sw_claims(claims)
          sw_phases_ended(phases)
        end
        # A client a claim took was its old registration's controllee no more — which may let a worker waiting there
        # activate, or an unregistered registration clear, as a client's unload does (`unregister_client`): its
        # worker's own `sw_try_activate`, drained with the claim, came before it was applied.
        try_clear_uninstalls
        sw_try_activate
      end
      private def controller_changes_held? = @worker_host.changes_held?

      # clients.claim(): the claiming worker takes control of EVERY in-scope client — including
      # ones that never register()'d (an iframe built before the SW existed).
      # Processed BEFORE the phase markers below: the worker emits its activate-handler claim
      # ahead of its 'sw_phase', and the phase marker is what resumes the client-side
      # 'activated' step — a claim handled after it would let `wait_for_state(..., 'activated')`
      # resolve with the claimed frame's controller still unset (the activation.https flake).
      # Process LONGEST scope first: when nested-scope workers claim in the same drain, the deeper
      # registration must be installed before the shallower one runs, or a client the shallow claim
      # transiently seizes would fire a spurious extra controllerchange (a reload-on-controllerchange
      # page would double-fire). A worker claims only once active (workers.js `claim()`), which the
      # host's Activate step made it before telling it to fire activate (sw_registry.rs
      # `continue_activating`), so its scope is the registry's here — a claim of one whose
      # registration left the map since claims nothing. TRADEOFF: partition processing can't keep
      # both claim<phase and message<claim, so a worker's same-turn `client.postMessage(x);
      # clients.claim()` now delivers the claim's controllerchange BEFORE message x (these are
      # separate task sources in a real browser; no ordering contract is broken, but it inverts the
      # previous within-batch order).
      # An ACTIVATING worker's claim applies immediately too (claim is valid from state
      # 'activating'; fetch-waits-for-activate claims mid-activate and expects the client
      # controlled — its fetches then park on the activation, not the claim).
      # The claim IS the controller assignment, the registry's: each client whose matched registration this is controlled by
      # the claiming worker, each one whose controller that changed told (sw_registry.rs `claim`) — a window's realm, a
      # worker client through its inbox.
      # (…`claims` each its worker, ordered and scoped by the engine: sw_registry.rs `claim_order_for_ruby`)
      private def apply_sw_claims(claims)
        Native.sw_claim_order(@sw_partition, claims).each do |handle, scope|
          Native.sw_claim(@sw_partition, handle, scope).each {|key| sw_controller_told(key) }
        end
        # (…and each claim's promise resolved in its worker — every client's active worker set first, as §4.3.4 has it — one
        # that claimed nothing as well — at the time its clients changed hands)
        claims.each {|handle| ask_worker(handle.to_i, {kind: 'sw_told', fn: 'swClaimed', args: []}) }
      end

      # Workers finished a lifecycle phase (`phases` each `[worker, phase, ok]`), which their lifecycles wait for: 'install'
      # — its `ok` false, a rejected `waitUntil`, failing the version to redundant — and 'activate' (the claims held with it
      # applied first, so they are in place before the state is observable). The step that goes on from there is queued as
      # every step is: behind the `controllerchange` a claim queued in its clients, which a page hears before 'activated'.
      private def sw_phases_ended(phases)
        phases.each {|phase| sw_run(Native.sw_phase_ended(@sw_partition, *phase)) }
      end
      # …and one is activated, as the registry has it by now — new requests no longer park, its scope is served by it: what
      # waited for that goes on. The functional events Handle Fetch parked (fetch-waits-for-activate), the navigations
      # deferred, and a worker's script waiting on it, whichever window's worker it is (`worker_hop_controller`).
      private def sw_worker_activated(handle)
        sw_browsers.each {|b| b.worker_activation_out(handle) }
        flush_sw_deferred_fetches(handle)
        retry_deferred_navigations
      end

      def worker_timers_pending? = @worker_host.worker_timers_pending?
      # The ms until the soonest timer any live worker has parked (-1 = none) — a page waiting on a worker's `setTimeout`
      # waits on it as on its own (the WPT drain's parked-timer progress): the worker's clock follows the window's, so the
      # window moving on is what brings it due.
      def worker_next_timer = @worker_host.worker_next_timer

      def worker_pending? = worker_outbox_pending? || controller_changes_held? || @worker_host.owed?(OWED_ANY)
      private def worker_outbox_pending? = !@worker_host.outbox_empty? || !@sw_job_events.empty? || !@sw_realm_tells.empty?

      # The subset of worker pendings whose outbox reply is CONTRACTUAL (bcack / swack /
      # fetch_response are posted under `ensure`, so they arrive even when the worker-side
      # handler raises). Safe for settle to block a bounded wait on — unlike `POSTED`
      # (a plain postMessage that a listen-only worker never answers) or `BOOTING`.
      def worker_reply_pending? = @worker_host.owed?(OWED_REPLIES)

      # The message/broadcast subset of `worker_reply_pending?` — a swack (client→SW postMessage /
      # cross-isolate port message) or a bcack (BroadcastChannel post). `run_event_loop_frame` waits
      # on these WITHOUT holding the clock (drain_pending_message_reply); the SW-fetch pending is held
      # separately (hold_for_sw_fetch), so it's deliberately excluded here.
      def worker_message_reply_pending? = @worker_host.owed?(OWED_MESSAGES)

      # Worker work that must keep a drain loop ALIVE (run_event_loop_frame's `async`),
      # invisible to the JS event-loop probe: a worker mid-boot (its main script's fetch
      # included) or mid-handler, contractual replies owed, anything
      # already in the outbox, and — the race the counters alone miss — a delivered-but-
      # not-yet-processed message sitting in a live worker's INBOX (its thread needs a
      # GVL slice; between the delivery decrementing the pending counter and the worker
      # picking it up, every counter reads 0). Deliberately NOT the open-ended
      # `POSTED`: a listen-only worker holds that forever and would pin a drain
      # loop to its max-steps backstop.
      def worker_drive_pending?
        worker_outbox_pending? || controller_changes_held? ||
          worker_reply_pending? ||
          @worker_host.owed?(OWED_WORK) ||
          (!@workers.empty? && @worker_host.inbox_pending?)
      end
      # …and whether that work is under way on a worker's thread, or posted for the window to take — not where every worker
      # is parked on its empty inbox, nothing posted: what one owes then comes only as the window's time moves (a timer of
      # its own, a message a step sends), which a caller holding the window's clock for it would wait out its whole budget
      # for (the wpt_runner's hold; `hold_for_sw_fetch`'s rule).
      def worker_drive_under_way?
        parked = workers_parked?
        worker_outbox_pending? || controller_changes_held? || (!parked && worker_drive_pending?)
      end

      # ── Windows: window.open, hyperlink and form targets ──
      # A window of this window's browsing context group is a realm of this isolate (RealmWindow), its WindowProxy a
      # frame's kind; one opened without its opener a Browser of its own, which no script here reaches.

      # `window.open` choosing a new window (platform-globals.js `openNewWindow`), `made` as the engine says the host is to
      # make it (navigables.rs `windowOpen`: its opener, name and sandboxing, the URL it opens at, the base URL its
      # about:blank takes, whether its navigation sends no Referer, the size its features ask for, the activation it was
      # chosen with): its realm's number, or nil for one opened without its opener (Driver#open_script_window). Its
      # navigation's initiator the entry settings object's document, realm `source_realm_id`'s — the opener's own but where
      # another realm's script called its `open` — and its referrer, none for `noreferrer`.
      def open_child_window(opener_realm_id, made, source_realm_id)
        return nil unless @driver.respond_to?(:open_script_window)

        @driver.open_script_window(
          self,
          made,
          realm:          opener_realm_id.to_i,
          initiator:      source_realm_id.to_i,
          element_policy: made['noreferrer'] ? 'no-referrer' : ''
        )
      end

      # A `target=_blank`/named link/area activation from frame or window realm `realm_id` in THIS browser opens a new
      # top-level auxiliary window (`open_hyperlink_window`) named `name` ('' for `_blank`). `opener` is the link's
      # noopener's answer, `blob` an optional click-time blob snapshot, `activated` whether its window had transient
      # activation as it was followed.
      def open_aux_from_realm(url, opener, blob, name, link_policy, realm_id, activated)
        return unless @driver.respond_to?(:open_aux_window)
        open_hyperlink_window(
          resolve_document_url(url.to_s),
          name:           name,
          opener:         opener,
          link_policy:    link_policy,
          blob:           blob.is_a?(Hash) ? blob : nil,
          realm_id:       realm_id.to_i,
          user_activated: activated == true
        )
      end

      # Open an auxiliary window at its initial about:blank — one of this window's browsing context group, its opener the
      # document of realm `opener_realm_id` — as a realm in THIS browser's isolate, returning the new realm's context id
      # for `window.open` to wrap in a NATIVE WindowProxy: `popup.document` a real same-isolate Document, its listeners and
      # callbacks its own (Driver#open_realm_window).
      # (…its about:blank document's referrer its creator's URL, its origins, its base URL and its policy container its
      # creator's: HTML "create a new auxiliary browsing context and document" — document_init.rs `opener`)
      def open_window_realm(name: nil, opener_realm_id: 0)
        init = document_init('about:blank', opener: opener_realm_id.to_i, content_type: 'text/html')
        realm = @runtime.create_window_realm(
          '', '',
          window_name: name,
          opener_id:   opener_realm_id,
          viewport:    screen_size,
          group:       @runtime.window_group(opener_realm_id),
          init:        init
        )
        # (…and its opener policy its creator's top-level document's, where it takes it)
        window_history(realm)&.opener_policy = inherited_opener_policy(opener_realm_id) if realm
        realm
      end

      # …and the navigation it was opened for, to `url`, by the document of realm `initiator` — planned for the window as
      # `open()`'s script runs, or as a hyperlink is followed (location_navigation.rs `navigateFrom`), its source snapshot's
      # activation `activated`: whether that document's window had it before the new window consumed it — under the
      # referrer policy `policy`, a hyperlink's ('' for the document's).
      def plan_window_realm_navigation(realm, url, initiator, activated, policy = '')
        window_history(realm).opening = true
        @runtime.realm_call(realm, 'navigateFrom', url.to_s, initiator.to_i, policy, activated)
        window_history(realm)&.opened
      end

      # …or, opened at about:blank — `url`, a fragment of it its own; none for '' — its initial about:blank at that URL (HTML's
      # window open steps: the URL and history update steps in place of a navigation), the initial one still, but whose Window
      # the next document has none of (document_init.rs `keeps_window`).
      def initial_document_at(realm, url)
        @runtime.realm_call(realm, 'windowOpenedBlank')
        @runtime.realm_call(realm, 'updateLocation', url.to_s) unless url.to_s.empty? || url.to_s == 'about:blank'
      end
      # ── The windows `window.open` made in this isolate, as the driver addresses them (RealmWindow) ──
      # The realm of the document window `key` shows now — the one its first document's was, a navigation's after each
      # (navigables.rs `windowRealmOf`) — none for one gone: closed by a script or the user, its realm
      # discarded with its page's (`dispose_frame_realms`).
      # …as `[realm, closing, gone]`: whether its close was asked (a script's `close()`, its close a task to come) or ran
      # (window.js `windowState`).
      def window_realm_state(key)
        realm = window_realm_made(key) or return [nil, true, true]
        state = @runtime.realm_call(realm, 'windowState').to_i
        [(realm unless state == 2), state.positive?, state == 2]
      end
      # …which changes only as a window of this isolate is made, navigated, closed or let go of: the generation that
      # counts those (v8_runtime.rb `window_realms_changed`), its RealmWindow's cache key.
      def window_realm_gen = @runtime.window_gen
      def window_realms_changed = @runtime.window_realms_changed
      private def window_realm_made(key) = @runtime.window_realm(key)
      # Its URL and its title: its document's.
      def window_realm_url(realm)   = @runtime.realm_url(realm)
      def window_realm_title(realm) = @runtime.realm_call(realm, 'documentTitle').to_s
      # The user's navigation of it (Capybara's `visit` in it): a new document at `url`, no document its initiator.
      def visit_window_realm(realm, url)
        navigate_window_realm(realm, 'location', [url.to_s, replaces_entry?(nil, realm, url), nil, nil, nil, true, nil], by_user: true)
        settle
      end
      # …and its reload (Capybara's `refresh`).
      def refresh_window_realm(realm)
        navigate_window_realm(realm, 'reload', [true, nil], by_user: true)
        settle
      end
      # …and a traversal of its session history (`go_back` / `go_forward`): `traverse_history`.
      # …and its viewport (`resize_to`), its resize steps run: as the page's (`set_viewport`), in its realm.
      def window_realm_viewport(realm) = @runtime.realm_call(realm, 'viewportSize').map(&:to_i)
      # …and the response its document was made of, `[status, headers]` — one no response made, 200: what Capybara's
      # `status_code` and `response_headers` read of it, as the page's (`record_response`), let go of with its realm
      # (`frame_realm_disposed`).
      def window_realm_response(realm) = @window_responses&.[](realm) || ABOUT_BLANK_RESPONSE
      private def window_document_responded(realm, response) = (@window_responses ||= {})[realm] = response
      # The window manager's focus: given to the window of realm `realm` (nil: the page's) as the driver switches to it,
      # or taken from this isolate's windows for one of another (focus_update.rs `systemFocusHere` / `systemFocusAway`);
      # and whether one of them has it.
      def take_system_focus(realm = nil) = @runtime.realm_call(realm, 'systemFocusHere')
      def lose_system_focus              = @runtime.realm_call(nil, 'systemFocusAway')
      def system_focus?                  = !@runtime.realm_call(nil, 'focusChain').empty?
      def set_window_realm_viewport(realm, w, h)
        invalidate_find_cache
        @runtime.realm_call(realm, 'setViewport', w.to_i, h.to_i)
        @runtime.realm_call(realm, 'rebuildCascade')
        @runtime.realm_call(realm, 'resizeSteps')
        @runtime.realm_call(realm, 'mediaQuerySteps')
        nil
      end
      # …and its close by the user (Capybara's `Window#close`): its document unloaded and its browsing context discarded
      # at once (window.js `closeWindowNow`), then its realms — its document's, its frames' — let go of.
      # (…`may_close?` first: its page asked, as the page's — Browser#may_close?)
      def window_realm_may_close?(key) = (realm = window_realm_made(key)).nil? || @runtime.realm_call(realm, 'promptToUnload') != false
      def close_window_realm(key)
        realm = window_realm_made(key) or return
        invalidate_find_cache
        @runtime.realm_call(realm, 'closeWindowNow')
        discard_window_realm(key)
      end
      # …and, closed by a script whose task discarded it, let go of: its realms disposed (none while a script of this
      # isolate's is on the stack — the driver's between calls, `window_busy?`).
      def discard_window_realm(key)
        realm = window_realm_made(key) or return
        @runtime.dispose_frame_realm_tree(realm)
      end
      # Its top-level traversable: its session history, and what it was made with.
      def window_traversable(realm) = window_history(realm)
      # …of window realm `realm`, whose navigation response left its browsing context group for a
      # Browser of its own (Driver#move_window_to_new_group) — kept by the switch, which replaces the browsing context, not
      # the traversable: its session history, its target name, its session storage, the sandboxing its documents are made
      # with — handed over (navigables.rs `release_window_history`): the handle that owns it from now on.
      def hand_over_window_traversable(realm)
        history = window_history(realm) or return
        @runtime.realm_call(realm, 'releaseWindowHistory')
        history.own!
        history
      end
      # …and the document that response makes, made by this window — a Browser of its own, its first — at `url`: the
      # response's status and headers, its body, and what the navigation made of it (`made`, commit_window_navigation's: the
      # Referer its request sent, and its origin, `null` an error document's — a new opaque one — its
      # Content-Security-Policy and Refresh the response headers' own, as the page's commit reads them). Its entry is in
      # the window's session history already, as the navigation committed it (navigation_commit.rs).
      # (…`traversable` the window's, kept across the switch: its session history and its session storage this one's)
      # (…`made[:content_type]` the type it is made as, which its body may have said: mime.rs `load`; `made[:blob]` the blob a
      # `blob:` URL's document is made of, its type its document's: `boot_blob_document`; an
      # about:blank one's its initiator's origin and base URL, as the page's takes them: `navigate`; a replay's
      # classic history API state the traversable's, as the page's: `boot_response_into_ctx`)
      def adopt_navigation_response(url, response, body, made, traversable: nil)
        if traversable
          Native.storage_clear(@session_storage)
          @session_history = traversable
          @session_storage = traversable.session_storage
        end
        blob = made[:blob]
        return boot_blob_document(url, blob[:bytes], blob[:type], coop_switch: true, referrer: made[:referrer], **made[:init]) if blob

        self.page_url = url.to_s
        boot_response_into_ctx(body.to_s, response, referrer: made[:referrer], coop_switch: true, client_id: made[:client_id], **made[:init])
      end

      # Whether the window of realm `realm_id`'s document has transient activation now, unconsumed: the source snapshot of
      # a navigation its document begins of another window (HTML's "has transient activation").
      def source_activated?(realm_id)
        @runtime.realm_call(realm_id.to_i, 'sourceActivation') == true
      rescue StandardError
        false
      end

      # `close()` of this window's page by its script (HTML's Window `close()`, whose checks — one script-closable — are its
      # traversable's: session_history.rs `ask_close`): set closing at once, which its `closed` reports, its close a task
      # of its own event loop (`take_window_tasks`) and its discard the driver's after (Driver#reap_closed_windows). None
      # of the session's primary window, which no script closes — its `closed` false, its document not unloaded — where
      # HTML makes one whose session history has one entry closable (CLAUDE.md's justified gap: Driver#primary_window?).
      def script_close
        return if @driver.respond_to?(:primary_window?) && @driver.primary_window?(self)

        @session_history.ask_close
      end

      # The page asked whether it may be unloaded as a navigation of it begins (HTML "navigate" — a reload's too — "check
      # if unloading is canceled"), as a traversal applies its step (`traversal`), or as its close runs (HTML "definitely
      # close"): `beforeunload` at its document, then at its frames' documents, its unload counter raised while each runs
      # (dom-nodes.js `promptDocumentToUnload`). Whether it may: false where the user declined the prompt a handler asked
      # for — the driver's dialog policy the user (`handle_modal`: confirmed, but in a `dismiss_confirm` block) — which
      # stops the navigation, the traversal or the close (HTML "navigate", "apply the history step", "definitely close").
      # (…asked of no page nothing has touched, which has no handler to ask: V8Runtime#page_untouched?)
      # (…`url` what a navigation of it goes to, for its document to go on loading where that is a `mailto:` one)
      def prompt_page_to_unload(traversal: false, url: '')
        @runtime.call('promptToUnload', traversal, url) unless @runtime.page_untouched?
      rescue StandardError
        nil
      end
      # The document-teardown pair (pagehide+unload), this window AND its nested
      # frames, its own first — fired as a navigation replaces the page's document
      # (`boot_response_into_ctx`), and by the Driver before an explicitly-closed aux
      # window's VM is parked/disposed (redirect-keepalive "[new window][unload]").
      # (…at no page nothing has touched, where nothing listens)
      # (…`closing` as its window closes: unload_walks.rs `Teardown`) Returns whether its handlers began a navigation as it
      # hid (navigation_plan.rs `plan_hidden`).
      def fire_document_teardown(closing: false)
        @runtime.call('fireWindowUnloadDeep', closing) unless @runtime.page_untouched?
      rescue StandardError
        nil
      end

      # Whether another window of the session, or a worker of this one, posted to a BroadcastChannel or changed a storage
      # area since this window last took its mail (`deliver_window_messages`).
      def window_message_pending? = @mailbox.pending?
      # Whether something was asked of another window of the session (`window_asked?`) that can be taken now, which this
      # window's step takes for it — any while that one is not busy (`take_window_tasks_in_background`).
      private def window_tasks_takeable?
        Native.window_tasks_pending && session_windows.drop(1).any? {|b| b.window_asked? && !b.window_busy? }
      end

      # Whether something was asked of this window — the navigation it was opened for, its close (session_history.rs
      # `Asked`) — that it has yet to take. The process's count first, which takes no lock.
      def window_asked? = Native.window_tasks_pending && @session_history.asked?

      # A window whose own call is on the stack — a navigation of it in flight, or a task asked of it being taken — which
      # begins no navigation, no close asked of it until that returns, nor is discarded.
      def window_busy? = @navigating == true || @taking_window_tasks == true
      private def taking_window_tasks
        was, @taking_window_tasks = @taking_window_tasks, true
        yield
      ensure
        @taking_window_tasks = was
      end

      # What was asked of this window, taken as tasks of its own event loop while it is not busy: its close, else the
      # navigation it was opened for, which a close leaves none of (session_history.rs `ask_close`).
      # Taken as this window's own step takes its tasks, or, one not the active window, as the active one's takes them
      # (`take_window_tasks_in_background`); none once its close ran.
      def take_window_tasks
        return 0 if @taking_window_tasks || !window_asked?

        taking_window_tasks { take_window_tasks! }
      end
      private def take_window_tasks!
        return 0 if discard_due? || @navigating
        if @session_history.take_close
          close_steps
          return 1
        end
        consume_planned_navigation ? 1 : 0
      end

      # A window not the active one, which no step of its own runs: what was asked of it taken, and the tasks that queues
      # that are due run (`maxMs: 0`) with what they leave to do, as a background tab's would.
      def take_window_tasks_in_background
        return 0 if window_busy? || !window_asked?

        taking_window_tasks {
          n = take_window_tasks!
          unless closing?
            r = @runtime.run_loop_step(0, SETTLE_MAX_ITER_TASKS, yield_on_gen: false)
            @find_cache_dirty = true if r['dirtied'] || r['fired'].to_i > 0
            drain_task_intents
          end
          n
        }
      end

      # The tasks of this isolate due now run, with what they leave to do — the close of a window `window.open` made in it
      # that its script asked for, its own task (window.js `close`), which the driver takes as it is between calls
      # (Driver#reap_closed_windows) as it takes another Browser's (`take_window_tasks_in_background`).
      def run_due_tasks
        return if window_busy?

        r = @runtime.run_loop_step(0, SETTLE_MAX_ITER_TASKS, yield_on_gen: false)
        @find_cache_dirty = true if r['dirtied'] || r['fired'].to_i > 0
        drain_task_intents
      end

      # HTML "close a top-level traversable", the task a `close()` queued (Driver#script_close_window): its page asked
      # whether it may be unloaded, its document unloaded — `pagehide` and `unload`, its frames' with it — and its
      # traversable closed, none of the session's windows reaching it after (Driver#window_entries), its browser due to be
      # discarded, which the driver does between calls (Driver#reap_closed_windows), none of this window's on the stack.
      # (…none where the user declines to unload its page — HTML "definitely close" returns — the window open still and
      # closing no more: `closed` false again, a `close()` asked again, as Chrome 157 has it (measured 2026-11-19), where
      # the text leaves "is closing" set — whatwg/html#12969, the bug that is)
      private def close_steps
        return @session_history.keep_open if prompt_page_to_unload == false

        close!
      end
      # …whether the user's close of it may go on (Capybara's `Window#close`, Driver#close_window): its page asked, as a
      # browser asks as its tab closes — none closed where the user declines.
      def may_close? = prompt_page_to_unload != false
      # …and that close: its document unloaded and its traversable closed at once (HTML "close a top-level traversable"),
      # what a window its script opened reads of its opener after (navigables.rs `opener_now`).
      def close!
        fire_document_teardown(closing: true)
        @session_history.close!
      end
      # …and, its window closed while windows `window.open` made in its isolate are open still — whose host it is kept
      # as (Driver `@hosts`) — its page's document destroyed (HTML "destroy a document"): its realm and its frames'
      # discarded, no task of theirs run again — its timers, its listeners, its observers, its channels (window.js
      # `discardRealms`) — the windows it made stepped by its event loop still.
      def destroy_page
        @runtime.call('discardRealms', @runtime.page_realm_tree)
      end
      # Whether its close ran, the window to be discarded.
      def discard_due? = @session_history.closed?
      # Whether its close was asked (HTML "is closing") — or it closed.
      def closing? = @session_history.closing?

      # The navigation this window was opened for (Driver#navigate_window, a form's submission that opened it:
      # session_history.rs `Planned`), taken: begun with the source snapshot taken there — the document that began it as
      # the initiator, the Referer it sends and its policy container with it, the activation it had. A blob: one's document loaded from the
      # blob its URL resolved to as the source parsed it — a network error where none; a POST one's posted, from the
      # form's document's origin.
      private def consume_planned_navigation
        planned = @session_history.take_planned or return false
        url     = planned[:url]
        made    = {initiator: planned[:initiator], user_activated: planned[:activated]}
        # (…a form's Referer its document's as its task runs, past the one that submitted it: `open_form_window`)
        referrer, @submission_referrer = @submission_referrer&.call, nil
        made[:initiator] = made[:initiator].merge(referrer: referrer) if referrer
        if (blob = planned[:blob])
          fail_blob_document(url) unless @driver.respond_to?(:load_blob_document) && @driver.load_blob_document(self, url, *blob)
        elsif url.match?(/\Ablob:/i)
          # (…one whose URL the source's store resolved to no blob — revoked before it asked — a network error)
          fail_blob_document(url)
        elsif (post = planned[:post])
          navigate(url, post: post, **made)
        else
          visit(url, replace: planned[:replace], **made)
        end
        true
      end

      # What was asked of the session's other windows, which no step of their own takes while this one is the active
      # window (`take_window_tasks_in_background`): none while a navigation of this one is in flight, nor from within a
      # task being taken, which a navigation it runs may reach. (…nor, once, ahead of a task of this window's already due:
      # a pop-up's navigation this window's script planned answers no sooner than a network fetch would, after its
      # `setTimeout(…, 0)` — the settle's next step runs that, the next delivery takes the navigation — a page always due
      # starving none: `@asks_deferred`)
      private def deliver_asked_tasks
        return 0 if @taking_window_tasks || !Native.window_tasks_pending

        taking_window_tasks {
          next 0 if @navigating || defer_asks_once?

          ask_of_page_plan if window_tasks_takeable?
          session_windows.drop(1).sum(&:take_window_tasks_in_background)
        }
      end
      private def defer_asks_once?
        @asks_deferred = !@asks_deferred && @runtime.next_timer_delay_ms.zero?
      end

      # What crossed to this window — what was asked of the session's other windows taken, and this window's mail: the
      # BroadcastChannel posts and the `storage` events of the other windows and its workers, each queued as a task of
      # the realm it is for (window_mail.rs `mailTake`), which the event loop's next step runs — and another window's
      # post relayed to this window's workers: the session's service workers, which this window hosts (`sw_host`), hear
      # every window's posts so.
      def deliver_window_messages
        n = deliver_asked_tasks
        return n unless @mailbox.pending?

        taken, *posts = @runtime.call('takeWindowMail', !@workers.empty?)
        posts.each_slice(3) {|name, data, key| broadcast_to_workers(name, data, key) }
        n + taken.to_i
      end

      # A BroadcastChannel post relayed to this window's workers — each an isolate on a thread of its own, reached by
      # its thread-safe inbox — of the storage key `key` (realm_location.rs `storage_key_text`: top-level site and
      # origin key, an opaque one's a token), which each matches on. Which workers take it is the engine's
      # (worker_records.rs `broadcast_receivers`: all whose threads run, but `except`, the one that posted it): whether
      # one listening on its name was asked. (…its other destinations, this isolate's channels and the other windows',
      # are the engine's too: broadcast_channels.rs `bcPost`)
      def broadcast_to_workers(name, data, key, except: nil)
        handles, asked = @worker_host.broadcast_receivers(name.to_s, except)
        workers = @workers
        handles.each do |h|
          # (…one between its record and its registry entry — being made, or dropped — takes none, and owes no reply)
          next @worker_host.release(WorkerHost::BROADCAST, 1) unless (worker = workers[h])

          worker[:inbox] << {kind: 'broadcast', name: name.to_s, data: data, origin: key}
        end
        asked
      end
      # …and one a worker of this window posted (`handle`, whose outbox this thread drains): relayed to the window's
      # other workers, and put in the mail — this window's, for its isolate's channels, and the session's other
      # windows' (window_mail.rs `WindowMailbox#broadcast`), at the time this window's clock reads, which its workers
      # follow.
      def broadcast_from_worker(handle, name, data, key)
        broadcast_to_workers(name, data, key, except: handle)
        @mailbox.broadcast(name.to_s, data.to_s, key.to_s, clock_date)
      end

      # ── Image loads ─────────────────────────────────────────────────
      #
      # Fetch + decode an `<img>` resource (image_requests.rs "update the image data") to an RGBA bitmap for the painter and
      # the drawImage / createPattern surface (the decode is csim_native's, memoized by content: see `@@image_cache`) —
      # made now, on this thread, as a script's fetch is, its server's sleeps counted rather than moving the clock
      # (`SleepHook`: the slot's `:csim_server_slept`): `'slept'`, the virtual ms after the request began its response
      # lands at, the engine's to queue its task for. Returns {'width','height','refId', 'slept', …} — the pixels ride the
      # transfer registry, a FRESH stash per call, since `fetchTransfer` consumes the entry — or nil when the resource
      # can't be fetched or decoded (the caller fires `error`). A scheme with no host-side reader returns
      # {'unsupported' => true}, which the caller takes for broken too — a blob: one it never asks for, reading the blob
      # from the VM's own store.
      # Its request the engine's `plan` (subresource_plan.rs) for realm `realm`'s document: a CORS one (a `crossorigin`
      # <img>) fails on a cross-origin response without a matching Access-Control-Allow-Origin.
      def image_fetch(url, plan, realm: nil)
        key = resolve_against_current(url.to_s)
        return nil unless key.is_a?(String)

        counted_fetch do
          Thread.current[:csim_image_meta] = nil
          cors, credentials, client = planned_request(plan, realm)
          entry = cached_image(key, cors, credentials, client: client)
          if entry == :unsupported then {'unsupported' => true}
          elsif entry then image_payload(entry, Thread.current[:csim_image_meta])
          else undecodable_image_result
          end
        end
      end
      # …what the block answers — a subresource's fetch made now, on this thread — with `'slept'`, the time its server took
      # (`server_timed_sleeps`: counted rather than moving the clock, as a script fetch's are), the engine landing its
      # response that far after the fetch began — and excused from the script time the page's clocks read
      # (`agentExcuse`), the real time they took being none of the page's. Nil stays nil.
      private def counted_fetch
        answer, slept = server_timed_sleeps { yield }
        @runtime.call('agentExcuse', slept) if slept.positive?
        answer&.merge('slept' => slept)
      end

      # …and one made on a thread of its own (an http(s) image's: image_requests.rs `begin_host_fetch`), its server's real
      # time spent beside the page's script and the other images', as a browser fetches a page's images at once: the
      # number its result is kept under until its realm takes it (`deliver_image_fetches`), or 0 for a URL that resolves
      # to none. Its server's sleeps counted in the thread's slot (`SleepHook`), its result landing that far after `began`
      # — the event loop's clock as it began, the first of its flight's — however soon the thread is done. One flight per
      # request identity among the documents: a frame's image joins its page's, landing as far after the flight's
      # beginning as its server took (its own, where it joined late: its landing never before its begin). A document's own
      # images of one URL are the engine's to join (image_requests.rs `join`): what it asks for again here is a new request.
      # Two of one URL and different identities — a frame's referred by another document, a CORS one beside a no-cors one —
      # are made one after the other, as a browser's HTTP cache has the second wait for what the first stores: a cacheable
      # image is one request to the server (Chrome 159 and Firefox 162, 2026-12-28), landing no sooner than the first — whose
      # time is behind another's own too. One nothing waits for any more, aborted or its page left, is waited for by none:
      # an aborted fetch is over, as Firefox has it, where Chrome's no-cors image joins it.
      def image_fetch_start(url, plan, realm, began)
        key = resolve_against_current(url.to_s)
        return 0 unless key.is_a?(String)

        cors, credentials, client = planned_request(plan, realm)
        flight  = [key, cors, credentials, client]
        earlier = @image_fetch_lock.synchronize { @image_fetch_latest[key] }
        earlier = nil unless earlier && image_fetch_awaited?(earlier)
        @image_fetch_lock.synchronize do
          id = (@image_fetch_seq += 1)
          if (slot = @image_fetch_flights[flight]) && slot[:realm] != realm
            @image_fetch_results[id] = slot
            next id
          end
          slot = {
            realm:    realm,
            key:      key,
            earlier:  earlier,
            began:    began.to_f,
            started:  Process.clock_gettime(Process::CLOCK_MONOTONIC),
            slept:    0.0,
            given_up: nil,
            done:     false,
            result:   nil
          }
          @image_fetch_flights[flight] = slot
          @image_fetch_latest[key]     = slot
          @image_fetch_results[id] = slot
          spawn_app_request_thread do
            Thread.current.thread_variable_set(:csim_server_slept, slot)
            waited = earlier ? @image_fetch_lock.synchronize { image_fetch_turn(slot) } - slot[:began] : 0
            next if slot[:given_up]

            slot[:result] = image_fetch_result(key, cors, credentials, client)
            slot[:slept] += waited if waited.positive?
          rescue StandardError
            slot[:result] = nil
          ensure
            # (…`ensure`: a kill or an escaping error must not strand the slot unfinished, holding a visit's wait)
            @image_fetch_lock.synchronize do
              image_fetch_unlisted slot
              slot[:done] = true
              # (…what it waited for let go of, but where one waiting for it, given up, is to wait for that)
              slot[:earlier] = nil unless slot[:given_up]
              @image_fetch_done.broadcast
            end
          end
          id
        end
      end
      # Wait for the fetch of the URL ahead of `slot`'s — past one given up, for the one ahead of that — or `slot` given up:
      # when it was over, on the event loop's clock. (Under the lock.)
      private def image_fetch_turn(slot)
        earlier = slot[:earlier]
        over    = 0.0
        while earlier && !slot[:given_up]
          if earlier[:given_up]
            over    = [over, earlier[:given_up]].max
            earlier = earlier[:earlier]
          elsif earlier[:done]
            return [over, earlier[:began] + earlier[:slept]].max
          else
            @image_fetch_done.wait(@image_fetch_lock)
          end
        end
        over
      end
      # `slot` no flight another document joins, nor the one the next of its URL waits for — which is the one ahead of it
      # still under way, if any. (Under the lock.)
      private def image_fetch_unlisted(slot)
        @image_fetch_flights.delete_if {|_, its| its.equal?(slot) }
        return unless @image_fetch_latest[slot[:key]].equal?(slot)

        earlier = slot[:earlier]
        earlier = earlier[:earlier] while earlier && earlier[:given_up]
        if earlier && !earlier[:done]
          @image_fetch_latest[slot[:key]] = earlier
        else
          @image_fetch_latest.delete(slot[:key])
        end
      end
      # Image fetch `id` aborted at `now`, on the event loop's clock: its result no one's, and, where no other document joined
      # it, it is over for those waiting for it — its request not made, where it was waiting itself (image_requests.rs
      # `abort_fetch`).
      def image_fetch_abort(id, now)
        @image_fetch_lock.synchronize do
          slot = @image_fetch_results.delete(id)
          next if slot.nil? || slot[:done] || @image_fetch_results.any? {|_, its| its.equal?(slot) }

          slot[:given_up] = now.to_f
          image_fetch_unlisted slot
          @image_fetch_done.broadcast
        end
        nil
      end
      # The thread-side body: everything but the transfer stash (engine-affine, made at delivery on the main thread).
      private def image_fetch_result(key, cors, credentials, client)
        Thread.current[:csim_image_meta] = nil
        entry = cached_image(key, cors, credentials, client: client)
        return {'unsupported' => true} if entry == :unsupported
        return undecodable_image_result unless entry

        {entry: entry, meta: Thread.current[:csim_image_meta], fresh_until: image_fresh_until(key)}
      end
      # Until when the HTTP cache keeps its response to `key` fresh for whatever document asks, in seconds since the epoch: 0 for
      # one it has none of, or one that varies.
      private def image_fresh_until(key)
        stored = @http_cache.lookup(key)
        stored.nil? || stored.varies? ? 0.0 : stored.fresh_until
      end
      # Whether an image fetch's result is still to be taken: its thread at work, or done and not yet delivered.
      def image_fetches_pending?
        !@image_fetch_results.empty?
      end
      # …and whether anything waits for one still, or for that of `slot` alone: no image aborted since, nor of a page left.
      def image_fetches_awaited? = @image_fetch_results.any? {|id, _| @runtime.call('imageFetchAwaited', id) }
      private def image_fetch_awaited?(slot)
        @image_fetch_results.any? {|id, its| its.equal?(slot) && @runtime.call('imageFetchAwaited', id) }
      end
      # Hand each finished image fetch to the realm that began it (`imageFetchRealm`): `{…record, slept, began}`, its bitmap
      # stashed for transfer now — an id no realm has (its page went) dropped, its bitmap reclaimed. The number delivered.
      def deliver_image_fetches
        return 0 if @image_fetch_results.empty?

        finished = @image_fetch_lock.synchronize { @image_fetch_results.select {|_, slot| slot[:done] }.each_key {|id| @image_fetch_results.delete(id) } }
        finished.each do |id, slot|
          payload = image_result_payload(slot[:result])
          payload = payload.merge('slept' => slot[:slept], 'began' => slot[:began]) if payload.is_a?(Hash)
          consumed = begin
            rid = @runtime.call('imageFetchRealm', id).to_i
            if rid.zero? then @runtime.call('applyAsyncImage', id, payload) == true
            elsif rid.positive? then @runtime.realm_call(rid, 'applyAsyncImage', id, payload) == true
            end
          rescue StandardError
            false
          end
          next if consumed || !payload.is_a?(Hash)

          transfer_buffer_fetch(payload['refId']) if payload['refId']
          transfer_buffer_fetch(payload['refIdP3']) if payload['refIdP3']
        end
        finished.size
      end
      # Block until an image fetch's thread is done (or `deadline`, the monotonic clock's), delivering what finished: what
      # a visit whose document's load waits on one does — the one real wait for them, the wall time of the slowest.
      def await_image_fetch(deadline)
        @image_fetch_lock.synchronize do
          until @image_fetch_results.empty? || @image_fetch_results.each_value.any? {|slot| slot[:done] }
            left = deadline - Process.clock_gettime(Process::CLOCK_MONOTONIC)
            break if left <= 0

            @image_fetch_done.wait(@image_fetch_lock, left)
          end
        end
        deliver_image_fetches
      end
      # Keep the virtual clock from outrunning the image fetches in flight: before it moves `ms` on, wait for their threads
      # — each result delivered as it is done, landing at its own time on the clock (an image its server takes 100 ms over
      # loads before a 700 ms timer, as in a browser) — for whatever of those `ms` real time has not passed since the clock
      # last moved: a test's `sleep` or a polling matcher's wait spent it already, and pays none of it twice. No wait with
      # none in flight; the visit's wait for the ones its load waits on is whole (`await_document_load`).
      def pace_image_fetches(ms)
        now = Process.clock_gettime(Process::CLOCK_MONOTONIC)
        since = @clock_moved_at ? now - @clock_moved_at : 0.0
        @clock_moved_at = now
        return unless image_fetches_pending?

        # (…what finished meanwhile — over a `sleep`, say — taken first, whatever is left to wait: it lands in turn inside
        # the step, ahead of the timers due after it)
        deliver_image_fetches
        deadline = now + [(ms / 1000.0) - since, 0.0].max
        await_image_fetch(deadline) while image_fetches_pending? && Process.clock_gettime(Process::CLOCK_MONOTONIC) < deadline
        @clock_moved_at = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      end
      # Shape a thread result into what `imageFetchLand` reads, stashing the bitmap for transfer HERE, on the main thread,
      # only for results that actually deliver.
      private def image_result_payload(r)
        return nil if r.nil?
        return r unless r.is_a?(Hash) && r.key?(:entry)

        image_payload(r[:entry], r[:meta]).merge('freshUntil' => r[:fresh_until])
      end

      # A response that arrived but is no image: the element is broken, the resource was still
      # fetched — its Resource Timing entry carries the real status and size.
      private def undecodable_image_result
        meta = Thread.current[:csim_image_meta]
        meta ? {'broken' => true, 'meta' => meta} : nil
      end

      # ── Script fetches ──────────────────────────────────────────────
      #
      # A script's fetch as "prepare the script element" begins it — an inserted script's, the parser's `async` and `defer`
      # ones, a module script's graph's entry (script_fetch.rs) — made now, on this thread, the requests the server sees in
      # the order their fetches began: the network's answer to `url` as the engine's `plan` requests it for realm `realm`'s
      # document, or, its `document`'s (a parser's script, `docToken`), the asset cache's — `[text, facts, bytes]`
      # (`external_asset_response`), answered at once where a memo has it, `referrer` the one it names of its own. Filed as
      # slot `id`, the engine's number for it, by which it takes its answer (`script_fetch_take`) as it lands: how long its
      # server took, the virtual milliseconds after `began` it lands at; nil for a URL that resolves to none.
      # (…the Cookie its request sends the jar's as it is made, the Set-Cookie its responses bring stored as it lands, when
      # Fetch processes its headers in this model — `script_fetch_take` — a redirect's sent with its next hop all the same:
      # `attach_cookies`)
      # (…the time its server took is its sleeps — `SleepHook` counts them in the slot, its `:csim_server_slept`, rather than
      # moving the clock — which the event loop lands it that far after it began by)
      # (…and one the document's same request under way already shares that one's slot, as a modulepreload's takes it, the
      # rest of its server's time its own: `asset_request`)
      # (…a slot a Hash of its own and nothing more per script — no Proc, no key Array: one is begun per script of a page)
      # (…`excuse`, a parser-blocking script's, whose request's work is the page's time: the sleeps of its server this
      # request made counted none of it — the virtual clock's to show — and none of one whose flight it joined)
      def script_fetch_start(url, realm, plan, document, referrer, began, id, excuse: false)
        realm = realm.to_i
        if document
          mode, credentials, policy, dest = request_of_plan(plan)
          request = asset_request(url, document, realm, policy, referrer: referrer.to_s.empty? ? nil : referrer, dest: dest, mode: mode, credentials: credentials, joins: false)
          return held_text_answer(request, dest) unless request.is_a?(AssetRequest)

          slot, wait = asset_slot(request, document, began, id)
          return wait if wait
        else
          slot = {began: began.to_f, slept: 0.0, cookies: nil, request: nil, url: url, plan: plan, realm: realm}
          script_fetch_make(slot)
          @script_fetches[id.to_i] = slot
        end
        @runtime.call('agentExcuse', slot[:slept]) if excuse && slot[:slept].positive?
        slot[:slept]
      end
      # …the slot of an asset's request (`asset_request`) for its `document`, filed as `id`, and — one of the same request
      # under way for the same document shared, one fetch — what is left of its server's time past the joiner's own beginning,
      # none of it where it has passed (nil for a slot made now).
      # (…the fetch under way its document's memo's to know of, by the slot it was filed as: http_cache.rs `DocumentMemos`)
      private def asset_slot(request, document, began, id)
        if (slot = @asset_memos.flight(document.to_i, request.memo_key)&.then {|flying| @script_fetches[flying] })
          @script_fetches[id.to_i] = slot
          return [slot, [slot[:began] + slot[:slept] - began.to_f, 0.0].max]
        end

        slot = {began: began.to_f, slept: 0.0, cookies: nil, request: request, document: document.to_i, realm: request.realm, id: id.to_i}
        @asset_memos.fly(document.to_i, request.memo_key, id.to_i)
        script_fetch_make(slot)
        @script_fetches[id.to_i] = slot
        [slot, nil]
      end
      # A module's fetch as its graph begins it (module_map.rs `H_MODULE_START`): HTML "fetch a single module script" — a
      # CORS request of the module type's destination (a JSON module's `json`, a CSS module's `style`, a text module's
      # `text`), referred by `referrer` (the referring module's base URL; nil: its client), the credentials mode and referrer
      # policy of its graph's `plan` — made now, filed as slot `id` (`script_fetch_start`'s), answered as it lands
      # (`module_fetch_take`): from a controlling service worker's `fetch` event (`sw`, the module's worker context:
      # subresource-host.js `moduleWorkerContext`), any other through the asset cache — its document's module map's memo,
      # which a modulepreload's fetch fills — on the network. How long its server took, the virtual milliseconds after
      # `began` it lands at; nil for a URL that resolves to none.
      def module_fetch_start(url, realm, plan, document, referrer, type, began, id, sw)
        realm    = realm.to_i
        url      = url.to_s
        referrer = nil if referrer.to_s.empty?
        dest     = Native.module_destination(type.to_i)
        # (…a controlling service worker's asked as it lands, as a classic script's is — one still activating then has
        # activated: Handle Fetch waits for it — the network's where it lets the request through)
        if sw
          @script_fetches[id.to_i] = {began: began.to_f, slept: 0.0, cookies: nil, request: nil, realm: realm,
                                      result: {worker: sw, network: [document, plan, referrer, dest]}}
          return 0.0
        end

        _, credentials, policy = request_of_plan(plan)
        request = asset_request(url, document, realm, policy, referrer: referrer, dest: dest, mode: 'cors', credentials: credentials, joins: false)
        return nil unless request
        # (…its document's memo's, or the cross-visit cache's, answer at once)
        unless request.is_a?(AssetRequest)
          @script_fetches[id.to_i] = {began: began.to_f, slept: 0.0, cookies: nil, request: nil, realm: realm, result: {answered: request}}
          return 0.0
        end

        slot, wait = asset_slot(request, document, began, id)
        wait || slot[:slept]
      end
      # …a controlling service worker's answer to a module's request of `integrity` metadata, asked now (`sw` its worker
      # context) — none where the worker lets the request through, the network's then, through the asset cache.
      private def module_worker_answer(url, integrity, result)
        handle, client_id, client_url, credentials, policy, client = result[:worker]
        _, _, referrer, dest = result[:network]
        sw_script_subresource_fetch(handle, url, client_id, referrer || client_url, dest, 'cors', credentials || 'same-origin', binary: true, integrity: integrity,
                                                                                                                                   referrer_policy: policy, client: client)
      end
      # …or, the worker letting the request through, the network's — of realm `realm`'s — a slot of its own filed as `id`,
      # made now and dated `began` (its landing's), its server's sleeps counted in it — answered at once where a memo has it
      # (a result), else how long its server took, which it lands that much later by (the module map's entry fetching
      # again) or, none, its slot.
      private def module_passthrough(url, realm, network, id, began)
        document, plan, referrer, dest = network
        _, credentials, policy = request_of_plan(plan)
        request = asset_request(url, document, realm, policy, referrer: referrer, dest: dest, mode: 'cors', credentials: credentials, joins: false)
        return {answered: [nil, nil, nil]} unless request
        return {answered: request} unless request.is_a?(AssetRequest)

        slot, wait = asset_slot(request, document, began, id)
        slept = wait || slot[:slept]
        # (…the sleeps of its server this request made none of the landing's script time: the slot's to put on the clock)
        @runtime.call('agentExcuse', slot[:slept]) if wait.nil? && slot[:slept].positive?
        slept.positive? ? slept.to_f : slot
      end
      # …the milliseconds a request took, of its host times (`asset_fetch`'s `[started, ended]`), 0 for none.
      private def request_ms(times) = times ? (times[1] - times[0]) * 1000 : 0
      # …and as it lands (`r` the module map's facts of it, module_map.rs `H_MODULE_TAKE`: the slot `id`, its request's URL,
      # module type and integrity metadata, when it began on the page's clock, `started`, and the consumer kind its
      # Resource Timing entry is filed as, `initiator`): what came in — `{source:, base:}`, the module's source bytes and
      # its base URL (its response's URL), its Resource Timing entry noted (`note_module_timing`, timed from its beginning to
      # `now` on the page's clock), and the referrer policy its response sets, nil for none — where the engine finds it may be the module (`RuntimeShared.module_response?`: its integrity
      # matched, its MIME type its type's); nil where none came in, or none it may be — or, a controlling worker letting it
      # through to a server that takes time, how many milliseconds later it lands (`module_passthrough`).
      def module_fetch_take(r)
        id, url, kind = r['id'].to_i, r['url'].to_s, r['initiator'].to_i
        slot = @script_fetches.delete(id) or return nil
        script_fetch_landed(slot)
        store_kept_cookies(slot[:cookies])
        result = slot[:result] or return nil
        if result[:worker]
          worker  = result
          result  = nil
          asked   = virtual_clock
          answer  = module_worker_answer(url, r['integrity'].to_s, worker)
          now     = r['now'].to_f
          offered, left = answer&.fetch('passed', nil)
          over    = now + virtual_clock - asked
          leg     = [offered ? now + offered : 0.0, left ? now + left : over, false, answer&.fetch('routed', nil)]
          result  = {sw: answer} if answer && !answer['let_go']
          unless result
            landed = module_passthrough(url, slot[:realm], worker[:network], id, slot[:began])
            if landed.is_a?(Float)
              @script_fetches[id][:leg] = leg
              return landed
            end

            if landed.is_a?(Hash) && landed.key?(:began)
              slot = @script_fetches.delete(id)
              script_fetch_landed(slot)
              store_kept_cookies(slot[:cookies])
              landed = slot[:result] || {answered: [nil, nil, nil]}
            end
            result = landed
          end
        end
        if (answer = result[:sw])
          note_module_timing(url, [r['started'].to_f, over], answer: answer, kind: kind, leg: leg)
          return nil if answer['blocked']

          source, content_type, headers = answer['bytes'], answer['contentType'], answer['headers']
          base = answer['url'].to_s.empty? ? url : answer['url'].to_s
        else
          # (…timed on the page's clock, as a classic script's — from its beginning to its landing, or, a fetch made for it
          # that lands as it began (none of its server's time to wait: an import fetched as its referrer landed), as long as
          # the request took)
          started = r['started'].to_f
          times = [started, [r['now'].to_f, started + request_ms(result[:times])].max]
          text, meta, raw = result[:answered] || asset_answer(slot[:request], result.merge(times: [:page, *times]))
          # (…its entry filed whatever came in, a 404's too: Chrome and Firefox)
          note_module_timing(url, times, meta: meta, kind: kind, leg: leg || slot[:leg])
          # (…its bytes, where its text was decoded by a charset: a module script's are UTF-8 whatever its Content-Type,
          # its element or its document says — HTML "fetch a single module script", WPT module/charset-01, -03)
          source = raw || text
          headers = meta&.fetch('headers', nil)
          content_type = headers&.fetch('content-type', nil)
          base = meta&.[]('url').to_s.empty? ? url : meta['url']
        end
        return nil unless source

        Native.csp_response_hashed(r['hashCheck'].to_i, url, 'script', r['integrity'].to_s, source) if r['hashCheck']
        # (…one that is no such module a fetch that failed, which the module map forgets — HTML "fetch a single module
        # script" — and the document's memo with it: asked for again, it is fetched again)
        unless RuntimeShared.module_response?(source, Array(content_type).join(', '), r['type'].to_i, r['integrity'].to_s)
          @asset_memos.forget(slot[:document], slot[:request].memo_key) if slot[:request]
          return nil
        end

        note_module_source_map(url, source)
        {source: source, base: base, policy: referrer_policy_header(headers)}
      end
      # …and a font's download (CSS Font Loading "load()", font_files.rs): made now — a slot as a script's, its server's
      # sleeps counted in it — and taken as it lands, the face's file `{path, meta}` (`web_font_fetch`); answered at
      # once, no slot, where the font cache has the file (another visit fetched it) or this session found none there.
      def font_fetch_start(url, realm, referrer, policy, id)
        known = font_file_known(url, realm, referrer, policy)
        return web_font_answer(*known) if known

        slot = {began: 0.0, slept: 0.0, cookies: nil, request: nil, realm: realm, font: [url, realm, referrer, policy]}
        script_fetch_make(slot)
        @script_fetches[id.to_i] = slot
        slot[:slept]
      end
      # …the request made, its server's sleeps counted in the slot (`SleepHook`), the cookies its responses set kept in it
      # for its landing (`store_set_cookies`).
      private def script_fetch_make(slot)
        outer = Thread.current.thread_variable_get(:csim_server_slept)
        outer_fetch = Thread.current[:csim_script_fetch]
        Thread.current.thread_variable_set(:csim_server_slept, slot)
        Thread.current[:csim_script_fetch] = slot
        begin
          slot[:result] = if slot[:font]
                            web_font_fetch(*slot[:font])
                          elsif slot[:request]
                            asset_fetch(slot[:request])
                          else
                            script_fetch_network(slot)
                          end
        rescue StandardError
          slot[:result] = nil
        ensure
          Thread.current.thread_variable_set(:csim_server_slept, outer)
          Thread.current[:csim_script_fetch] = outer_fetch
        end
      end
      # …one of no document's asset cache: the network's.
      private def script_fetch_network(slot)
        mode, credentials, policy, dest, headers = request_of_plan(slot[:plan])
        client = client_for(slot[:realm], policy)
        rack_fetch('GET', slot[:url].to_s, '', headers, 'follow', mode, ua_headers: PREFETCH_HEADERS, credentials: credentials, referrer_policy: client[:policy], referrer: client[:referrer],
                                                                                   client_url: client[:url], dest: dest, client_origin: client[:origin], client_realm: client[:realm], csp: client[:csp])
      end
      # …and its answer, taken as it lands (the slot let go of), the cookies its responses set stored now: the network's
      # response (a font's file, `web_font_fetch`), or the asset cache's answer — kept by the memos it is kept by — nil for
      # a network error.
      def script_fetch_take(id)
        slot = @script_fetches.delete(id.to_i) or return nil
        script_fetch_landed(slot)
        store_kept_cookies(slot[:cookies])
        result = slot[:result]
        return result unless (request = slot[:request]) && result

        held_text_answer(asset_answer(request, result), request.dest)
      end
      # …read ahead of its landing, a preload's, whose consumers wait for it to land: nothing kept or stored of it yet.
      def script_fetch_peek(id)
        slot = @script_fetches[id.to_i] or return nil
        fetched = slot[:result]
        return fetched unless slot[:request] && fetched

        fetched[:body] ? asset_text(fetched) : [nil, fetched[:meta], nil]
      end
      # The answer of the parser's classic script's request from the asset cache, `[text, facts, bytes]` — its text sent by
      # its number where the session's HTTP cache keeps it (`hold_text`), which the engine takes the text it holds of
      # (subresource_obtain.rs `held_text_in`), asking for it (`held_text`) where it holds none: the cache answers every
      # page with the same text, which this window's isolate outlives the page with — a 19 MB bundle made a V8 string once,
      # not on every visit (~24 ms each). A text no cache keeps is sent as it is: the next page's is another, which the
      # isolate would hold for nothing.
      # (…one series of numbers for the process: an isolate's windows — a pop-up made in its opener's — share what it holds)
      @@held_text_numbers = ObjectSpace::WeakMap.new
      @@held_text_seq     = 0
      @@held_text_lock    = Mutex.new
      private def held_text_answer(answer, dest)
        return answer unless dest == 'script' && answer.is_a?(Array) && answer[0].is_a?(String) && answer[0].bytesize >= V8Runtime::SCRIPT_CACHE_MIN_BYTES
        return answer unless (number = @@held_text_lock.synchronize { @@held_text_numbers[answer[0]] })

        # (…the text itself kept a while too, for the engine's ask that follows at once where it holds none)
        @held_texts.delete(number)
        @held_texts[number] = answer[0]
        @held_texts.delete(@held_texts.each_key.first) while @held_texts.size > HELD_TEXTS_ASKABLE
        [number, *answer.drop(1)]
      end
      # …a classic script's text the HTTP cache has just kept, numbered — one past the threshold a big script is compiled
      # against the engine's own compilation cache from (V8Runtime::SCRIPT_CACHE_MIN_BYTES).
      private def hold_text(text)
        return unless text.bytesize >= V8Runtime::SCRIPT_CACHE_MIN_BYTES

        @@held_text_lock.synchronize { @@held_text_numbers[text] ||= (@@held_text_seq += 1) }
      end
      HELD_TEXTS_ASKABLE = 4
      # …and a text the engine asks for by its number: nil where it is no longer kept.
      def held_text(number) = @held_texts[number.to_i]
      # …the cookies a script's fetch's responses set, kept (`store_set_cookies`), stored now and let go of.
      private def store_kept_cookies(kept)
        return if kept.nil? || kept.empty?

        kept.each {|url, line, context| Native.cookie_jar_set(@cookie_jar, url, line, context, cookie_now) }
        kept.clear
      end
      # …or let go of, unanswered: its fetch cancelled (its document aborted, its realm gone), never made where it was still
      # to be.
      def script_fetch_forget(id)
        slot = @script_fetches.delete(id.to_i)
        script_fetch_landed(slot) if slot
        nil
      end
      # …and every one of realm `realm`'s, as its page goes (a new one begins in it, a frame's realm is disposed): nothing
      # left to land them.
      def script_fetches_forget_realm(realm)
        realm = realm.to_i
        @script_fetches.delete_if do |id, slot|
          next false unless slot[:realm] == realm

          script_fetch_landed(slot)
          true
        end
        nil
      end
      # …no fetch under way that another request of the document's takes from then on: what it answered is the memo's.
      private def script_fetch_landed(slot)
        @asset_memos.landed(slot[:document], slot[:request].memo_key, slot[:id]) if slot[:request]
      end

      # What an `<img>` applies of a decoded entry (image_requests.rs `land_record`): its size, natural size and colour space, its
      # bitmaps stashed for transfer — none for an SVG image, its document in their place, nor for one with no pixels, which
      # loads with nothing to draw — and its
      # Resource Timing figures, and whether it taints a canvas it is drawn into: its response's (`meta`, none for a
      # `data:` image, which is basic).
      private def image_payload(entry, meta)
        out = {'width' => entry['width'], 'height' => entry['height'], 'natural' => entry['natural'], 'tainted' => meta&.[]('tainted') == true, 'encoded' => entry['encoded'], 'meta' => meta}
        return out.merge(entry.slice('svg', 'noPixels')) unless entry['bytes']

        out['colorSpace'] = entry['colorSpace']
        out['refId']      = transfer_buffer_stash(entry['bytes'])
        out['refIdP3']    = transfer_buffer_stash(entry['bytesP3']) if entry['bytesP3']
        out
      end

      # The decoded image for `key`: fetch the bytes (every load — the HTTP cache decides
      # whether that is a network round trip), then decode, memoized by the bytes' digest.
      # :unsupported for a scheme we can't fetch host-side; nil on fetch/decode failure. A
      # CORS load's success is origin-dependent (a response's ACAO may allow one origin and
      # not another) — fetching per load is what keeps the verdict the requesting document's
      # own; only the origin-free decode result is shared.
      private def cached_image(key, cors = false, credentials = 'same-origin', client:)
        bytes = image_source_bytes(key, cors, credentials, client: client)
        return bytes if bytes == :unsupported
        return nil unless bytes
        cache_key = OpenSSL::Digest::SHA256.digest(bytes)
        cached = @@image_cache_lock.synchronize { @@image_cache[cache_key] }
        return cached if cached
        # The decode (csim_native's image_decode.rs, off the GVL): {'width', 'height', 'natural', 'colorSpace',
        # 'bytes'[, 'bytesP3']} — `natural` the natural size the layout sizes an `<img>` from ([width, height, view box
        # width, view box height], NaN where it has none), `colorSpace` ('srgb' | 'display-p3') the space the bytes are
        # in, for drawImage to convert from, `bytesP3` a wide-gamut (CMYK / Adobe RGB) source's Display P3 rendering
        # beside the sRGB one — with an SVG image's document, 'svg', in place of the bytes, or 'noPixels' for an image that
        # loads with nothing to draw (one corrupt past the header that gave its size); or nil for no image (the caller
        # fires `error`).
        entry = Native.decode_image(bytes)
        return nil unless entry
        entry['encoded'] = bytes.bytesize   # the resource's size for its Resource Timing entry
        held = entry.values_at('bytes', 'bytesP3', 'svg').grep(String).sum(&:bytesize)
        @@image_cache_lock.synchronize do
          @@image_cache.store cache_key, entry, [held, IMAGE_LEAST_BYTES].max
        end
        entry
      end

      # Raw (encoded) bytes for an image URL: `data:` decoded inline, http(s) via a
      # binary-safe fetch (`body_raw`; the text body would mangle non-ASCII image
      # bytes). A `cors` load threads 'cors' mode + credentials into the
      # fetch, so rack_fetch's Access-Control enforcement rejects (→ nil) a cross-origin
      # response with no matching ACAO. :unsupported for a scheme with no host-side reader,
      # nil for a missing / failed / CORS-rejected / empty resource.
      private def image_source_bytes(key, cors = false, credentials = 'same-origin', client:)
        if key.start_with?('data:')
          bytes = decode_data_url_body(key)
          bytes.empty? ? nil : bytes
        elsif http_url?(key)
          # The requesting DOCUMENT identity is pinned to what it was when the load started —
          # on the async path this runs on a background thread, and a concurrent navigation
          # must not swing the CORS / SameSite / Referer verdicts to a document that never
          # issued this request.
          # (…its initiator its client's origin where it is referred by another URL — a CSS image's sheet's — whose origin
          # Sec-Fetch-Site does not compare)
          result = rack_fetch('GET', key, '', {}, 'follow', cors ? 'cors' : nil, credentials: credentials, client_url: client[:url],
                              referrer: client[:referrer], referrer_policy: client[:policy], body_raw: true, initiator: client[:initiator],
                              ancestors: client[:ancestors], client_origin: client[:origin], csp: client[:csp], dest: 'image')
          # What the image's Resource Timing entry reports of the response — its content type,
          # whether it was redirected to, its status and size — read back on this thread right
          # after; a 404 is a response too, the entry keeping its status. And whether it taints a canvas it is drawn
          # into: a no-cors one any hop of which left the client's origin, which is no CORS-same-origin response (HTML
          # "origin-clean"), whatever origin its URL is of — a CORS one that got here passed the check.
          # (…the facts its Resource Timing entry reads, as every other kind's: `resource_timing_meta`)
          if result
            Thread.current[:csim_image_meta] = Native.resource_timing_meta(result)
          end
          # (…its status no part of whether it is an image: HTML "update the image data" — an image an error response
          # carries is shown, Chrome's too; a body that decodes to none is a broken one)
          return nil unless resource_loaded?(result)
          bytes = result['body_raw'].to_s
          bytes.empty? ? nil : bytes
        else
          :unsupported
        end
      end

      # Resolve an @font-face src URL to an on-disk font file native text reads, fetching
      # the bytes through the Rack app (binary-safe) — once for as long as the HTTP cache has the
      # response fresh (http_cache.rs `keep_font`), as a script's source is kept: a fresh VM per
      # visit would fetch a content-stable app asset again. Returns nil when the fetch fails.
      def font_file_for(url)
        font_file_and_meta_for(url).first
      end

      # `[path, meta]`: the face's file on disk (nil when it could not be fetched or read) and
      # the facts of the fetch that brought it (`resource_timing_meta`); a cross-visit cache hit
      # reports the same facts as served from the cache (Chrome files a cached font with
      # `transferSize` 0). `referrer` the URL the request is referred by where it is not its client's: a rule's face's, its
      # style resource base URL (CSS Values 4 "fetch a style resource", a font a `cors` fetch) — its sheet's location —
      # and `policy` the referrer policy it is made under, its sheet's where its response set one (Referrer Policy §7).
      def font_file_and_meta_for(url, realm = 0, referrer = nil, policy = nil)
        key = resolve_against_current(url.to_s)
        return [nil, nil] unless key.is_a?(String)

        client = client_for(realm, policy, referrer: referrer)
        cached = font_cache_key(client, key)
        known = font_file_cached(key, cached, client)
        return known if known

        Thread.current[:csim_font_meta] = Thread.current[:csim_font_url_list] = nil
        path = build_font_file(key, client)
        meta = Thread.current[:csim_font_meta]
        # (…kept by the cache with its response, where that was stored — and by this session either way, as what its
        # documents fetched: a face another realm's document loaded is this one's to measure with, and a 404 is asked
        # for once)
        url_list = Thread.current[:csim_font_url_list]
        @http_cache.keep_font(cached, path, meta, url_list) if path && url_list
        # (…a failure its client's Content Security Policy made perhaps no other document's)
        @font_files_fetched[cached] = [path, meta] if path || client[:csp].nil?
        [path, meta]
      end

      # …what is known of it without a fetch, `[path, meta]` — nil where nothing is: a file the cache has with its
      # response, or what this session's own fetch of it came to (no file, where it found none there).
      def font_file_known(url, realm = 0, referrer = nil, policy = nil)
        key = resolve_against_current(url.to_s)
        return [nil, nil] unless key.is_a?(String)

        client = client_for(realm, policy, referrer: referrer)
        font_file_cached(key, font_cache_key(client, key), client)
      end
      # (…its file kept by the origin of the client it was fetched as, whose CORS check it passed or failed: another origin's
      # request of it is a fetch of its own — CSS Fonts 4 §4.9.1)
      private def font_cache_key(client, key)
        "#{client_origin_of(client)} #{key}"
      end
      # (…none of the cache's for a request the session refuses, as an asset's source: `asset_request`)
      private def font_file_cached(key, cached, client)
        kept = @http_cache.font(cached) unless network_refused?(key)
        kept ||= (@font_files_fetched ||= {})[cached]
        kept unless kept && redirect_unchecked?(client, kept[1])
      end
      # Whether what is kept of a response of the facts `meta` is no answer to a request of `client` as it is: one redirects
      # led to, each of which the client's Content Security Policy is asked about (its fetch's hops, the HTTP cache's to
      # answer: fetch_plan.rs `begin_hop`), where what is kept was fetched by a client of another policy perhaps.
      private def redirect_unchecked?(client, meta) = !client[:csp].nil? && !meta.nil? && meta['redirected'] == true

      private def build_font_file(key, client)
        bytes = font_source_bytes(key, client)
        bytes && !bytes.empty? ? font_file_of(bytes, File.extname(key)[0, 5]) : nil
      end
      # The path of the file a font's bytes decode to — an SFNT the text engine reads by its path — nil where they decode
      # to none. One file for one font, by the digest of its bytes, however often it is fetched: made once, as a
      # Tempfile kept for the process (http_cache.rs `FontFiles`) — collected, it would unlink the file
      # under a document still shaping text with it.
      private def font_file_of(bytes, extension)
        digest = OpenSSL::Digest::SHA256.digest(bytes)
        @@font_files[digest] || begin
          sfnt = Native.font_sfnt(bytes)
          sfnt && sfnt.bytesize >= 12 ? @@font_files.keep(digest, font_tempfile(sfnt, extension)) : nil
        end
      end
      private def font_tempfile(sfnt, extension)
        require 'tempfile'
        file = Tempfile.new(['csim-font', extension])
        file.binmode
        file.write(sfnt)
        file.flush
        file
      end

      # Raw font bytes for a URL: `data:` inline, http(s) via a binary-safe Rack fetch
      # (`body_raw`: a text body would mangle the font's non-ASCII).
      private def font_source_bytes(key, client)
        if key.start_with?('data:')
          bytes = decode_data_url_body(key)
          bytes.empty? ? nil : bytes
        elsif http_url?(key)
          # A font is a CORS fetch (CSS Fonts 4 §4.9.1): a cross-origin face without
          # `Access-Control-Allow-Origin` fails, as in Chrome.
          result = rack_fetch('GET', key, '', {}, 'follow', 'cors', credentials: 'same-origin', client_url: client[:url], referrer: client[:referrer],
                                                                 referrer_policy: client[:policy], client_origin: client[:origin], client_realm: client[:realm], csp: client[:csp],
                                                                 initiator: client[:initiator], body_raw: true, dest: 'font')
          # The fetch's facts for the font's Resource Timing entry (read back by the caller
          # on this thread), a 404 included.
          Thread.current[:csim_font_meta] = result && Native.resource_timing_meta(result)
          # (…and the URLs it went through, whose stored responses its file is kept with)
          Thread.current[:csim_font_url_list] = result && (result['url_list'] || [key])
          # (…its status no part of whether it is an image: HTML "update the image data" — an image an error response
          # carries is shown, Chrome's too; a body that decodes to none is a broken one)
          return nil unless resource_loaded?(result)
          bytes = result['body_raw'].to_s
          bytes.empty? ? nil : bytes
        end
      end

      # A downloaded face (an `@font-face` src), fetched through the HTTP layer like any resource: its decoded SFNT
      # file (nil when the bytes are no font — a 404, a damaged file: font_check.rs), with the fetch's facts for its
      # Resource Timing entry (a data: face has none).
      # (…fetched, where no cache has it, as the document of realm `realm` requests it — referred by `referrer` where its
      # face has one: `font_file_and_meta_for`)
      def web_font_fetch(url, realm = 0, referrer = nil, policy = nil)
        web_font_answer(*font_file_and_meta_for(url, realm, referrer, policy))
      end
      private def web_font_answer(file, meta)
        {'path' => file, 'meta' => meta}
      end

      # A face's own bytes (a `FontFace` built from a buffer, a `blob:` src): decoded like a downloaded file to an SFNT
      # file — nil where they are no font, or a damaged one (font_check.rs). Content-addressed so identical bytes reuse one
      # temp file, not one per call.
      def font_file_from_bytes(bytes) = font_file_of(bytes.to_s.b, '.bin')

      def reset_workers
        # Ask first, and stop the JS half in the same pass: the `:terminate` message is only read
        # BETWEEN messages, so a worker inside a long JS call would otherwise not see it until that
        # call finished — and `Thread#kill` cannot reach it there either (see `stop_worker_js`).
        # The kill stays as the last resort, for a worker that is neither in JS nor at its inbox.
        doomed = @workers.values.dup
        doomed.each do |w|
          w[:inbox] << :terminate
          stop_worker_js(w)
        end
        doomed.each {|w| stop_worker_wait(w) }
        # Reap the killed threads before the boundary's own DB work runs: Thread#kill
        # is NOT deferred by ActiveRecord's `handle_interrupt(Exception => :never)`
        # (only an `Object => :never` mask would defer it), so a kill can land
        # mid-DB-call inside a worker's rack_fetch and leave the app's shared PG
        # socket mid-protocol — the same wedge class drain_app_request_threads
        # exists for. Bounded the same way; a worker past the budget is warned, not
        # waited for forever.
        deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + APP_REQUEST_DRAIN_BUDGET_S
        doomed.each do |w|
          next if (t = w[:thread]).nil?
          joined = begin
            t.join([deadline - Process.clock_gettime(Process::CLOCK_MONOTONIC), 0].max)
          rescue StandardError
            t # join re-raised the thread's terminating error — it is dead, i.e. reaped
          end
          warn "[capybara-simulated] worker thread still running at the session boundary (#{t.inspect})" unless joined
        end
        @worker_init_lock.synchronize { @workers = {} }
        @worker_host.workers_clear
        @worker_host.outbox_clear
        @sw_job_events.clear
        @sw_realm_tells.clear
        @worker_host.changes_take
        # Nothing owed, streamed, raced, awaited or held for any more, and no client id adopted: the adopted ids go with
        # the client registry (the reserved ids a navigation mints are the process's, never reset — `mint_resulting_client_id`).
        @worker_host.reset
        @clock_holds.clear
        # (…the session's registrations its host's to clear, a reset of the session's: `sw_host`)
        Native.sw_clear(@sw_partition) if sw_host?
        # Keepalive threads are never KILLED — delivering the beacon is their
        # contract — but they no longer outlive the session boundary either:
        # dispose/reset! drain them (join, so the beacon still lands) via
        # drain_app_request_threads before this runs. A late release is generation-safe against this clear regardless
        # (keepalive.rs).
        @keepalive_lock.synchronize do
          Native.keepalive_clear @keepalive_session
          @keepalive_done.clear
        end
        # (…the session's MessagePort channels its host's to clear: port_channels.rs)
        Native.port_channels_clear(@session_partition) if sw_host?
        @transfer_buffer_lock.synchronize {
          @transfer_buffers.clear
          @transfer_buffer_seq = 0
        }
      end

      # The number of this window's blob URL registry (blob_registry.rs), which its contexts enter and resolve their
      # URLs in.
      attr_reader :blob_window

      # The storage partition of the blob URLs the document of realm `realm` makes and resolves (blob_rules.rs
      # `partition_site`): its top-level traversable's site — a frame's its page's or its window's, a window `window.open`
      # made in this isolate its own — '' for an opaque one; a worker's its owner document's (its record's).
      def blob_partition_site(realm = 0)
        if (record = Thread.current[:csim_worker_record])
          return record[:host].worker_partition(record[:handle]).to_s
        end

        @runtime.realm_direct_call(realm.to_i, 'blobPartitionSite').to_s
      end

      # The blob a `blob:` URL names now — wherever the window that made it is (its partition's) — as `{bytes:, type:}`, or
      # nil for none: what a navigation to it that began with none loads.
      def blob_snapshot(url)
        @driver.respond_to?(:blob_bytes_for) ? @driver.blob_bytes_for(url, self) : read_blob_for_window(url)
      end

      # The blob a `blob:` URL names in THIS window's isolate — its store, whichever of its realms made it, else the
      # window's registry (blob.js `blobForHost`) — as `{bytes:, type:}`, or nil: what the Driver loads a blob: document of
      # into a window this one opened, a download saves, a worker's script is made of.
      def read_blob_for_window(url)
        host_blob(@runtime.call('blobForHost', url.to_s))
      rescue StandardError
        nil
      end
      # A blob URL another window of this session made, as a context of this window of the storage partition `site`
      # resolves it (`resolveBlobBytes`): its blob, `{'bytes' => …, 'type' => …}`, where the maker's storage partition is
      # that one — the same top-level site (File API "check for same-partition blob URL usage"; the origin the bindings
      # checked) — nil otherwise: the maker window's registry's bytes (`blob_shared?` had them entered), else its
      # isolate's — which a worker's thread cannot reach.
      def partition_blob(url, site)
        maker = Native.blob_registry_maker_in_partition(@blob_window, url.to_s, site.to_s)
        return nil if maker.nil? || maker == @blob_window

        if (entry = Native.blob_registry_get(maker, url.to_s))
          return {'bytes' => entry[0], 'type' => entry[1]}
        end
        return nil if Thread.current[:csim_worker_handle] || !@driver.respond_to?(:blob_bytes_for)

        blob = @driver.blob_bytes_for(url, self)
        blob && {'bytes' => blob[:bytes], 'type' => blob[:type]}
      end
      # …and whether a blob URL this window makes may be resolved so — another window of the session open — its bytes
      # then entered in the registry as it is made (blob.js `createObjectURL`), for a worker of that window to read; the
      # ones it made before another opened entered as that one opens (`fillBlobMarkers`).
      def blob_shared? = @driver.respond_to?(:other_windows?) && @driver.other_windows?(self)
      def fill_blob_markers
        @runtime.call('fillBlobMarkers')
      rescue StandardError
        nil
      end
      # …and as a worker of this window, at `worker_url`, reads one from its thread (its module graph's): the registry's
      # bytes, [bytes, type], or nil.
      private def worker_blob(url, worker_url) = Native.blob_registry_get_for_worker(@blob_window, url, blob_partition_site, worker_url.to_s)
      # A blob the page hands the host, `{'bytes' => …, 'type' => …}`, as `{bytes:, type:}` — nil for none.
      def host_blob(blob) = blob.is_a?(Hash) && blob['bytes'] ? {bytes: blob['bytes'], type: blob['type'].to_s} : nil

      # Load a blob: document (bytes from the opener) as THIS window's top-level
      # document — for `window.open(blobURL)` / a blob: aux-window navigation,
      # where the blob isn't rack-navigable and lives in the opener's isolate.
      # (…`flushed` where its caller flushed the outgoing page already: `navigate`, before the history entry it records)
      # (…`coop_switch` as `boot_response_into_ctx`'s)
      # (…`made` what its navigation made of it besides: the opener policy it inherits, the policy container its initiator's)
      def boot_blob_document(url, bytes, content_type, flushed: false, coop_switch: false, **made)
        # Before the URL below lands (see `flush_outgoing_page_init`).
        flush_outgoing_page_init if @timers_active && !flushed
        self.page_url = url.to_s
        # (…its encoding its type's where that says, the locale's default otherwise, as any top-level document's: Chrome and
        # Firefox alike, `cafÃ©` of a type with no charset, measured 2026-11-06)
        response = [200, {'content-type' => content_type.to_s.empty? ? 'text/html' : content_type.to_s}]
        bytes = bytes.to_s.b
        # Make the blob URL fetchable from the document we're about to load — a blob:
        # document that fetches itself (or a media `src` first-party load) snapshots
        # the bytes SYNCHRONOUSLY at fetch() time, which runs DURING boot below, so the
        # bytes are entered in this window's registry as its new page begins — after the
        # outgoing one's URLs and copies are let go of, before its document loads. No
        # partition entry — the blob keeps its original storage partition; this only makes it
        # first-party-fetchable in the window it was navigated into; a copy, which the next
        # page to begin here lets go of.
        boot_response_into_ctx(bytes, response, coop_switch: coop_switch, **made) { Native.blob_registry_copy(@blob_window, url.to_s, bytes, content_type.to_s) }
        # Adopt into the in-VM store too, so the document's blob resolves as the blob it is.
        @runtime.call('adoptBlobBytes', url.to_s, bytes, content_type.to_s) rescue nil
      end

      # …and a blob: URL loaded as THIS window's top-level document that no store resolves (revoked before it was taken):
      # a network error — its error document committed at the URL, as Chrome's failed load is — never a path on the
      # app's server.
      def fail_blob_document(url) = commit_error_document(url.to_s)

      # A user-initiated `URL.revokeObjectURL`. Storage-partitioned + cross-isolate:
      # a cross-partition revoke does nothing (a same-origin but cross-top-level-site
      # context can't revoke the blob — cross-partition.https: the site its maker in a
      # window of this session recorded, blob_registry.rs `revoke_partitioned`), and a
      # same-partition one invalidates the blob in the MAKER's isolate too so every
      # window stops resolving it (the blob may have been created in another window).
      # (Context-teardown revokes go through revoke_owned_blobs, not here.)
      # (…`site` the storage partition of the context revoking it: blob_rules.rs `partition_site`)
      def blob_unregister(url, site)
        revokes, maker = Native.blob_registry_revoke_partitioned(@blob_window, url.to_s, site.to_s)
        return nil unless revokes

        @driver.drop_blob_in_window(maker, url.to_s, self) if maker && maker != @blob_window && @driver.respond_to?(:drop_blob_in_window)
        drop_local_blob(url)
        nil
      end

      # Forget a blob URL in THIS isolate: its entry in the window's registry and
      # its in-VM store entry. Called for a local revoke and, via
      # the Driver, when another same-partition window revokes a blob this isolate
      # created. The registry removal is the AUTHORITATIVE invalidation
      # (resolveBlobBytes gates on it cross-realm); the in-VM `dropBlob` is a
      # same-thread V8 call, so it's skipped on a worker thread — a worker's
      # `revokeObjectURL` forwards here on the WORKER thread, and calling a
      # thread-confined isolate from a non-owning thread SEGVs (V8 isolates
      # are thread-bound). The stale in-VM entry is harmless: resolveBlobBytes returns
      # null once the registry marker is gone.
      def drop_local_blob(url)
        Native.blob_registry_delete(@blob_window, url.to_s)
        return if Thread.current[:csim_worker_handle]   # worker thread: the registry removal above is enough
        @runtime.call('dropBlob', url.to_s) rescue nil
      end

      # Revoke every blob URL owned by a context that's going away (its blob URL
      # store is part of the global being torn down).
      def revoke_owned_blobs(key)
        Native.blob_registry_revoke_owner(@blob_window, key)
        nil
      end
      # Keys are normalized with `.to_i` (blob.js enters a realm's URLs as "r:<id>", a worker's as "w:<handle>") so a
      # marshalled Float/String id still matches.
      def revoke_worker_blobs(handle) = revoke_owned_blobs("w:#{handle.to_i}")
      def revoke_realm_blobs(realm_id) = revoke_owned_blobs("r:#{realm_id.to_i}")
      # The copies the last blob: document booted here held let go of — but a URL a realm of this window
      # has since made its own, which its owner's revocation governs.
      def forget_blob_copies = Native.blob_registry_forget_copies(@blob_window)

      # ── postMessage transferable-buffer registry ───────────────────
      #
      # Large Uint8Array / ArrayBuffer payloads cross isolates by ID;
      # rusty_racer marshals typed arrays as ASCII-8BIT Strings so no
      # JS-side latin-1 / base64 intermediate is built. Without this
      # the 317 MB raw frames in Discourse's media-optimization-worker
      # peak >4 GB of JS strings before the worker even sees them.
      def transfer_buffer_stash(bytes)
        s = bytes.to_s
        s = s.dup.force_encoding(Encoding::ASCII_8BIT) unless s.encoding == Encoding::ASCII_8BIT
        @transfer_buffer_lock.synchronize {
          id = (@transfer_buffer_seq += 1)
          @transfer_buffers[id] = s
          id
        }
      end

      def transfer_buffer_fetch(id)
        @transfer_buffer_lock.synchronize { @transfer_buffers.delete(id.to_i) }
      end

      # Fetch a media resource (http / relative URL) and return its bytes, so a `<video
      # src>` pointing at a served file decodes the same way a blob: / data: source does — and an `<audio src>`'s
      # container tells its duration — its destination its plan's (`video` or `audio`).
      # Returns {'bytes', 'tainted', 'meta', 'slept'} — its Resource Timing facts, and the time its server took
      # (`counted_fetch`) — or {'meta', 'slept'} when it fails (meta nil for a network error).
      def media_bytes(url, plan, realm: nil)
        counted_fetch { media_response(url, plan, realm) }
      end
      private def media_response(url, plan, realm)
        # A `crossorigin` element runs the CORS check (an ACAO refusal fails the
        # load); a plain one is a no-cors fetch whose bytes TAINT a canvas they're
        # drawn into where a hop left the fetching CLIENT's origin (a frame's own
        # document, not the top window's) — the <img> model, for the client an
        # image's is (image_source_bytes).
        cors, credentials, client = planned_request(plan, realm)
        result = rack_fetch('GET', url, '', {}, 'follow', cors ? 'cors' : nil, credentials: credentials, client_url: client[:url],
                            referrer: client[:referrer], referrer_policy: client[:policy], body_raw: true,
                            ancestors: client[:ancestors], client_origin: client[:origin], csp: client[:csp], dest: request_of_plan(plan)[3])
        # (…and the response's facts, its Resource Timing entry's, whether its bytes load or not: none of a network error)
        meta = result && Native.resource_timing_meta(result)
        bytes = result['body_raw'].to_s if resource_loaded?(result) && result['status'].to_i < 400
        return {'meta' => meta} if bytes.nil? || bytes.empty?
        {'bytes' => bytes, 'tainted' => result['tainted'] == true, 'meta' => meta}
      end

      # The session's virtual authenticators (webauthn.rb): what a test's CDP `WebAuthn.*` stand-in drives.
      def webauthn = (@webauthn ||= Webauthn.new(@session_partition))

      # The network a test's CDP stand-in emulates (`Network.emulateNetworkConditions(offline:)`), the browser's: online
      # or not, and its uploads held, as a throttled network's are still being sent — an XMLHttpRequest sending a body
      # waits until they are let go. Every realm reads it: each told as it is made (V8Runtime#init_realm, the worker's
      # boot) and every live one as it changes — its frames', its windows', its workers' — `online` / `offline` fired
      # where it changed (navigator.js `setOnline`, xhr.js `slowUploads`).
      def online? = !@offline
      def uploads_held? = @uploads_held == true

      def online=(online)
        @offline = online != true
        network_changed
      end

      def slow_uploads=(held)
        @uploads_held = held == true
        network_changed
      end

      def network_changed
        @runtime&.network_changed(online?, uploads_held?)
        @workers.each {|h, w| ask_worker(h, {kind: 'network', online: online?, held: uploads_held?}) if w[:thread]&.alive? }
      end

      # Worker thread entry. Builds an isolate via `V8Runtime.build_worker`,
      # evaluates the worker script, then loops draining microtasks + timers +
      # inbox until `:terminate` lands or an exception propagates.
      private def run_worker(handle, url, body, inbox, outbox, record: nil, name: '', shared: false, service: false, sw_scope: nil, sw_registration: 0, controller: 0, script_fetch: nil, creator_client: nil, module_worker: false, credentials: 'same-origin', sw_uvc: nil, sw_imports_map: nil)
        # Release the spawn-time `BOOTING` count exactly once, however
        # this method exits (normal start, `self.close()`, or an exception), so
        # worker_pending? doesn't stay stuck true forever.
        initializing = true
        release_init = lambda do
          next unless initializing
          initializing = false
          @worker_host.release(WorkerHost::BOOTING, 1)
        end
        # True while THIS thread holds a `BUSY` count for a message it's
        # mid-handling; balanced in the `ensure` so an exception between the bump and
        # the matching decrement can't strand the counter (which would pin
        # `worker_pending?` true forever).
        busy_held = false
        # Tag this thread so blob URLs created by the worker's script are owned by
        # this handle and revoked on terminate (see blob.js `createObjectURL` / revoke_worker_blobs).
        Thread.current[:csim_worker_handle] = handle
        # …and with its record, whose site for cookies its fetches are judged by (rack_fetch's `FetchPlan`): a navigation
        # removes the registry's entry without waiting for the thread, and a fetch still in flight is the worker's all the
        # same.
        Thread.current[:csim_worker_record] = record
        rt = nil
        # The worker's clock is the window's virtual time (one agent cluster's time): where on the window's clock it stands —
        # the time it was made at to begin with — moved to `to` (a tick's, which the window asks for at its own time, its
        # timers due: `run_workers_due`; else the window's clock now, as its event loop last told it) and never back:
        # a window fast-forwarding to its next timer moves the worker's timers with it, and the worker's are the window's to
        # step to (`worker_due_within`), in the same order every run. The window's clock is its event loop's, which a
        # navigation's page runs on, and goes back only with its isolate (a refused context reset's new one,
        # V8Runtime#rebuild_ctx), taking the worker's back with it (worker_records.rs `worker_clock_step`). What it moved.
        window_clock      = @runtime.window_clock
        worker_clock_step = ->(to) { @worker_host.worker_clock_step(handle, to, window_clock.now) }
        worker_now        = -> { @worker_host.worker_now(handle) || window_clock.now }
        # "Has the session boundary asked this worker to stop?" — the Ruby-side half of that ask
        # (`stop_worker_js` sets the flag; `terminate` handles the JS already in flight) — or has it left the window's
        # registry. Read where the tick could otherwise commit to another long call.
        stopping = -> { @worker_host.worker_stopping?(handle) }
        # The worker's timers, run before the tick's message — a poll interval at least — and again after one, as far as
        # the window has moved since: the message's own timers, and what its handler left in the microtask queue,
        # progress in the same tick. The stop is asked right before the drain: THIS is the call that can run for seconds — its 50 ms budget is
        # checked BETWEEN timer callbacks, and one callback is as long as it is — so a stop that arrived while we were
        # deciding must not buy another one. What lands once the call is already running is `terminate`'s job; between
        # the two, the window is a few instructions wide.
        run_worker_timers = lambda do |to|
          step = worker_clock_step.call(to)
          next if stopping.call
          # (…a worker with nothing to run its clock moved all the same, no step of its loop: what its `Date` and
          # `performance.now()` read next — a message's handler's — is the window's time, not the time it last ran at)
          # (…to the window's time then, where it is the window's clock now — what a message it posts carries from there:
          # timers.js `caughtUp` — and held where the window's is, whatever time it is caught up to)
          date, held = window_clock.catch_up(to)
          if rt.call('nextTimerDelay').to_f < 0 && !(Native.agent_notices_pending(@session_partition) && rt.call('agentsPending'))
            rt.call('caughtUp', step, true, date, held) if step.positive? || date.positive? || held.positive?
            next
          end

          rt.call('caughtUp', step, false, date, held) if step.positive? || date.positive? || held.positive?
          rt.drain_microtasks
          rt.drain_timers(step)
        end
        # A nil body with `script_fetch` set is an HTTP(S) script's, fetched below, after the isolate exists.
        raise "worker script not found: #{url}" unless body || script_fetch
        # The worker SCRIPT is text; the Rack-fetched body arrives
        # BINARY-tagged (see `RuntimeShared.utf8_text`).
        body = RuntimeShared.utf8_text(body) if body
        # Streams a race-network leg already beat — their remaining frames are
        # swallowed by `swFetchStream` (this worker's thread only).
        sw_race_dropped_streams = {}
        # The worker's own host functions (HostFns' table is the window's), by the name its bindings call each by: what
        # rides the thread-safe outbox to the window's thread (deliver_worker_messages), and what it asks the registry of
        # from its own thread. Each answers what the bindings read, or nil.
        worker_fns = {
          # Its messages to its Worker object.
          'workerPostMessage'    => ->(data) { outbox << {handle: handle, kind: 'message', data: data.to_s}; nil },
          # A script exception the worker's global left unhandled, for its Worker's `error` (workers.js).
          'workerReportError'    => lambda {|message, filename, lineno, colno|
            outbox << {handle: handle, kind: '__scripterror', message: message.to_s, filename: filename.to_s, lineno: lineno.to_i, colno: colno.to_i}
            nil
          },
          # The worker's WebSockets: opened and written from this thread, their events into this worker's inbox — `wsSend`
          # is the window's as it is.
          'wsOpen'               => ->(request) { ws_open(request, WorkerSink.new(handle, inbox, url, 'ws')) },
          'wsClose'              => ->(id, code, reason) { ws_close(id, code, reason, hold: false); nil },
          # …and its EventSources, their events into this worker's inbox too.
          'eventSourceOpen'      => ->(request) { event_source_open(request, WorkerSink.new(handle, inbox, url, 'es')) },
          'eventSourceClose'     => ->(id) { event_source_close(id); nil },
          # (…stamped with the worker's time it was posted at: `deliver_worker_messages` delivers it after the page's
          # timers due by then, which a window that waited on the worker in place still owes)
          'swPostToClient'       => lambda {|client_id, data|
            outbox << {handle: handle, kind: 'sw_client_msg', client: client_id, data: data.to_s, at: worker_now.call}
            nil
          },
          # WindowClient.navigate() — the browser owns the act, and the worker is waiting on the
          # OUTCOME (final URL / cross-origin / refusal), so the reply comes back on this worker's
          # inbox keyed by nav_id.
          'swNavigateClient'     => lambda {|client_id, to, nav_id|
            outbox << {handle: handle, kind: 'sw_client_navigate', client: client_id, url: to.to_s, nav_id: nav_id.to_i}
            nil
          },
          # clients.claim() (→ the registry's controller of each client it claims) — one no active worker yet claims none:
          # sw_registry.rs `may_claim_for_ruby`.
          'swClaim'              => lambda {
            next false unless Native.sw_may_claim(@sw_partition, handle)

            outbox << {handle: handle, kind: 'sw_claim'}
            true
          },
          # skipWaiting() — record the flag HERE, on the worker's own thread, before the
          # broadcast is even queued: the activation gate (sw_registry.rs `may_activate`) reads it
          # from the registry's worker, so a broadcast consumed before the registering realm built its
          # worker objects can no longer lose it (the skip-waiting.https TIMEOUT flake). The
          # outbox event's only remaining job is resuming a parked activation. Answers whether the
          # worker is a waiting one, whose promise waits for that.
          'swSkipWaitingRequest' => lambda {
            waits = Native.sw_hold(@sw_partition, handle, 'skip_waiting', true)
            outbox << {handle: handle, kind: 'sw_skip_waiting'}
            waits
          },
          # A race-network-and-fetch-handler route matched: run the network leg on a
          # host thread concurrently with the fetch-event dispatch the worker is
          # about to (possibly synchronously-blocking) run. See sw_race_network.
          'swRaceNetwork'        => ->(fetch_id, realm_id, request, client) { sw_race_network(fetch_id, realm_id, request, client); nil },
          # …a Soft Update of its registration, come due (`sw_soft_update_later`).
          'swSoftUpdate'         => -> { sw_run_here(Native.sw_soft_update(@sw_partition, handle)); nil },
          # An unsettled ExtendableMessageEvent.waitUntil EXTENDS this worker's lifetime:
          # while any are pending an installed successor keeps waiting (activation.https),
          # and the last hold let go re-runs try-activate to release it (sw_registry.rs "extended").
          'swExtended'           => lambda {|on|
            released = Native.sw_hold(@sw_partition, handle, 'extended', on == true)
            outbox << {handle: handle, kind: 'sw_try_activate'} if on != true && released
            nil
          },
          # Its install or activate event's lifetime promises all settled (workers.js `swFireLifecycleEvent`): the marker
          # the host's step waits on, posted as it comes (sw_registry.rs `own_settled_for_ruby`) — the activate
          # handler's side effects (a clients.claim(), cache warm-up) already in the outbox AHEAD of it, so a page
          # reading `navigator.serviceWorker.controller` right after `wait_for_state(..., 'activated')` sees the claim.
          'swEventSettled'       => ->(ok) { sw_post_own_marker(handle, Native.sw_own_settled(@sw_partition, handle, ok == true), outbox, settled: true); nil },
          # A controlled fetch's respondWith result.
          'swFetchRespond'       => lambda {|fetch_id, resp, realm_id, spent = 0, took = 0|
            sw_deliver_fetch_response(handle, fetch_id.to_i, resp.to_s, outbox, realm_id.to_i, spent.to_f, took.to_f)
            nil
          },
          # A streaming respondWith frame (start / chunk / close / error) for a controlled client's
          # fetch — rides the outbox in emission order so the client realm reassembles the body
          # stream incrementally (deliver_worker_messages). The request's fetch owed stays up
          # for the whole stream and is released on the terminal (close / error) frame.
          # A RACED fetch's STREAMING respondWith runs the same modeled-delay
          # decision the single-shot path does (`WorkerHost#race_winner`) — at
          # the stream head. A network win delivers the pre-fetched leg through
          # the normal single-shot path and drops the losing stream WHOLE: head,
          # chunks, and terminal — an outboxed terminal would decrement a
          # pending this stream never owned. `sw_race_dropped_streams` is
          # touched only on THIS worker's thread (the hook's caller), so it
          # needs no lock.
          'swFetchStream'        => lambda {|fetch_id, kind, payload, realm_id, spent = 0, took = 0|
            fid = fetch_id.to_i
            key = [realm_id.to_i, fid]
            if fid.positive?
              if kind.to_s == 'start'
                win, slept = @worker_host.race_winner(realm_id.to_i, fid, nil)
                if win
                  sw_race_dropped_streams[key] = true
                  sw_deliver_fetch_response(handle, fid, win, outbox, realm_id.to_i, spent.to_f, [took.to_f, slept].max)
                  next nil
                end
              elsif sw_race_dropped_streams[key]
                sw_race_dropped_streams.delete(key) if %w[close error].include?(kind.to_s)
                next nil
              end
            end
            sw_fetch_event_over(handle, realm_id.to_i, fid) if kind.to_s == 'start'
            outbox << {handle: handle, kind: "fr_#{kind}", fetch_id: fid, payload: payload.to_s, realm_id: realm_id.to_i, spent: spent.to_f, took: took.to_f}
            nil
          },
          # Cross-isolate MessagePort channels: the ends this worker takes and gives up, and what its ports post, ride
          # the outbox (deliver_worker_messages relays them).
          'workerPortEndHere'    => ->(end_id) { outbox << {handle: handle, kind: 'port_here', end: end_id.to_s}; nil },
          'workerPortEndGone'    => ->(end_id, held) { outbox << {handle: handle, kind: 'port_gone', end: end_id.to_s, held: Array(held).map(&:to_s)}; nil },
          'workerPortEndClosed'  => ->(end_id) { outbox << {handle: handle, kind: 'port_closed', end: end_id.to_s}; nil },
          'workerPortRedeliver'  => ->(end_id, data) { outbox << {handle: handle, kind: 'port_redeliver', end: end_id.to_s, data: data.to_s}; nil },
          'workerPortPost'       => ->(end_id, data) { outbox << {handle: handle, kind: 'port_msg', end: end_id.to_s, data: data.to_s}; nil },
          # A worker is a SEPARATE isolate: what it posts to a BroadcastChannel reaches its window's channels, the other
          # windows' and the other workers' through the outbox (Browser#broadcast_from_worker) — the window's `broadcast`
          # is its posts to its workers. Its own channels the engine reached in its isolate (broadcast_channels.rs `bcPost`).
          'broadcast'            => lambda {|channel, data, origin|
            outbox << {handle: handle, kind: 'broadcast', name: channel.to_s, data: data, origin: origin}
            nil
          },
          # The BroadcastChannel names it listens on, by count (`broadcast_to_workers`), which a post of the window's asks it
          # to take at its time.
          'workerBcListen'       => ->(channel, delta) { @worker_host.bc_listen(handle, channel.to_s, delta.to_i); nil },
          # Its timer table is its own: a window's `setTimersActive` would race the main isolate's polling? gate, dropping
          # main-thread pending XHRs the moment the worker's queue empties. The settle loop polls `worker_pending?` for
          # worker thread activity.
          'setTimersActive'      => ->(_active) {}
        }
        worker_kind = if service then 'service' elsif shared then 'shared' else 'dedicated' end
        # (…no kill lands until the runtime is the `ensure`'s to dispose, and the session boundary's (`stop_worker_js`) to stop:
        # `stop_worker_wait` kills a worker with no runtime published, and an isolate a kill interrupted the making of is
        # no one's, 21-26 MB of it per reset)
        Thread.handle_interrupt(Object => :never) do
          rt = V8Runtime.build_worker(self, worker_fns, kind: worker_kind, name: name, isolated: @worker_host.worker_isolated?(handle), secure: @worker_host.worker_secure?(handle))
          record[:rt_lock].synchronize { record[:rt] = rt } if record
        end
        # …and how its clock moves on by `ms`, nothing of its run — the time a worker's answer took, which its script
        # waited for inside a sync XHR (`await_worker_reply`): its time and its isolate's together.
        record[:clock_moved_by] = ->(ms) { worker_clock_step.call(worker_now.call + ms) && rt.call('clockMovedBy', ms) } if record
        # A worker isolate loads the same snapshot as the main realm, so its `console.*`
        # is a no-op until `traceActive` is set (console.js). The main realm turns it on
        # from `CSIM_CONSOLE_STDERR`; without this a worker's console — and anything routed
        # through it, e.g. an Emscripten `printErr` — is silently dropped during debugging.
        rt.call('setTraceActive', true) if CONSOLE_STDERR
        # Its time origin, the time it was made at, with its maker's host offset (set again as its script begins, below).
        time_origin = @worker_host.worker_epoch(handle)
        rt.call('setClockEpoch', time_origin[0], WORKER_START_MS, time_origin[1], time_origin[2]) if time_origin
        # This worker's handle — the JS keys cross-isolate MessagePort channel ids on it so they
        # never collide with another isolate's (see installWorkerScope's allocator).
        rt.call('realmIdentify', 'workerHandle', handle.to_i)
        # …and the token its realm's agent of the engine's registries is made with (agents.rs), whose locks and
        # connections go as it is reaped — not only once its isolate is gone, which a terminated one may outlive.
        if record
          record[:agent_owner] = Native.agent_owner_new
          rt.call('realmIdentify', 'agentOwner', record[:agent_owner])
          # (…and its storage partition, its owner document's: what the blob URLs it makes and resolves are of)
          rt.call('realmIdentify', 'partition', @worker_host.worker_partition(handle).to_s) if @worker_host.worker_partition(handle)
        end
        # A dedicated / shared worker is a service-worker CLIENT of its origin, and the host
        # registry already records it as 'client-worker-<handle>' (sw_note_worker_client). Seed
        # the SAME id as this isolate's client identity (clientId() prefers the adopted one), so
        # a worker's own `ServiceWorker.postMessage` names itself correctly as the source and an
        # SW's `client.postMessage` reply routes back to THIS isolate (the registry has it as this worker's:
        # note_client) instead of falling back to a realm-numbered key. (Subresource interception FROM a
        # worker isolate would also want this id, but no controller is ever installed into a
        # worker isolate today — that's the controlled-worker follow-up, not this line.)
        # A SERVICE worker is no client of another, but its global is an environment of its own all the
        # same, its id its own (what its lock requests are held by: web_locks.rs) — never the realm-numbered
        # key of the window space, which would name the page's realm 0 (worker_host.rs `client_realm`).
        rt.call('realmIdentify', 'clientId', @worker_host.worker_client_id(handle.to_i))
        # …the registry's client it is, its controller the one it was made with (`sw_note_worker_client`) — what its
        # `navigator.serviceWorker.controller` reads and its fetch()/XHR route by (sw_registry.rs `swController`) — a
        # service worker none.
        rt.call('setServiceWorkerRegistry', @sw_partition)
        rt.call('realmIdentify', 'swClient', true) unless service
        # A MODULE worker ({type: 'module'}): the flag drives the classic-only surface
        # (importScripts throws a TypeError); its script evaluates as a real module graph
        # below (eval_module_graph).
        rt.call('realmIdentify', 'moduleWorker', true) if module_worker
        # Set the worker's `self.location.href` so webpack /
        # rollup public-path derivation + `new URL(rel, import.meta.url)`
        # resolve chunks against the worker's own origin rather than
        # the snapshot-time `http://placeholder/`.
        rt.call('updateLocation', url.to_s)
        # A worker's origin KEY (its agent-cluster identity, its BroadcastChannels' storage key's origin) where its URL's is
        # not it — a blob: or data: script's (worker_records.rs `worker_origin_key`); an http(s) worker's the JS derives from
        # `location.origin` (`realmHooks.originKey`) — and its agent cluster (`worker_cluster_key`), what a
        # WebAssembly.Module it is sent is read back in (clone.rs).
        origin_key = @worker_host.worker_origin_key(handle, url.to_s)
        rt.call('setOriginKey', origin_key) if origin_key
        cluster = @worker_host.worker_cluster_key(handle)
        rt.call('setAgentClusterKey', cluster) if cluster
        # A service worker runs in a ServiceWorkerGlobalScope: adjust the worker scope
        # (no blob-URL minting; SW lifecycle stubs) BEFORE its script runs. The
        # registration SCOPE rides in first — `self.registration.scope` must be the
        # registration's scope URL, not the script URL (two registrations sharing one
        # script are distinct registrations; anything keyed on the scope, e.g. a
        # per-registration cache name, must not collide).
        if service
          # …with its registration's number in the registry (`self.registration`, which reads its versions from there), its
          # updateViaCache mode (importScripts' cache decision: 'none' revalidates every import, 'imports' / 'all' read the
          # HTTP cache) and the Update probe's import responses (this version's script resource map, which importScripts take
          # each once instead of fetching again) — the engine's (service_worker.rs `swGlobalInit`).
          args = [sw_registration, sw_scope.to_s, sw_uvc, sw_imports_map && JSON.generate(sw_imports_map)]
          rt.call('swGlobalInit', *args)
          rt.call('installServiceWorkerScope')
        end
        # An HTTP(S) main script, fetched NOW, on this worker's own thread (worker_script_fetch) — through its service
        # worker hop by hop, network fall-back included — its server's sleeps counted, run on no event loop; and the time
        # its window's clock went on meanwhile, as it does while a service worker activates or answers (this worker
        # blocked, out of the lockstep: worker_records.rs `blocked`), which the fetch took no less.
        took  = 0.0
        slept = 0.0
        if body.nil? && script_fetch
          fetch_began = worker_now.call
          fetched, slept = server_timed_sleeps {
            worker_script_fetch(url, handle, site: @worker_host.worker_partition(handle).to_s, shared: shared, creator_client: creator_client, credentials: credentials, **script_fetch)
          }
          raise "worker script blocked: #{url}" if fetched == :error
          raise "worker script not found: #{url}" unless fetched
          # (…its policy container made of its response: HTML "run a worker")
          @worker_host.worker_script_policy(handle, fetched[:policy], fetched[:csp], fetched[:reporting])

          # The script runs at the time its response came, the window's now — the time the wait took no time of the
          # script's own: a timer it sets starts from there, not owed the wait.
          worker_clock_step.call(window_clock.now)
          took = slept + window_clock.now - fetch_began
          # (…its fetch's Resource Timing entry its creator's to file, in the realm its Worker is of, named by the URL it
          # requested, once that time is over: workers.js `recordWorkerTiming`)
          outbox << {handle: handle, kind: '__timing', url: url, took: took, meta: fetched[:timing], passed: fetched[:passed], answered: fetched[:answered]} if fetched[:timing]
          body = RuntimeShared.utf8_decode(fetched[:body])
          # Across a redirect chain the worker's identity moves: its location becomes the
          # FINAL RESPONSE URL (the base importScripts()/fetch() resolve against), and its
          # controller the SW that saw the LAST fetch event — which can differ from the
          # spawn-time scope match on the REQUEST URL (worker-interception-redirect: a
          # scope1 request network-redirected to scope2 stays controlled by sw1; an
          # sw1-redirect re-intercepted by sw2 hands control to sw2).
          final_url  = fetched[:url].to_s
          final_ctrl = fetched[:controller]&.to_i || controller.to_i
          if final_url != url || final_ctrl != controller.to_i
            if final_url != url
              url = final_url
              @worker_host.worker_url_set(handle, url)
              rt.call('updateLocation', url)
            end
            controller = final_ctrl
            # Refresh the registry's client record (URL + controller) — called from this worker's thread, the registry
            # behind its lock.
            sw_note_worker_client(handle, url, shared, controller)
          end
        end
        # Its policy container's referrer policy, what its own requests are made under where they name none (realm_identity.rs).
        rt.call('realmIdentify', 'referrerPolicy', @worker_host.worker_referrer_policy(handle))
        # …and its CSP list, by which its own requests, and what it compiles, are checked (csp.rs), and where its reports go.
        @worker_host.worker_csp_checked(handle, rt.call('workerPolicies', @worker_host.worker_csp(handle), @worker_host.worker_reporting(handle))&.to_i)
        # Booted: its script runs from here, what a window's wait on it is counted against (worker_records.rs
        # `Record::deadline`).
        @worker_host.worker_script_began(handle)
        # …and its clock from its time origin, the time it was made at — its high resolution time beginning the modelled
        # start past it (WORKER_START_MS), as a browser's worker reads a time past its origin from its first statement, and
        # its scripts' time counted from that statement: not the real time its start took, its script fetched, its isolate
        # made and its scope installed, which its window's clock does not go on through — a worker read its window's
        # `Date` that far ahead for good, 25 ms on a loaded machine (agent_clock.rs).
        rt.call('setClockEpoch', time_origin[0], WORKER_START_MS, time_origin[1], time_origin[2]) if time_origin
        # (…as late as its script's fetch took, its server's sleeps and its window's time: what it does first, its messages'
        # times, observe it — HTML fetches a worker's script in parallel, its creator going on meanwhile: Chrome and Firefox
        # `t100 c:ran` for a 200 ms script)
        # (…its record where the window's time it took has put it already, its server's sleeps past it)
        if record && took.positive?
          worker_clock_step.call(worker_now.call + slept)
          rt.call('clockMovedBy', took)
        end
        if service
          # A SERVICE worker's registration is GATED on its script actually evaluating
          # ("Run Service Worker": an importScripts that 404s, a top-level throw, a
          # parse error — each fails the Register/Update job). Catch the failure, post the
          # outcome (the job settles on it — sw_job_evaluated), and exit with no
          # lifecycle: no version was installed.
          begin
            if module_worker
              # A `{type: 'module'}` service worker evaluates as a REAL module graph:
              # static imports are fetched here, on this worker's own thread, and each
              # failure (404, non-JS MIME, unresolvable bare specifier) fails the whole
              # evaluation — exactly the classic importScripts contract, spec'd for
              # modules at fetch time. Each import is recorded in its worker's script
              # resource map (sw_registry.rs `ScriptResources`, behind its lock) so the
              # Update byte-check probes the graph, and the Update PROBE's own recorded
              # responses are consumed first (the fetch-once script resource map — a
              # changed import the probe saw must be the bytes this version runs,
              # update-bytecheck's time-varying imports).
              # (…`referrer` the base URL of the module that imports it, `policy` the referrer policy its fetch options have of
              # it: HTML "fetch the descendants of a module script")
              sw_import_fetch = lambda do |abs, _type, referrer, policy|
                policy   = @worker_host.worker_module_policy(handle) if policy.empty?
                response = sw_imports_map && sw_imports_map[abs]
                unless response
                  csp = @worker_host.worker_module_csp_check(handle)
                  raise "module import blocked: #{abs}" if Native.csp_request_blocked(csp, abs, 'serviceworker')

                  # (…of the worker's destination, a module script's CORS request: HTML's fetch of a module worker script graph)
                  # (…its server's sleeps counted: the time the worker's clock moves on by as its graph comes in)
                  response, slept = server_timed_sleeps {
                    rack_fetch('GET', abs, '', {}, 'follow', 'cors', cache_mode: sw_uvc == 'none' ? 'no-cache' : 'default', client_url: url.to_s, referrer: referrer,
                                                                    referrer_policy: policy, credentials: sw_script_credentials('module'), csp: csp, dest: 'serviceworker')
                  }
                end
                source, *facts = Native.fetched_module(response, abs)
                raise "module import failed: #{abs}" unless source

                # (…its MIME type its module type's, held to it as the graph takes it: WorkerRuntime)
                Native.sw_note_import(@sw_partition, handle.to_i, abs, RuntimeShared.utf8_decode(source))
                [source, *facts, slept.to_f]
              end
              # (…the time its graph's servers took, its clock moved on by as each module came in: how much later on the
              # window's clock its job learns of the evaluation — Update's "fetch a module worker script graph" waits for
              # the whole graph before the job goes on, Chrome and Firefox `t100 registered` for a 200 ms import, mod8
              # `sw_mod`)
              moved = 0.0
              followed = record && record[:clock_moved_by]
              record[:clock_moved_by] = ->(ms) { moved += ms.to_f; followed&.call(ms) } if record
              begin
                rt.eval_module_graph(body, url, @worker_host.worker_referrer_policy(handle), sw_import_fetch)
              ensure
                record[:clock_moved_by] = followed if record
              end
            else
              rt.eval_void(body, filename: url.to_s)
            end
          rescue StandardError => e
            sw_job_event({handle: handle, ok: false, msg: "#{e.class}: #{e.message}", after: moved.to_f})
            return
          end
          # (…run: the host's Install may reach it — sw_registry.rs `Own`)
          Native.sw_own_evaluated(@sw_partition, handle)
          sw_job_event({handle: handle, ok: true, after: moved.to_f})
        else
          # (…a module worker's graph of the worker's destination — HTML's fetch of its module worker script graph —
          # an `import()` of a script's, whatever script it is in)
          rt.accept_dynamic_imports(worker_module_fetch(handle, controller.to_i, url.to_s, 'script', credentials, @worker_host.worker_referrer_policy(handle), @worker_host.worker_csp_check(handle)))
          if module_worker
            graph_fetch = worker_module_fetch(handle, controller.to_i, url.to_s, shared ? 'sharedworker' : 'worker', credentials, @worker_host.worker_module_policy(handle), @worker_host.worker_module_csp_check(handle))
            run_worker_module(rt, body, url.to_s, handle, outbox, graph_fetch)
          else
            rt.call('runWorkerScript', url.to_s, body) or raise WorkerScriptFailed, "the worker's script does not parse: #{url}"
          end
        end
        rt.drain_microtasks
        # Drive the service worker's lifecycle: `install`, once the host's Install reaches it ('sw_install': its state and
        # its registration's told it first), then — once the host's Activate step does ('sw_activate': Try Activate let it,
        # the outgoing worker no longer holding clients or it skipped waiting) — `activate`, each fired where the engine
        # says it is the one its isolate waits for (sw_registry.rs `Own`), its outcome the marker the host's step waits on
        # as its `waitUntil` promises settle (sw_registry.rs `own_settled_for_ruby`) — one parked on a client message
        # (extendable-event-waituntil's SYN/ACK, fetch-waits-for-activate's 'ACTIVATE') settles from a later inbox dispatch:
        #   {phase:'install', ok:} — ok:false (a rejected waitUntil) fails the version: the
        #     client marks it redundant and never activates it (Install "installFailed").
        #   {phase:'activate'} — a rejected activate waitUntil still activates (the spec ignores activate failure for
        #     state).
        if service
          # Publish the fetch-handler snapshot (the spec records fetch-handler presence after the script's initial run) on
          # the registry's worker, so a request of a client it controls routes to it only where it intercepts.
          Native.sw_set_worker_fetch(@sw_partition, handle, !!rt.call('swHasFetchListener'))
          sw_fire_event = lambda do |event|
            next unless Native.sw_own_fire(@sw_partition, handle, event)

            rt.call('swFireLifecycleEvent', event)
            # Drain microtasks AND the timers due now: a `waitUntil` promise may settle off a
            # setTimeout(0). (Not on past now: the worker's clock is the window's, which the window's
            # steps move it along — a drain of its own moved its clock 50 ms ahead of the window's for good.)
            rt.drain_microtasks
            rt.drain_timers(0)
          end
        end
        # Fire any timer the initial script parked BEFORE releasing the init hold — the
        # same gated drain the poll loop runs per tick. `fetch()` defers its body to a
        # setTimeout(0), so a fetch() issued by the initial script is,
        # at this point, ONLY a due timer: once the init hold drops, nothing pending-
        # visible remains until the first poll tick (50 ms away), and a runner that
        # force-timeouts on idle kills the test inside that blind window
        # (worker-interception-redirect's last case). Draining here runs the fetch's
        # dispatch on this thread while `BOOTING` still covers it, so the
        # follow-on pending (the fetch owed / outbox) is counted before the release.
        # (…its timers due now: not on past now, which the window's steps move it to — a drain of its own moved its clock 50 ms
        # ahead of the window's for good, its `Date` with it, as soon as its script set a timer)
        if !stopping.call && rt.call('nextTimerDelay').to_f >= 0
          rt.drain_microtasks
          rt.drain_timers(0)
        end
        # Initial script has run (and any immediate postMessage is in the outbox).
        release_init.call
        # A worker that called `self.close()` in its top-level script stops here —
        # the script ran (and may have posted), but no further messages are pulled.
        ticks = 0
        unless rt.call('workerClosedRead')
          loop do
            # (…waiting on its inbox, no worker a window's step waits for to go on; a window waiting inside its script for an
            # answer still to come — `await_worker_reply` — nothing of that window's runs meanwhile: the worker's time goes as
            # fast as its own work, on to its next timer at once, not a poll interval of real time at a time; its answer out,
            # it is the window's again: worker_records.rs `worker_at_inbox`)
            msg = pop_with_timeout(inbox, @worker_host.worker_at_inbox(handle))
            @worker_host.worker_off_inbox(handle, !msg.nil?)
            break if msg == :terminate
            # …and the same answer from the boundary, which cannot wait for this queue — the message taken let go of.
            if stopping.call
              drop_unread_message(msg)
              break
            end
            # Drive the worker's OWN event loop each tick, BEFORE the message: the time the window has moved since the
            # last tick passes for the timers already set — those due fire ahead of the message, the tasks queued
            # before it — and a timer the message sets starts from there, not owed what went by before it was set.
            # An AUTONOMOUS loop (the dispatcher executor-worker's receive→fetch→setTimeout retry, which has no inbox
            # message) progresses by it alone; worker http fetch is setTimeout(0)+rackFetch, resolved on this
            # thread by the drain. Gated on a PENDING timer (any, not just due-now — the clock must advance to fire a
            # future randomDelay) so an idle message-driven worker with no timers stays lazy. Host CALLS, not string
            # `eval`, keep the per-tick cost off the V8 compile path (rule 3).
            # (…a poll interval at least on a quiet tick, the one real time passed in: a tick of a message, however many
            # come, moves it only as far as the window has moved)
            # (…to the time a tick names, else the window's now — but its next timer's, while a window's script waits on it in
            # place; a poll interval of real time on while a window's navigation does, its loop stopped)
            # (…the window's now otherwise: a message's handler runs at the time the window has reached as the worker takes
            # it — by design, its sender's step over — and an idle poll catches the worker up to it, never ahead)
            # (…worker_records.rs `idle_to`)
            to = if msg.is_a?(Hash) && msg[:kind] == 'tick' then msg[:to].to_f
                 elsif msg.nil? then @worker_host.worker_idle_to(handle, window_clock.now)
                 else window_clock.now
                 end
            run_worker_timers.call(to)
            # (…a tick the window asked of it, its timers due at the window's time now run just above: `run_workers_due`)
            if msg.is_a?(Hash) && msg[:kind] == 'tick'
              msg    = nil
              ticks += 1
            # A main-side BroadcastChannel post to this worker arrives as a {kind:'broadcast'} hash;
            # deliver it to the worker's channels (the receiver's own origin gate drops cross-origin).
            # A plain string is a postMessage to the worker.
            elsif msg.is_a?(Hash) && msg[:kind] == 'broadcast'
              # Ack so the main thread releases the broadcast-pending it counted for this delivery
              # (a listen-only worker never posts back — the ack is the only signal it processed
              # it). Under `ensure`: the ack is CONTRACTUAL (settle's bounded wait relies on it —
              # see worker_reply_pending?), so a raising channel handler must not leak it.
              # (…each channel's delivery a task of the worker's: run, a handler's synchronous postback with it, BEFORE the
              # ack — the outbox is FIFO, so the reply precedes the ack settle waits on)
              begin
                rt.call('bcReceive', msg[:name], msg[:data], msg[:origin])
                # (…the window's now, by design: the broadcast's handler ran at the time the window reached as it was taken)
                run_worker_timers.call(window_clock.now)
              ensure
                outbox << {handle: handle, kind: 'bcack'}
              end
            elsif msg.is_a?(Hash) && msg[:kind] == 'sw_message'
              # A client → service-worker postMessage: dispatch a `message` event with source = the
              # posting client. Ack AFTER the dispatch — the outbox is FIFO, so a handler's
              # synchronous `client.postMessage` reply (`sw_client_msg`) is guaranteed to precede
              # the `swack`; acking first opens a window where the main thread sees the pending
              # count hit zero (worker_pending? false) while the handler is still running, and the
              # virtual clock fast-forwards past the caller's timeout before the reply lands. The
              # `ensure` keeps a raising handler from leaking the counter and hanging settle.
              begin
                rt.call('swClientMessage', msg[:data], msg[:client], msg[:url], msg[:sender])
                # A synchronously-resolved waitUntil must settle NOW: its allSettled
                # continuation flips the extended-lifetime counter back to 0 (the
                # try-activate release), and nothing else drains this isolate's
                # microtasks until the next timer-bearing tick.
                rt.drain_microtasks
              ensure
                # The message is dispatched — it no longer extends this worker's
                # lifetime (the counter service_worker_post_message bumped). If that
                # was the LAST hold — no unsettled waitUntil either — post a
                # try-activate of our own: the extended hook's 0-transition fires
                # INSIDE the rt.call above (the engine runs a microtask checkpoint at
                # the call boundary), so its try_activate can be consumed by the main
                # thread while this counter still reads 1; without a wakeup issued
                # AFTER the decrement, that release is lost and a parked activation
                # hangs (activation.https 'finishing a request…' TIMEOUT). Every
                # hold-clearing transition posts its own try_activate — this one, the
                # last extension let go, unregister_client, skipWaiting, reap_worker —
                # so the gate's cross-thread reads only ever miss a wakeup that a later
                # one repeats. Under the registry's lock against the main thread's
                # increment (a lost increment would read as "no holds" with a message
                # still queued).
                outbox << {handle: handle, kind: 'sw_try_activate'} if Native.sw_hold(@sw_partition, handle, 'message', false)
                outbox << {handle: handle, kind: 'swack'}
              end
            elsif msg.is_a?(Hash) && msg[:kind] == 'ws'
              # One of this worker's WebSockets: its event delivered here, as the window's are at settle — a handshake
              # cookie stored in the jar, not handed to the script.
              ev = msg[:event]
              if ev[:type] == '__setcookie'
                store_set_cookies({'set-cookie' => ev[:cookies]}, ev[:url], ev[:cookie_context])
              else
                rt.call('deliverWebSocketEvents', [ev])
              end
            elsif msg.is_a?(Hash) && msg[:kind] == 'network'
              # The network the browser emulates, changed (#online=, #slow_uploads=).
              rt.call('setOnline', msg[:online])
              rt.call('slowUploads', msg[:held])
            elsif msg.is_a?(Hash) && msg[:kind] == 'es'
              # One of this worker's EventSources: its event delivered here, as the window's are at settle.
              rt.call('deliverEventSourceEvents', [msg[:event]])
            elsif msg.is_a?(Hash) && msg[:kind] == 'port_msg'
              # A message for a channel end THIS worker holds: deliver it to that port. Counted like an
              # sw_message (deliver_port_message counted a message owed), so ack AFTER dispatch
              # under `ensure` — a synchronous reply the port handler posts back (another port_msg on the
              # outbox) is FIFO-guaranteed to precede this swack.
              begin
                rt.call('portEndDeliver', msg[:end], msg[:data])
              ensure
                outbox << {handle: handle, kind: 'swack'}
              end
            elsif msg.is_a?(Hash) && msg[:kind] == 'sw_install'
              # The host's Install reached this evaluated worker: its install event now. (…BUSY for its span, the jobs its
              # handlers schedule, a waitUntil's, not out yet — and those of the activate event and of what it is told below)
              @worker_host.owe(WorkerHost::BUSY, 1)
              busy_held = true
              sw_fire_event.call('install')
            elsif msg.is_a?(Hash) && msg[:kind] == 'sw_activate'
              # The host's Activate step reached this installed worker: its activate event now.
              @worker_host.owe(WorkerHost::BUSY, 1)
              busy_held = true
              sw_fire_event.call('activate')
            elsif msg.is_a?(Hash) && msg[:kind] == 'sw_skip_waited'
              @worker_host.owe(WorkerHost::BUSY, 1)
              busy_held = true
              rt.call('swSkipWaited')
              rt.drain_microtasks
            elsif msg.is_a?(Hash) && msg[:kind] == 'sw_told'
              # What the host tells every global of the registry's (`sw_tell_workers`): a worker's state, a registration's
              # `updatefound`, a job settled — its listeners' and promises' continuations drained.
              @worker_host.owe(WorkerHost::BUSY, 1)
              busy_held = true
              rt.call(msg[:fn], *msg[:args])
              rt.drain_microtasks
            elsif msg.is_a?(Hash) && msg[:kind] == 'client_navigate_result'
              # The outcome of a WindowClient.navigate() this worker is awaiting — settles the
              # promise it is holding (js/src/workers.js swClientNavigateResult).
              rt.call('swClientNavigateResult', msg[:nav_id], msg[:url], msg[:client], msg[:error])
            elsif msg.is_a?(Hash) && msg[:kind] == 'keepalive'
              # A keepalive request of this worker's answered (`keepalive_answered`): its fetch's promise settled on a task
              # of its own (fetch.js `deliverKeepalive`), its bytes in flight no more.
              Native.keepalive_release msg[:id]
              rt.call('deliverKeepalive', msg[:id], msg[:response])
            elsif msg.is_a?(Hash) && msg[:kind] == 'sw_client_settled'
              # A reserved client execution ready, or discarded: the `clients.get` of it this worker waits on settled
              # (js/src/workers.js), its continuation drained as an unregister result's is.
              rt.call('swClientSettled', msg[:id])
              rt.drain_microtasks
            elsif msg.is_a?(Hash) && msg[:kind] == 'sw_client_message'
              # A service worker → THIS worker, which is one of its clients: `client.postMessage`
              # targets the client's `navigator.serviceWorker` 'message' event, which a worker
              # isolate has just like a document (WorkerNavigator.serviceWorker). Fire-and-forget —
              # the SW's send is not awaiting a reply.
              rt.call('swDeliverClientMessage', msg[:data], msg[:handle])
            elsif msg.is_a?(Hash) && msg[:kind] == 'fetch'
              # A controlled client's fetch: dispatch a `fetch` event. The SW's respondWith result
              # (or a fall-through / network-error marker) is posted back as a `fetch_response`
              # outbox event, which releases the fetch owed counted for this request. A
              # synchronous respondWith posts during the dispatch; an async one posts under the
              # drain. If the dispatch itself dies (engine raise, Thread#kill) the JS side can
              # never post — fall the client back to the network so the counter drains (a
              # duplicate response is harmless: the client's pendingFetch entry is one-shot).
              # (…its reply one a thread awaits in place — a navigation's, a direct one's — or the event loop's to deliver)
              dispatched = false
              fid        = msg[:fetch_id].to_i
              # (…one awaited in place taken now, its time the one its waiter counts from: `await_worker_reply`)
              @worker_host.fetch_taken(handle, fid) if fid.negative? || WorkerHost.direct?(fid)
              sw_fetch_event_begun(handle, msg[:realm_id].to_i, fid)
              begin
                rt.call('swDispatchFetch', msg[:req], fid, msg[:realm_id], fid.negative? || WorkerHost.direct?(fid), msg[:asked])
                dispatched = true
              ensure
                sw_deliver_fetch_response(handle, fid, WorkerHost::FALLTHROUGH, outbox, msg[:realm_id].to_i) unless dispatched
              end
            elsif msg.is_a?(Hash) && msg[:kind] == 'sw_fetch_response'
              # THIS worker is a controlled CLIENT whose fetch went through its SW
              # (realmHooks.swInterceptFetch tagged realm -handle): resolve the pending fetch in
              # this isolate, the mirror of deliver_worker_messages' realm_call for pages.
              # BUSY for the whole span (like the postMessage branch): the `.then` chain's
              # observable output isn't posted yet, and every other pending counter reads 0
              # here — without the hold a drain can bail mid-chain.
              @worker_host.owe(WorkerHost::BUSY, 1)
              busy_held = true
              rt.call('swControllerFetchResponse', msg[:fetch_id], msg[:resp], msg[:spent].to_f, msg[:took].to_f)
              drive_worker_to_quiescence(rt, stopping)
            elsif msg.is_a?(Hash) && msg[:kind] == 'nested_worker_msgs'
              # Postbacks from a NESTED worker this isolate created — dispatch on its
              # Worker objects here (deliver_worker_messages routed them by parentage).
              # BUSY for the span: the handlers' own postbacks aren't out yet and no
              # counter covers the gap (same shape as sw_fetch_response).
              @worker_host.owe(WorkerHost::BUSY, 1)
              busy_held = true
              # (…each a task of its own, as the window-side delivery's: workers.js `deliverWorkerEvent`)
              rt.call('deliverWorkerMessages', msg[:events])
              drive_worker_to_quiescence(rt, stopping)
            elsif msg.is_a?(Hash) && msg[:kind] == 'fetch_abort'
              # A client's fetch aborted, or the streaming body answering it cancelled: no ack or count of its own, the
              # fetch owed held by the request until it is answered (a cancelled reader's read, done, sends the last frame).
              rt.call('swFetchAborted', msg[:fetch_id], msg[:realm_id], msg[:data])
            elsif msg
              # Mark BUSY for the whole span of this postMessage handler. Unlike the SW /
              # broadcast branches above (each tracked by its own pending counter),
              # `POSTED` under-counts a multi-reply handshake to 0 mid-flight (one
              # request → many progress replies + a final resolve), so `worker_pending?` would
              # go false while the worker is still working and settle would abandon the
              # protocol between replies. Keep it true until the handler returns.
              @worker_host.owe(WorkerHost::BUSY, 1)
              busy_held = true
              # A plain worker postMessage handler can start a multi-stage async bring-up
              # that alternates microtasks and timers — most sharply Emscripten's WASM
              # runtime init (addRunDependency → read the binary on a setTimeout(0) →
              # WebAssembly.instantiate → removeRunDependency → run() → onRuntimeInitialized
              # → the module factory's `.then`). Draining once leaves the microtask layers a
              # fired timer queued *after the last timer* stranded, so the factory promise
              # never settles (Tesseract hangs at "initializing tesseract"). Run the worker's
              # own event loop to quiescence instead of a single gated tick.
              rt.call('workerOnMessage', msg)
              drive_worker_to_quiescence(rt, stopping)
            end
            # (…a quiet tick's once: a second run at the same instant fired the 0 ms task a timer of the first queued — a
            # network response, a fetch's or an XHR's, at the time it was sent, which no network answers in)
            # (…on to the window's now, by design: what the message's handler set runs from the time it ran at)
            run_worker_timers.call(window_clock.now) if msg
            # Whether the worker has a timer left, after the message, is told to the main thread, whose waits go on
            # while it does (`polling?`) — and how soon, for the window's event loop, whose page waits on it
            # (`worker_next_timer`).
            # (…and when, on the window's clock, which the worker's follows: what a wait on it steps the window to; and a tick the
            # window asked for answered as its timers' state is: `run_workers_due` waits on it — worker_records.rs)
            @worker_host.worker_timers_left(handle, stopping.call ? -1.0 : rt.call('nextTimerDelay').to_f, ticks)
            ticks = 0
            # (…a service worker that can do nothing more — no message waiting, no timer, nothing in flight — while a
            # navigation's fetch event it holds waits on a `clients.get` of that navigation's own reserved client: a
            # deadlock, answered from the network: workers.js `swBreakSelfWait`)
            rt.call('swBreakSelfWait') if service && inbox.empty?
            if busy_held
              @worker_host.release(WorkerHost::BUSY, 1)
              busy_held = false
            end
            break if rt.call('workerClosedRead')
          end
        end
      rescue StandardError => e
        # …unless the raise IS the stop we were asked for. `terminate` ends the call in flight with
        # a `ScriptTerminatedError`, which reaches here where `Thread#kill` never did — and posting
        # that as a script failure fails a still-running Register / Update job with "the
        # script evaluation failed" for a failure that did not happen.
        unless stopping.call
          # A SERVICE worker dying before its eval-outcome was posted (engine boot / script
          # fetch raise) must still settle the job waiting on it.
          sw_job_event({handle: handle, ok: false, msg: "#{e.class}: #{e.message}"}) if service
          outbox << {handle: handle, kind: '__error', message: "#{e.class}: #{e.message}"}
        end
      ensure
        # (…its thread ending, on its own too — a raise: no step of the window's waits on it, nor are its timers due; and,
        # a service worker, no request goes to it any more — the registry's matching skips it, the liveness cell the
        # registry's worker shares — and its holds let go: a release a successor parked at Try Activate waits for, its
        # wakeup posted below)
        @worker_host.worker_ended(handle)
        # (…its keepalive requests go on, answering no one)
        Native.keepalive_retire_worker @keepalive_session, handle
        # A service worker exiting with a lifecycle event still to come or OPEN — a raise on this
        # thread, `self.close()` during a parked install waitUntil, a terminate — can
        # never settle it itself, and the client timeline parked on its marker
        # would hang with a phantom installing/activating worker. Post the terminal
        # marker here: an unfinished install is a FAILED install (ok:false → redundant);
        # an unfinished activate still activates (the spec ignores activate failure):
        # sw_registry.rs `own_abandoned_for_ruby`.
        sw_post_own_marker(handle, Native.sw_own_abandoned(@sw_partition, handle), outbox) if service
        # (…the wakeup after the phase marker, so a clear it lets run follows the step the marker resumes)
        outbox << {handle: handle, kind: 'sw_try_activate'} if service
        # A raise between the busy bump and its matching decrement would strand the
        # counter; balance it here so worker_pending? can't stick true after this thread dies.
        @worker_host.release(WorkerHost::BUSY, 1) if busy_held
        release_init.call   # guarantee the init count is released on an early raise
        # Its WebSockets and EventSources go with it (HTML "worker event loop" teardown: each made to disappear) — and its
        # port ends, closed, what was held for them let go of (port_channels.rs `forget_worker`) — a worker that closed
        # itself is reaped only as its Worker is terminated, or the session reset — by the outbox, after what it posted
        # on them: a delivery's ends are taken before its messages, which a closed end would drop.
        ws_drop_client(handle)
        event_source_drop_worker(handle)
        outbox << {handle: handle, kind: 'ports_forget'}
        # (…and the messages it took to read at their times and never read, let go of — workers.js `dropUnreadWires` — and
        # those its inbox still holds)
        begin
          rt&.call('dropUnreadWires')
        rescue StandardError
          nil
        end
        drain_unread_inbox(handle, inbox, outbox)
        # Take the runtime back from the boundary BEFORE destroying it, and destroy it while
        # holding the lock: terminating a disposed isolate is a use-after-free, and the two calls
        # are on different threads. Whoever holds the lock owns the pointer for that moment.
        if record
          record[:rt_lock].synchronize { record[:rt] = nil; rt&.dispose }
        else
          rt&.dispose
        end
        # (…and not held from here on: rusty_racer roots an isolate's owner Thread for as long as its Context lives, and the
        # dead Thread reaching the Context through what this method's closures keep is a cycle through a GC root — the
        # Context, its isolate's wrappers and every one of those closures, about 1 MB a worker, for the life of the process)
        rt = nil
      end

      # A service worker's own lifecycle marker (sw_registry.rs `Own`), `[phase, ok]` — none for none — posted for the host's
      # step that waits on it; an 'activate' one its events `settled` its activation done at its time, which a sync request
      # waiting in place for it reads (`sw_activated_in_place`) — not one its thread's end abandoned, which answers nothing.
      private def sw_post_own_marker(handle, marker, outbox, settled: false)
        return unless marker

        phase, ok = marker
        outbox << {handle: handle, kind: 'sw_phase', phase: phase, ok: ok}
        @worker_host.worker_activate_done(handle) if settled && phase == 'activate'
      end

      # A module worker's script (`{type: 'module'}`), begun as a module graph: its imports fetched on the worker's thread as
      # a module script's are, each landing as far after it began as its server took, the script run once the last is in
      # (WorkerRuntime#begin_module_graph) — one that cannot be fetched, parsed or linked failing the graph: a plain `error`
      # at the Worker, no exception to report (HTML "run a worker": its script null, or its error to rethrow set). An
      # exception its evaluation throws is reported as a classic script's is.
      private def run_worker_module(rt, body, url, handle, outbox, module_fetch)
        rt.begin_module_graph(body, url, @worker_host.worker_referrer_policy(handle), module_fetch, ->(message) { outbox << {handle: handle, kind: '__error', message: message} })
      end
      # …the fetch of a module worker `handle` (of `worker_url`) imports, statically or by `import()` — HTML "fetch a single
      # module script": a request of mode 'cors' whose client is the worker, through the service worker that controls it
      # (`controller`), the network where that answers nothing; a `blob:` one's bytes the window's registry holds (read
      # here, on the worker's thread: blob_registry.rs), a `data:` one's its own — each a 2xx response of a JavaScript MIME
      # type, or none at all. Its source, its URL — the response's, a redirect's end, which its own imports resolve
      # against and its `import.meta.url` reports — its Content-Type and the referrer policy its response sets, '' for none.
      # (…`credentials` the worker's credentials mode, its module scripts' — a classic worker's `same-origin`; `policy`
      # the referrer policy its requests are made under where their fetch options (`options_policy`) name none, their
      # client's: an `import()`'s its global's, its module graph's
      # `WorkerHost#worker_module_policy`, the graph's fetch client its creator's environment; `csp` the check of its
      # requests by that client's Content Security Policy — csp.rs `RequestCheck` —; `referrer` the base URL of the
      # script that imports it)
      private def worker_module_fetch(handle, controller, worker_url, dest, credentials, policy, csp)
        fetch = worker_module_fetch_leg(handle, controller, worker_url, dest, credentials, policy, csp)
        # (…and how long its server took, its sleeps counted, run on no event loop: what the module lands after)
        lambda do |*request|
          answer, slept = server_timed_sleeps { fetch.call(*request) }
          [*answer, slept]
        end
      end
      private def worker_module_fetch_leg(handle, controller, worker_url, dest, credentials, policy, csp)
        origin = @worker_host.worker_request_client(handle)&.[](1)
        lambda do |abs, type, referrer, options_policy|
          request_policy = options_policy.empty? ? policy : options_policy
          # (…a JSON, CSS or text module's of its type's destination: HTML "fetch destination from module type")
          destination = type.positive? ? Native.module_destination(type) : dest
          raise ModuleScriptUnavailable, abs if Native.csp_request_blocked(csp, abs, destination)

          if abs.start_with?('blob:')
            bytes, blob_type = worker_blob(abs, worker_url)
            raise ModuleScriptUnavailable, abs unless bytes

            next [bytes, abs, blob_type.to_s, '']
          end
          if abs.start_with?('data:')
            mime, bytes = Native.data_url(abs)
            raise ModuleScriptUnavailable, abs unless bytes

            next [bytes, abs, mime.to_s, '']
          end
          # (…its controller's answer first, hop by hop — the engine's to judge: one of no ok status none to use — the
          # network's where it lets the first through)
          if controller.positive? && http_url?(abs)
            answer = sw_worker_chain(controller, handle, csp: csp, kind: 'module', url: abs, destination: destination, credentials: credentials, referrer_source: referrer, referrer_policy: request_policy) {|request| rack_fetch_request(request, '') }
          end
          if answer && !answer['let_go']
            raise ModuleScriptUnavailable, abs if answer['blocked']

            next [answer['body'].to_s, answer['url'].to_s.empty? ? abs : answer['url'].to_s, answer['contentType'].to_s, Native.referrer_policy_header(answer['referrerPolicy'].to_s).to_s]
          end
          response = rack_fetch('GET', abs, '', {}, 'follow', 'cors', credentials: credentials, client_url: worker_url, client_origin: origin, initiator: origin,
                                                                      referrer: referrer, referrer_policy: request_policy, csp: csp, dest: destination)
          Native.fetched_module(response, abs) or raise ModuleScriptUnavailable, abs
        end
      end
      # (…a classic worker's script with an error to rethrow, which ends the worker with a plain `error` at its Worker)
      class WorkerScriptFailed < StandardError; end
      # (…a module script the graph cannot have: unfetched or failed)
      class ModuleScriptUnavailable < StandardError; end

      # A worker's script of a URL no network fetches, `[bytes, MIME type]` — a `blob:` one's blob's, a `data:` one's own — of
      # `url`, its creator's `client_url` (a nested worker's its parent worker's); nil for none, or a URL of another scheme.
      private def local_worker_script(url, client_url)
        u = url.to_s
        # (…a NESTED worker's on its parent's thread, from the window's registry alone: the window's isolate is another
        # thread's — where the worker that made the URL entered its bytes, `fillBlobMarkers` those of the page's
        # its parent may resolve)
        return worker_blob(u, client_url) if u.start_with?('blob:') && Thread.current[:csim_worker_record]
        if u.start_with?('blob:')
          # Resolve via the Driver's partition store so a SAME-partition blob created
          # in ANOTHER window/isolate (the cross-partition-worker-creation test creates
          # the blob in the opener and the worker in a same-site iframe) is readable.
          # Falls back to this realm's own store when there's no Driver entry.
          if @driver.respond_to?(:blob_bytes_for) && (data = @driver.blob_bytes_for(u, self))
            return data.values_at(:bytes, :type)
          end
          # (…the isolate's store, whichever of its realms made it — `new Worker(blobURL)` from a data: iframe —
          # else the window's registry, where a worker's isolate entered its bytes: `read_blob_for_window`)
          return read_blob_for_window(u)&.values_at(:bytes, :type)
        end
        # `data:[<mediatype>][;base64],<data>` worker scripts (a worker created
        # from a data: URL — its origin is opaque, so its blob: URLs serialize
        # with a 'null' origin). Decode inline; Rack can't serve a data: URL.
        return unless u.start_with?('data:')

        type, bytes = Native.data_url(u)
        [bytes, type] if bytes
      end

      # The decoded body of a `data:` URL, by Fetch's data: URL processor (the engine's, the page's too) — empty for one
      # it fails.
      private def decode_data_url_body(url) = Native.data_url(url)&.last || ''

      # Run a worker isolate's own event loop until it goes idle NOW: drain microtasks,
      # then — if a timer is already due — fire it and loop, so the microtasks that
      # timer's callback queues get drained in turn. A single `drain_microtasks;
      # drain_timers` pair strands whatever the last-fired timer queued, which is exactly
      # how Emscripten's WASM bring-up stalls (`removeRunDependency` runs only after the
      # binary-read setTimeout(0), and its `run()` → `onRuntimeInitialized` continuation
      # is a bare microtask with no further timer to re-trigger a gated drain). Only
      # what is due: the worker's clock is the window's (`worker_clock_step`), so a
      # later timer waits for the window's clock to reach it rather than firing with
      # none of it gone by. Bounded by WORKER_QUIESCE_MAX_ROUNDS so a self-perpetuating
      # 0 ms timer yields back to the poll loop rather than pinning the thread.
      # `stopping`: asked between rounds, because this loop is the other place a worker can spend
      # seconds — 256 rounds, each a drain whose budget one long timer callback can overrun.
      # `terminate` ends whichever round is running; this check ends the loop between rounds.
      private def drive_worker_to_quiescence(rt, stopping = nil)
        WORKER_QUIESCE_MAX_ROUNDS.times do
          rt.drain_microtasks
          break unless rt.call('nextTimerDelay').to_f.zero?
          break if stopping&.call
          rt.drain_timers(0)
        end
      end

      # A worker's inbox: a thread queue, host I/O, whose count the engine keeps as a message is put in — what it judges the
      # worker idle by (worker_records.rs `queued`; its thread's taking one, `worker_off_inbox`).
      class WorkerInbox < Thread::Queue
        def initialize(host, handle)
          super()
          @host   = host
          @handle = handle
        end

        def push(message)
          @host.inbox_queued(@handle)
          super
        end
        alias << push
        alias enq push
      end

      # `Thread::Queue#pop(timeout:)` blocks releasing the GVL — fine
      # because the worker thread has nothing else to do while idle,
      # and `worker_post_to_worker` wakes the wait immediately.
      private def pop_with_timeout(queue, seconds)
        queue.pop(timeout: seconds)
      rescue ThreadError
        nil
      end

      # Drain everything currently in a Thread::Queue without
      # blocking. Shared between `event_source_poll` and
      # `deliver_worker_messages`.
      private def drain_queue(queue)
        out = []
        loop do
          out << queue.pop(true)
        rescue ThreadError
          break
        end
        out
      end

      # `url` parsed against `base` — a source map's against its script's URL, a redirect's `Location` against its request's —
      # one that names no real URL (V8's `<eval>`, an inline script's `inline://<hash>`) the page's URL in its place.
      # Memoized per Browser — a pure function of (base, url) — as a page's scripts name the same few map URLs visit
      # after visit.
      def resolve_against(url, base)
        return url if url =~ %r{\A[a-z]+://}i
        eff = base if base.is_a?(String) && base =~ %r{\A[a-z]+://}i && !base.start_with?('inline:')
        eff ||= page_url || default_host
        cache = (@resolve_against_cache ||= {})
        cache[[eff, url]] ||= parse_url(url.to_s, eff)&.fetch(:href) || url
      end

      # A request a realm's script makes the host fetch (`rackFetch(request, body)`: fetch(), an XMLHttpRequest, a
      # service worker's network fall-through), described by name (fetch_request.rs `fetchRequest`) — its client the
      # realm's own document, its frame's ancestors given — and `body` its bytes: the response, its server's sleeps
      # counted rather than run on the event loop (`server_timed`), as long as they came to its `'slept'` — the virtual
      # ms an XMLHttpRequest's lands after it was made, its timeout racing them.
      # (…`in_parts` whether it takes one whose body comes as its server sends it, without an end too: `rack_fetch`)
      def realm_fetch_request(request, body, in_parts = false)
        request = request.to_h
        note_asked(request, body)
        server_timed { rack_fetch_request(request, body, in_parts: in_parts) }
      end
      # A worker's import from the network (`importScripts`, subresource-host.js `H_IMPORT_NETWORK`), on its thread: its
      # server's sleeps counted, run on no event loop, and the worker's clock moved on by them as its script waits inside it
      # (`clock_moved_by`, as a sync XHR's answer moves it) — what it does next, its messages' times, observing them: the
      # fetch is synchronous (Chrome and Firefox `t100 c:ran` for a 200 ms import, csim-bench mod8 `w_cl`).
      def import_fetch(request)
        response, slept = server_timed_sleeps { rack_fetch_request(request, '') }
        Thread.current[:csim_worker_record]&.[](:clock_moved_by)&.call(slept) if slept.positive?
        response
      end
      # …the request made, as `rack_fetch` takes one (`importScriptRequest`'s too) — `transport` and `stream` as it does.
      def rack_fetch_request(request, body, env_extras: nil, transport: nil, stream: false, in_parts: false)
        r = request.to_h
        rack_fetch(
          r['method'],
          r['url'],
          body,
          r['headers'],
          r['redirect'],
          r['mode'],
          credentials:           r['credentials'] || 'same-origin',
          referrer_policy:       r['referrerPolicy'],
          referrer:              r['referrer'],
          cache_mode:            r['cache'] || 'default',
          initiator:             r['initiator'],
          site_seed:             r['siteSeed'],
          redirect_taint:        r['redirectTaint'],
          redirected_from:       r['redirectedFrom'],
          cors_preflight:        r['corsPreflight'] == true,
          body_streamed:         r['bodyStreamed'] == true,
          origin_null:           r['originNull'] == true,
          client_url:            r['clientUrl'],
          client_origin:         r['clientOrigin'],
          ancestors:             r['ancestors'] || [],
          csp:                   r['csp'],
          cookie_cross_site:     r['cookieCrossSite'] == true,
          navigation_cross_site: r['navigationCrossSite'] == true,
          nav_dest:              r['navDest'],
          dest:                  r['dest'],
          ua_headers:            r['uaHeaders'],
          env_extras:            env_extras,
          transport:             transport,
          stream:                stream,
          in_parts:              in_parts
        )
      end

      # A hop's request as its FetchPlan gives it (`request_facts`), as the Rack env it is sent with — of `body` (nil
      # none) and its destination `dest`.
      private def hop_env(facts, body, dest)
        method, target, headers, drop_length, referer, cookie_context, authorization, origin, sec = facts
        env = rack_env_for(target, method: method, input: body || '')
        env['REQUEST_METHOD'] = method   # env_for upcases the method; restore the exact case (open-method-case-sensitive)
        # (…env_for sets Content-Length to the input's size, 0 for none: a bodyless request sends 0 only where its method is
        # POST or PUT — send-entity-body-none)
        env.delete('CONTENT_LENGTH') if drop_length
        apply_request_headers(env, headers.to_h) unless headers.empty?
        # Fetch "fetch" step 12: a request whose header list has no `Accept` carries its destination's — an image's image
        # types, a sheet's CSS, and `*/*` for every other (a script's, a media resource's, a worker's, a beacon's, a
        # WebSocket's) — not the document navigation's apply_default_request_env falls back to. (A fetch()'s, an XHR's, a
        # frame navigation's has its own already: fetch_rules.rs `defaultRequestHeaders`.)
        env['HTTP_ACCEPT'] ||= Native.default_accept(dest.to_s)
        # (…its cookies as the engine's cookie context for the hop has them: none where the credentials mode keeps them
        # back — `omit` always, `same-origin` to another origin: cors-redirect-credentials / cors-cookies — and SameSite
        # ones by the site the chain latched so far)
        apply_default_request_env(env, target, referer: referer, force: false, cookie_context: cookie_context)
        # (…and an authentication entry sent ahead of a challenge, the caller's own Authorization winning)
        env['HTTP_AUTHORIZATION'] = authorization if authorization && !env.key?('HTTP_AUTHORIZATION')
        env['HTTP_ORIGIN'] = origin if origin
        env['HTTP_SEC_FETCH_SITE'], env['HTTP_SEC_FETCH_MODE'], env['HTTP_SEC_FETCH_DEST'] = sec if sec
        env
      end
      # …and its header fields as the HTTP cache is asked of them, frozen: what a response stored for it is kept with of
      # the fields it varies on — as they go on the wire (its Fetch Metadata to a potentially trustworthy URL alone:
      # `dispatched`), not what the revalidation adds to the env, nor what the app makes of it as it answers.
      private def hop_request(facts, body, dest)
        env = hop_env(facts, body, dest)
        [env, presented_fields(env, facts[1])]
      end
      private def presented_fields(env, url)
        metadata = potentially_trustworthy_url?(url)
        env.each_with_object({}) {|(k, v), h|
          next unless v.is_a?(String) && (k.start_with?('HTTP_') || k == 'CONTENT_TYPE' || k == 'CONTENT_LENGTH')
          next if !metadata && k.start_with?('HTTP_SEC_FETCH_')

          h[k] = v.dup.freeze
        }
      end

      # Whether the request of `env`, a fetch's, is a document's of another origin than its URL's (http_cache.rs
      # `Stored::embedded`): what its Fetch Metadata says.
      private def embedded_request?(env) = %w[same-site cross-site].include?(env['HTTP_SEC_FETCH_SITE'])

      # The fetch, step by step (fetch_plan.rs `FetchPlan`), of the request this describes: its client the realm that
      # called fetch/XHR (`client_url`, `client_origin`: its document's, a service worker's script's — the page's where
      # that is no HTTP(S) URL), its origin and referrer and the origin Sec-Fetch-Site measures from worked out there;
      # its hops' headers and cookie site of that client (fetch_hop.rs: a frame document's by its ancestors' — the
      # `ancestors` a realm's request names, else those of the `client_realm` a host caller names — a dedicated
      # worker's by the site for cookies it was made with). None for a URL no fetch
      # goes to (no HTTP(S) one; a blocked port, Fetch "port blocking" — request-bad-port). A SW re-fetch seeds
      # Sec-Fetch-Site with the site the network hops accumulated BEFORE the SW intercepted the final hop, and starts
      # tainted where they had (`origin_null`) — redirected where they followed one (`redirected_from`: a service worker's
      # redirects before its fall-through). The method's case AS GIVEN: the engine normalized it already
      # (open-method-case-sensitive).
      # (…the same for a WebSocket's opening handshake, whose response is the socket it speaks the protocol on: ws_open)
      private def fetch_plan(method, target, body, headers, redirect_mode, cors_mode, credentials: 'same-origin', referrer_policy: nil, referrer: nil, cache_mode: 'default', initiator: nil, site_seed: nil, redirect_taint: nil, redirected_from: nil, redirects: nil, cors_preflight: false, body_streamed: false, origin_null: false, client_url: nil, client_origin: nil, ancestors: nil,
                             client_realm: nil, csp: nil, cookie_cross_site: false, navigation_cross_site: false, nav_dest: nil, dest: nil, ua_headers: nil)
        worker = Thread.current[:csim_worker_record]
        Native::FetchPlan.new(
          {
            method:                (method || 'GET').to_s,
            url:                   target,
            headers:               request_header_pairs(headers),
            body_empty:            body.to_s.empty?,
            body_streamed:         body_streamed == true,
            redirect:              redirect_mode.to_s,
            mode:                  cors_mode,
            credentials:           credentials.to_s,
            referrer_policy:       referrer_policy,
            referrer:              referrer,
            cache:                 cache_mode.to_s,
            initiator:             initiator,
            site_seed:             site_seed,
            redirect_taint:        redirect_taint,
            redirected_from:       redirected_from,
            redirects:             redirects,
            cors_preflight:        cors_preflight == true,
            origin_null:           origin_null == true,
            client_url:            client_url,
            client_origin:         client_origin,
            # (…the page's realm asked where the caller names the client's realm rather than its ancestors; none where it
            # cannot answer: a context being torn down)
            ancestors:             ancestors || (@runtime.realm_direct_call(0, 'ancestorDocuments', client_realm.to_i) if client_realm.to_i.positive?),
            csp:                   csp,
            cookie_cross_site:     cookie_cross_site == true,
            navigation_cross_site: navigation_cross_site == true,
            nav_dest:              nav_dest,
            dest:                  dest,
            top_url:               page_url,
            worker:                worker && worker[:host].worker_site_for_cookies(worker[:handle]),
            ua_headers:            ua_headers
          },
          [@cors_preflight_cache, @auth_cache]
        )
      end

      # URLs we won't even try to route through Rack: anything that
      # isn't http(s) (data: / mailto: / about:) plus pseudo-tokens
      # like V8's `<snapshot>` that sourcemap libraries pull out of
      # error stacks and feed straight to `fetch()` / `xhr.open()`.
      # (…`dest` the request's destination where an element's load makes it — `image`, `script`, `style`, `font`, … —
      # which its Fetch Metadata reports, its mode `cors_mode`, else `no-cors`: Fetch "main fetch", an element's load a
      # no-cors request but where it asks for CORS)
      # (…`transport` what sends each hop where it is not the app's or Net::HTTP's — `dispatch_rack_or_http` — and
      # `stream` whether the response is answered with its body unread, `[status, headers, body, url]`, for a reader that
      # takes it as it comes: an event stream's)
      # (…`in_parts` whether its body may be answered without its end, `'endless'`, where the app writes it for good)
      # (…a block given asked of each URL a redirect leads to whether to go on there: nil where it says no)
      def rack_fetch(method, url, body, headers, redirect_mode, cors_mode = nil, credentials: 'same-origin', env_extras: nil, referrer_policy: nil, referrer: nil, cache_mode: 'default', initiator: nil, site_seed: nil, redirect_taint: nil, redirected_from: nil, cors_preflight: false, body_streamed: false, origin_null: false, client_url: nil, cookie_cross_site: false, navigation_cross_site: false, nav_dest: nil, body_raw: false, client_origin: nil, client_realm: nil, csp: nil, dest: nil,
                     ancestors: nil, ua_headers: nil, transport: nil, stream: false, in_parts: false, redirects: nil)
        # NB: a relative fetch/XHR URL is resolved against the document's API base URL
        # at OPEN time (XHR open() / fetch()), in JS, NOT here — resolving at send time
        # would wrongly pick up a `<base href>` inserted after open() (open-url-base
        # -inserted-after-open). So this resolves only against the document URL — a relative one: an absolute URL is the
        # request's as it is, which also keeps a worker thread's fetch (its URLs resolved in its own isolate) off the main
        # realm, whose current document only its own thread may ask about. (An absolute URL is taken as already serialized:
        # every caller resolves it first, JS-side or through parse_url / resolve_against.)
        target = http_url?(url) ? url.to_s : resolve_against_current(url.to_s)
        return nil unless target.is_a?(String) && http_url?(target)
        plan = fetch_plan(
          method, target, body, headers, redirect_mode, cors_mode,
          credentials:, referrer_policy:, referrer:, cache_mode:, initiator:, site_seed:, redirect_taint:, redirected_from:, redirects:,
          cors_preflight:, body_streamed:, origin_null:, client_url:, client_origin:, ancestors:, client_realm:, csp:, cookie_cross_site:,
          navigation_cross_site:, nav_dest:, dest:, ua_headers:
        ) or return nil
        began = redirected_at = responded_at = server_slept
        interim_at = nil
        # (…what it stores is of before a reset that comes while it is under way: http_cache.rs `lookup_page`)
        resets = @http_cache.resets
        loop do
          return nil if block_given? && plan.redirected? && http_url?(plan.target) && !yield(plan.target)

          t0 = @trace && Process.clock_gettime(Process::CLOCK_MONOTONIC)
          if (refused = plan.begin_hop)
            raise StandardError, refused[1] if refused[1]

            return nil
          end
          method = plan.request_method
          target = plan.target
          # The stored response for the hop's URL that its request matches, the plan's to judge (the HTTP cache keeps it;
          # http_cache.rs its policy and what a request matches) — the request built as its Rack env first where the
          # response varies, and for the network, a response that varies on nothing answering any.
          # (…none for a request the session refuses: a stored response is the network's, which another session — one that
          # allows it — put there)
          facts = env = presented = cache_entry = nil
          # (…and, for a navigation's request a service worker makes, none a navigation is not answered by:
          # `cached_document`)
          unless network_refused?(target)
            cache_entry = NAVIGATION_DESTINATIONS.include?(nav_dest) ? @http_cache.lookup_page(target) : @http_cache.lookup(target)
          end
          if cache_entry&.varies?
            facts          = plan.request_facts
            env, presented = hop_request(facts, body, dest)
            cache_entry    = nil unless cache_entry.answers?(presented)
          end
          cache_headers = cache_entry&.headers
          stored        = cache_entry && [cache_entry.status, cache_entry.fresh?, cache_entry.age, Native.location_fields(cache_headers)]
          step, *args = plan.select(stored, clock_date / 1000)
          case step
          when 'error'
            raise StandardError, args[0] if args[0]

            return nil
          when 'serve_cache'
            # Cached asset — log headers/type/size but skip the (boring) body.
            trace_network(method, target, cache_entry.status, headers, body, cache_headers, nil, t0, false)
            out = Native.response_wire(cache_entry.status, cache_headers, cache_entry.body, target, redirected: plan.redirected?, body_raw: body_raw, cached: 'cache', encoded: cache_entry.encoded, status_text: cache_entry.status_text)
            return chain_response(out, plan, args[0], plan.timing(cache_headers, redirected_at - began, 0, nil))
          when 'cache_follow'
            # (…a redirect the cache answered followed through it, to the next hop the cache may answer too)
            trace_network(method, args[0], cache_entry.status, headers, body, cache_headers, nil, t0, true)
            plan.time_hop(cache_headers)
            next
          when 'opaque_redirect_cached'
            return Native.opaque_redirect_wire(cache_entry.status, cache_headers, cache_entry.body, target)
          end
          revalidate, preflight = args
          facts ||= plan.request_facts
          _, _, hop_headers, _, hop_referer, cookie_context, _, _, sec_fetch = facts
          env, presented = hop_request(facts, body, dest) unless env
          revalidation   = revalidate ? cache_entry.revalidation_headers : nil
          apply_request_headers(env, revalidation) if revalidation
          # The CORS-preflight a cross-origin CORS-unsafe hop sends first, unless the cache covers it (cors.rs).
          if preflight
            unsafe, preflight_origin = preflight
            status, ph = cors_run_preflight(target, method, unsafe, preflight_origin, hop_referer, sec_fetch)
            answer = [status.to_i, *PREFLIGHT_RESPONSE_HEADERS.map {|name| cors_value(ph, name) }]
            return nil unless plan.preflight_answer(answer, clock_date / 1000)
          end
          if env_extras
            env.merge!(env_extras)
            # (…and the hop's URL — whether a redirect led to it — and cookie context, where the caller asked something
            # of the request's: a hijacked fetch's, which its later response is of and stored in)
            Thread.current[:csim_fetch_target]         = [target, plan.redirected?]
            Thread.current[:csim_fetch_cookie_context] = cookie_context
          end
          response = dispatch_rack_or_http(target, env, method: method, body: body, transport: transport) or return nil
          status, resp_headers, resp_body, reason, responded_at, interim_at = response
          step, *args = plan.response(status.to_i, response_fields(resp_headers), env.key?('HTTP_AUTHORIZATION'))
          # Transparent HTTP Basic auth (RFC 7617; http_auth.rs `answers_challenge`): a request carrying CHALLENGE
          # credentials (open() user/pass / URL userinfo) re-sent ONCE with them where a 401 "Basic" challenge asks; only
          # the authenticated response reaches script (send-authentication-basic / -existing-session). And one answered
          # with a 421 re-sent once as it was, before a challenge or after one.
          # (…a request of its own, made again as the first was: not the env the app has answered already, its input read)
          authorization = nil
          while step == 'resend'
            authorization = args[0] || authorization
            close_rack_body(resp_body)
            env, presented = hop_request(facts, body, dest)
            apply_request_headers(env, revalidation) if revalidation
            env.merge!(env_extras) if env_extras
            if authorization
              env['HTTP_AUTHORIZATION'] = authorization
              presented = presented.merge('HTTP_AUTHORIZATION' => authorization.dup.freeze)
            end
            response = dispatch_rack_or_http(target, env, method: method, body: body, transport: transport) or return nil
            status, resp_headers, resp_body, reason, responded_at, interim_at = response
            step, *args = plan.response(status.to_i, response_fields(resp_headers), env.key?('HTTP_AUTHORIZATION'))
          end
          # (…its Set-Cookie stored in the hop's cookie context — not at all where it includes no credentials: Fetch
          # "HTTP-network fetch", a cross-origin `same-origin` request's like an `omit` one's)
          store_set_cookies(resp_headers, target, cookie_context)
          # (…and what the cache stored for its URL let go where it is an unsafe request's, answered without error:
          # RFC 9111 §4.4, http_cache.rs `invalidates`)
          @http_cache.invalidate(target, method, status.to_i, resp_headers)
          case step
          when 'revalidated'
            trace_network(method, target, cache_entry.status, hop_headers, body, cache_headers, nil, t0, false)
            close_rack_body(resp_body)
            @http_cache.refresh(target, cache_entry, resp_headers, presented, resets)
            cache_headers = cache_entry.headers
            # The cache stores the RAW response headers, so a cross-origin cached entry must
            # be re-filtered through the CORS exposed-header set on the way back to script —
            # a 304 revalidation must not leak headers the original cross-origin fetch hid.
            expose, tainted = args
            cached_headers = expose.nil? ? cache_headers : cors_exposed_headers(cache_headers, expose)
            out = Native.response_wire(cache_entry.status, cached_headers, cache_entry.body, target, redirected: plan.redirected?, body_raw: body_raw, cached: 'validated', raw_headers: cache_headers, encoded: cache_entry.encoded, status_text: cache_entry.status_text)
            return chain_response(out, plan, tainted, plan.timing(cache_headers, redirected_at - began, responded_at - redirected_at, interim_at && interim_at - redirected_at))
          when 'error'
            message, store_redirect = args
            # (…a redirect that fails to be followed logged and stored all the same: HTTP-network-or-cache fetch stores
            # it before the redirect is handled)
            unless store_redirect.nil?
              trace_network(method, target, status, hop_headers, body, resp_headers, nil, t0, true)
              @http_cache.store(target, status.to_i, reason, resp_headers, '', nil, presented, embedded_request?(env), resets) if store_redirect
            end
            close_rack_body(resp_body)
            raise StandardError, message if message

            return nil
          when 'opaque_redirect'
            # The render bytes must be the DECODED body (like the terminal hop below) — a
            # no-Location 3xx served with Content-Encoding otherwise commits gzip bytes
            # as the document when a navigation renders them.
            rendered = decode_content_encoding(read_rack_body(resp_body), resp_headers) or return nil
            return Native.opaque_redirect_wire(status.to_i, resp_headers, rendered, target)
          when 'follow'
            store_redirect, to_get = args
            # Log this hop (3xx) before method/body are rewritten for the next, and store the redirect itself (a
            # cacheable 3xx with freshness) BEFORE following it, so a later only-if-cached / force-cache request can follow
            # the chain from the cache (request-cache "uses cached … redirects").
            trace_network(method, target, status, hop_headers, body, resp_headers, nil, t0, true)
            @http_cache.store(target, status.to_i, reason, resp_headers, '', nil, presented, embedded_request?(env), resets) if store_redirect
            body = nil if to_get
            close_rack_body(resp_body)
            plan.time_hop(resp_headers)
            redirected_at = server_slept
            next
          end
          kind, null_body, store, expose, tainted = args
          timing = plan.timing(resp_headers, redirected_at - began, responded_at - redirected_at, interim_at && interim_at - redirected_at)
          if stream
            trace_network(method, target, status, hop_headers, body, resp_headers, nil, t0, false)
            return [status.to_i, expose.nil? ? resp_headers : cors_exposed_headers(resp_headers, expose), resp_body, target, plan.redirected?, timing]
          end
          # (…a body the wire cut short read as far as it came, and then fails — no response the cache keeps)
          cut_short = resp_body.is_a?(CutShortBody)
          endless   = nil
          body_str  = if in_parts && !cut_short && may_be_endless?(resp_body)
                        read_rack_body(resp_body) {|bound| endless = bound }
                      else
                        read_rack_body(resp_body)
                      end
          # A HEAD response, and a null-body status (204/205/304), have NO body — the UA
          # discards whatever the server sent and exposes response.body as null
          # (response-method HEAD; response-null-body).
          body_str = '' if null_body
          # The UA transparently decodes a Content-Encoding'd body; the header stays, the bytes are inflated
          # (response-data-gzip / -deflate), and one that fails to decode fails as it is read, as one cut short does —
          # the response has come by then: a `fetch()` resolves, a load fails (Chrome 159 and Firefox 162). The size on
          # the wire is what Resource Timing's `encodedBodySize` reports.
          encoded_size = body_str.bytesize
          decoded      = decode_content_encoding(body_str, resp_headers)
          cut_short  ||= decoded.nil?
          body_str     = decoded || ''
          if endless
            outcome = cut_short ? 'nothing of what came decodes, and it fails as it is read' : 'the page has what came, and its stream stays open'
            warn "[capybara-simulated] #{method} #{target}: the body was cut at #{endless}, its app told its client is gone (Errno::EPIPE); #{outcome}"

            # (…one cut that came coded has no parts, which are its coded bytes': all it decodes to as its head comes)
            if body_str.bytesize != encoded_size
              counted         = Thread.current.thread_variable_get(:csim_server_slept)
              counted[:paced] = [counted[:paced].first, body_str.bytesize]
            end
            endless = nil if cut_short
          end
          # A cross-origin response only EXPOSES the CORS-safelisted response headers plus those its
          # Access-Control-Expose-Headers names (`*` all); trace, Set-Cookie and the cache see the full set.
          exposed_headers = expose.nil? ? resp_headers : cors_exposed_headers(resp_headers, expose)
          trace_network(method, target, status, hop_headers, body, resp_headers, body_str, t0, false)
          @http_cache.store(target, status.to_i, reason, resp_headers, body_str, encoded_size, presented, embedded_request?(env), resets) if store && !cut_short && !endless
          # A no-cors cross-origin response is OPAQUE: status 0, empty body, no exposed headers, empty URL (cors-basic
          # "Opaque filter") — what its load's own steps read past the filter beside it (response_wire.rs).
          if kind == 'opaque'
            out = Native.opaque_response_wire(status.to_i, resp_headers, body_str, target, encoded_size, body_raw) or return nil
            out['body_error'] = true if cut_short
            out['endless']    = true if endless
            return out.merge!('timing' => timing)
          end

          out = Native.response_wire(status.to_i, exposed_headers, body_str, target, redirected: plan.redirected?, type: kind, body_null: null_body, body_cut_short: cut_short, body_raw: body_raw, encoded: encoded_size, status_text: reason, raw_headers: resp_headers)
          out['endless'] = true if endless && out
          return chain_response(out, plan, tainted, timing)
        end
      rescue StandardError => e
        warn "[capybara-simulated] rack_fetch failed: #{e.class}: #{e.message[0, 200]}"
        nil
      end

      # Cap per-body capture so one big asset/response can't bloat the
      # trace. Generous (this is a local debugging artifact).
      NETWORK_BODY_CAP = 256 * 1024

      # Enriched network log for the trace: response content-type / byte
      # size / elapsed ms / redirect flag, plus request + response headers
      # and bodies (devtools-style). No-ops — and skips all the lookups —
      # unless a trace is recording, so the fetch hot path is unaffected
      # when tracing is off.
      def trace_network(method, url, status, req_headers, req_body, resp_headers, resp_body, t0, redirected)
        return unless @trace
        ct = header_field(resp_headers, 'content-type')
        ct = header_text(ct).split(';', 2).first&.strip if ct   # "" → split is [] → first is nil
        size = if resp_body
                 resp_body.bytesize
               elsif (cl = header_field(resp_headers, 'content-length'))
                 header_text(cl).to_i
               end
        log_network(method, url, status,
                    content_type:     (ct if ct.is_a?(String)),
                    size:             size,
                    duration_ms:      (t0 && ((Process.clock_gettime(Process::CLOCK_MONOTONIC) - t0) * 1000).round),
                    redirected:       (redirected || nil),
                    request_headers:  normalize_trace_headers(req_headers),
                    request_body:     (req_body && !req_body.to_s.empty? ? cap_trace_body(req_body) : nil),
                    response_headers: normalize_trace_headers(resp_headers),
                    response_body:    (resp_body ? cap_trace_body(resp_body) : nil))
      rescue StandardError => e
        # A trace-logging bug must NEVER break the real fetch: rack_fetch's
        # own `rescue StandardError` would otherwise swallow it and return
        # nil, so the asset (e.g. jQuery) silently fails to load. Drop the
        # log entry instead.
        warn "capybara-simulated: trace network log failed: #{e.class}: #{e.message}"
      end

      # JSON-safe body for the trace: binary (non-UTF-8) bodies become a
      # placeholder rather than mojibake, and long bodies are truncated
      # (scrubbed so a mid-codepoint cut can't yield invalid UTF-8).
      #
      # Rack response bodies are ASCII-8BIT (BINARY); reinterpret the bytes as
      # UTF-8 up front and keep working in UTF-8 throughout. Otherwise a body
      # whose bytes ARE valid UTF-8 but stays BINARY-tagged would flow out of
      # here still BINARY, and the first concat with a UTF-8 string (the
      # truncation marker here, or the trace-buffer / JSON serialization
      # downstream) raises Encoding::CompatibilityError on any byte ≥ 0x80.
      def cap_trace_body(body)
        s = body.to_s.dup.force_encoding('UTF-8')
        return "[binary, #{s.bytesize} bytes]" unless s.valid_encoding?
        s.bytesize > NETWORK_BODY_CAP ? (s.byteslice(0, NETWORK_BODY_CAP).scrub + "\n…[truncated, #{s.bytesize} bytes total]") : s
      end

      # Each of the headers as one line of text, of the bytes on the wire.
      def normalize_trace_headers(headers)
        headers&.to_h {|k, v| [k.to_s, header_text(v)] }
      end

      # CGI convention: `Content-Type` and `Content-Length` land in env
      # *without* the HTTP_ prefix. Rails / Rack params parsing reads
      # `CONTENT_TYPE` and dispatches JSON / multipart parsers off it;
      # sending it as `HTTP_CONTENT_TYPE` lets the request through but
      # with the default `text/plain`, so JSON bodies from
      # `@rails/request.js` never deserialise and the server reads an
      # empty params hash.
      def apply_request_headers(env, headers)
        # Preserve the author's exact header names (casing + token chars) alongside the
        # CGI-mangled HTTP_* keys: the Rack env upcases names and drops non-alphanumerics
        # (Status-URI → HTTP_STATUS_URI, a tchar-only name → an unrecoverable key), but a
        # .py echo handler (inspect-headers / echo-headers) reports the names verbatim.
        # run_py_handler reads this side list to emit the original names.
        raw = (env['csim.raw_request_headers'] ||= []) if @@capture_raw_request_headers
        headers.each {|k, v|
          raw << [k.to_s, v.to_s] if raw
          name = k.to_s.upcase.tr('-', '_')
          case name
          when 'CONTENT_TYPE', 'CONTENT_LENGTH' then env[name] = v.to_s
          else env["HTTP_#{name}"] = v.to_s
          end
        }
      end

      # A document as `loadDocument` takes it: its BYTES (BINARY-tagged, a Uint8Array to V8), decoded as it loads
      # by HTML's encoding sniffing — or, with none, the empty string: about:blank and a blank response are UTF-8.
      def document_payload(bytes)
        bytes.to_s.empty? ? '' : bytes.to_s.b
      end

      # A Rack body's bytes as one String, read no further than `limit` where one is given (what is past a message's
      # length is the next message's, which may never end), the body closed once its caller is done with it, as Rack
      # says — its reading the app's too (`in_app_call`): a body may stream as the app goes. Read through `each`: `to_s`
      # on a streaming body is its inspect form, which once shipped 43-byte `#<Rack::Files…>` strings to the engine for big
      # assets like jquery.js. Copied no more than it must be: a body of one chunk — a Sprockets asset's source, a
      # Propshaft one's, a body framed here already — is that chunk, its buffer shared (a body that rewrites its buffer for
      # a next chunk detaches its own), and a file a body names (Rack's `to_path`, whose contents are what `each` gives —
      # Rack::Files's 8 KiB parts) is read whole where it is the `limit` long its message is. An app's bundle of megabytes
      # copied twice per fetch was most of what a cold HTTP cache cost the host beyond the app's own serving, and its
      # malloc pressure a Ruby GC every few fetches.
      # (…its server's sleeps between its chunks noted where they are counted, `server_timed`: flat pairs, the ms it had slept
      # as the body began to be sent, then at each chunk that came after another sleep, and at its end, with the bytes that
      # had come by then)
      # (…with a block, a body of no end is cut, and the block told at which bound: ENDLESS_SLEPT_MS of its app's sleeps,
      # ENDLESS_WRITES or ENDLESS_BYTES. What the app writes next raises Errno::EPIPE, as a server's write does once its client
      # is gone. One that rescues that and writes on is left at the WRITES_TO_NOBODY-th such write: the `each` it writes in is
      # broken out of, which no `rescue` stops — in a fiber or a thread of the app's own a LocalJumpError, which one does)
      def read_rack_body(body, limit = nil)
        counted = Thread.current.thread_variable_get(:csim_server_slept) || {slept: 0}
        paced   = []
        # (…what it had slept as the last chunk came: `seen` nil once the body is cut, one comparison a chunk telling of either)
        at    = seen = counted[:slept]
        bound = nil
        # (…its writes, and those after the cut)
        writes = unheard = 0
        # (…at which of them its length is looked at, a call that costs as much as the rest: each, every so many, or none)
        look_at = limit || block_given? ? 1 : Float::INFINITY
        ends_at = block_given? ? at + ENDLESS_SLEPT_MS : Float::INFINITY
        in_app_call {
          begin
            path = body.to_path if limit && body.respond_to?(:to_path)
            next File.binread(path) if path && File.size?(path) == limit

            first = buf = nil
            if body.respond_to?(:each)
              begin
                body.each do |chunk|
                  if counted[:slept] != seen
                    if bound
                      break if (unheard += 1) > WRITES_TO_NOBODY

                      raise Errno::EPIPE
                    end
                    paced.push at, (buf || first).to_s.bytesize
                    seen = at = counted[:slept]
                    bound, seen = "#{ENDLESS_SLEPT_MS / 1000} s of its app's sleeps", nil if at > ends_at
                  end
                  if buf
                    buf << chunk.to_s
                  elsif first
                    buf = +'' << first << chunk.to_s
                  else
                    first = String.new(chunk.to_s)
                  end
                  next if (writes += 1) < look_at

                  size = (buf || first).bytesize
                  if limit
                    break if size >= limit
                  elsif writes >= ENDLESS_WRITES
                    bound, seen = "#{ENDLESS_WRITES} writes", nil
                  elsif size >= ENDLESS_BYTES
                    bound, seen = "#{ENDLESS_BYTES >> 20} MiB", nil
                  else
                    # (…again where writes as long as these come to the bound, if that is sooner, and by twice as many as there
                    # have been: a short one may come before long ones)
                    look_at += (writes * (ENDLESS_BYTES - size)).ceildiv(size + 1).clamp(1, [WRITES_A_LOOK, writes, ENDLESS_WRITES - writes].min)
                  end
                end
              rescue StandardError
                # (…told that its client is gone, whatever it makes of that is its own)
                raise if unheard.zero?
              end
            end
            read = buf || first || +''
            if unheard.positive?
              counted[:paced] = paced.push(at, read.bytesize)
              yield bound
            elsif !(paced.empty? && counted[:slept] == at)
              paced.push at, read.bytesize if counted[:slept] != at
              counted[:paced] = paced.push(counted[:slept], read.bytesize)
            end
            read
          ensure
            unheard.zero? ? close_rack_body(body) : close_cut_body(body)
          end
        }
      end
      # How far a body is read that may have no end (`read_rack_body`): as far as no body with an end goes in practice, the page
      # waiting meanwhile. An app's `sleep` takes its real time, so a minute of them is one of the test's, twice what a script
      # may take (`SCRIPT_TIMEOUT`); a writer that never sleeps comes to the other two within about two seconds.
      ENDLESS_SLEPT_MS = 60_000
      ENDLESS_WRITES   = 4_000_000
      ENDLESS_BYTES    = 256 * 1024 * 1024
      WRITES_A_LOOK    = 64
      # …and how often one cut may write to nobody, its sleeps between still the test's real time.
      WRITES_TO_NOBODY = 10
      # …which an Array, what reads as one and a file's (Rack SPEC) may not — one of a length its head tells among them, read
      # already (`framed_response`).
      private def may_be_endless?(body) = body.respond_to?(:each) && !body.respond_to?(:to_ary) && !body.respond_to?(:to_path)
      # …and one let go unread (Rack: a body that responds to `close` is closed once its caller is done with it).
      def close_rack_body(body) = (body.close if body.respond_to?(:close))
      # …and one the driver cut, whose response stands whatever its app raises of that.
      private def close_cut_body(body)
        close_rack_body(body)
      rescue StandardError => e
        warn "[capybara-simulated] a body cut short failed as it was closed: #{e.class}: #{e.message[0, 200]}"
      end

      # A response body with its content codings undone (content_coding.rs: gzip, deflate, br, zstd, stacked last first;
      # one no browser takes left as it came) — nil where it fails to decode, which its fetch takes as a network error.
      def decode_content_encoding(body, headers)
        coding = header_field(headers, 'content-encoding')
        return body if coding.nil? || body.nil? || body.empty?
        Native.content_decoded(body, Array(coding).join(','))   # (Rack 3 may hand the value as an array)
      end

      # What the page's own plan holds (navigation_plan.rs `ownPlanned`, `Native::OWN_*`): a traversal of its session
      # history — and whether the host plans a navigation of a frame.
      private def own_planned = @runtime.call('ownPlanned').to_i
      # The navigation of the page its `location` planned, taken: its URL, whether it replaces the current entry, the
      # document that began it where that is another's than the page's with the Referer it sends, its source's
      # activation, a `blob:` one's blob as it began (location_navigation.rs `navigate`).
      def consume_pending_location
        url, replace, initiator_realm, source, policy, activated, blob, ongoing, document, container, prompted = @runtime.call('takeLocation')
        return unless url
        return in_top_context { commit_javascript_document(url, document) } if document

        # The page's `location` navigates the page, whichever realm's script set it — a frame's own is its container's to
        # navigate (location_navigation.rs `navigate`), an entered one's too — each judged against the document it navigates, by
        # the document that began it, else the page's own. (…none to a fragment of its document, which its realm navigated
        # in place before it planned any: session_history.rs `navigateToFragment`; nor one a top-level traversable
        # refuses: `navigate_top_from`)
        realm, referrer = initiator_realm ? [initiator_realm.to_i, [source, policy]] : [0, nil]
        blob = host_blob(blob)
        in_top_context do
          navigate_top_from(realm, referrer, url, replace: replace, blob: blob, user_activated: activated, ongoing: ongoing&.to_i, container: container, prompted: prompted)
        end
      end
      # The document a `javascript:` URL's string result makes of the page (HTML "navigate to a javascript: URL", navigation_plan.rs
      # `plan_javascript_document`) — its realm's task over, the realm free to go — unasked, as no such navigation "checks if
      # unloading is canceled": at the URL of the document it replaces, in a new entry in place of that one's
      # (session_history.rs `commit_javascript_document`). Of that document's origin, policy container and opener policy,
      # no browsing context group left; its own referrer none, of no request (Chrome keeps the last, Firefox none), and no
      # service worker's client: "reserved environment: null", no fetch for Handle Fetch to set one (Chrome and Firefox: no
      # controller).
      private def commit_javascript_document(url, markup)
        invalidate_find_cache
        # (…a traversal its script asked for goes on after it, the session history's queue not the document's — its task,
        # which the flush below may run, waiting for it, the host's to apply once it is made: both browsers make the
        # document, then traverse)
        @session_history.hold_traversals(true)
        commit_javascript_document!(url, markup)
      ensure
        @session_history.hold_traversals(false)
        # (…those whose tasks found them held, where no document was made after all — a location the flush planned went
        # first: a task again)
        @runtime.call('requeueTraversals') if @session_history.queued?
      end
      private def commit_javascript_document!(url, markup)
        # (…what is due on the page run first, as before any navigation: `flush_outgoing_page_init`. The text asks no more of
        # the ongoing navigation as it finalizes this one, step 2 being behind it — both browsers end on it, a `void` or another
        # `javascript:` URL's begun after it — but where a task of the flush began a location navigation, the one the navigable
        # goes on to, which this one's document would only have stood in front of.)
        flush_outgoing_page_init if @timers_active
        return restore_flushed_nav_intents if @runtime.call('flushedLocation')

        @session_history.commit_javascript_document(url.to_s)
        headers = javascript_document_headers(policy_container(0))
        self.page_url = url
        boot_response_into_ctx(markup, [200, headers], keep_traversals: true, coop: @session_history.opener_policy, controlled: false, javascript: 0)
        @session_history.hold_traversals(false)
        @runtime.call('applyOwnTraversals', true)
        consume_planned_traversal
      end
      # …the response it is recorded as having, HTML's: `text/html;charset=utf-8`, the referrer policy of the policy container
      # it is made with (`container`, the document's it replaces: document_init.rs `javascript`) given as its header — what a
      # later `javascript:` URL's document of it reads none of, taking its own live one. Its CSP list is no header's: the
      # container it is made with outright carries it (a header would make every policy in it a header's).
      private def javascript_document_headers(container)
        policy, _csp = container
        response = {'content-type' => 'text/html;charset=utf-8'}
        response['referrer-policy'] = policy unless policy.to_s.empty?
        response
      end
      # The navigations of frames planned for the host — a frame's own `location`'s, a link's targeting one — taken at the
      # event loop's navigation turn, in the order they were planned (frame_navigation.rs `takeFrameNavigations`): each its URL, whether it
      # replaces the frame's entry, the document that began it and the Referer it sends, the container's `sandbox` as it
      # began — begun with it, what its document's seed and a download its response is take: frame_navigation.rs
      # `frame_sandbox` — its source's activation. (Applying one re-navigates the owning iframe, which disposes the frame's
      # realm — illegal while its location setter is still on the V8 stack.)
      # (…`windows`: the windows' navigations taken first, as they are at every drain point of the frames' — window-realm
      # self-navs are realm navs too — where the caller took them already, not)
      def consume_pending_frame_nav
        @runtime.call('takeFrameNavigations', 'navigate', true).each do |realm_id, url, replace, initiator, source, policy, sandbox, activated, superseded, prompted|
          superseded ||= @requests_alone
          parent    = @runtime.frame_realm_parent(realm_id)
          container = frame_container_handle(realm_id, parent)
          referrer  = [source, policy]
          invalidate_find_cache
          # (…made by the initiator's document: what a download its response is may be saved by)
          from_document(initiator) do
            navigate_frame_realm(realm_id, url, handling: replace ? :replace : :push, referrer: referrer, initiator: initiator || realm_id, user_activated: activated, sandbox: sandbox, superseded: superseded, prompted: prompted)
          end
        rescue StandardError => e
          log_console('warn', "frame self-navigation failed: #{e.message}")
        ensure
          # (…a superseded one's the form's to finalize, which goes on)
          frame_navigation_finalized(parent, container) unless superseded
        end
      end
      # A frame navigation taken and finalized — its document made, or none (a 204, a download, a failure): the engine's
      # one transition for it (frame-nav.js `frameNavigationFinalized`), by the container's handle in its parent's document,
      # taken before the navigation ran (its realm may be another's after). (…none of a container a navigation of which still
      # awaits its response: `take_awaited_navigations`)
      private def frame_navigation_finalized(parent, container)
        return if @requests_alone || @awaited_navigations.any? {|a| a.container == [parent, container] && a.navigation.ongoing? }

        frame_realm_host_call(parent, 'frameNavigationFinalizedAt', container) unless parent.nil? || container.to_i.zero?
      rescue StandardError
        nil
      end
      # The navigations the windows `window.open` made in this isolate planned of their own — each in its realm's plan,
      # as the page's are (navigation_plan.rs `takeWindowNavigations`: none of a window closed since, HTML "cannot
      # navigate") — taken in the order they were planned, each window's document made again in place: a location's to
      # its URL, by the document that began it (its own where no other did), a `blob:` one's of the blob it began with; a
      # reload's to the URL its document is at, a `blob:` one's of its blob; a traversal's of its session history to the
      # entry it goes to, referred as that entry's document was (session_history.rs `applyTraversal`) — or,
      # one that keeps its document, its frames' each to theirs (`traverse_navigables_of`).
      # (None asked for where no window was opened.)
      # …the window's whose plan was made first, as the one queue takes it (`take_planned`).
      # (…a traversal a script queued that makes a window's document again applied first, as the page's are: its task's the
      # host's now — history.js `applyWindowTraversals`)
      def consume_pending_window_nav
        return if @runtime.window_realms.empty?

        @runtime.call('applyWindowTraversals')
        navs = @runtime.call('takeWindowNavigations', true)
        navs.each do |realm_id, kind, *plan|
          # (…a reload's waiting on the tasks queued on its window's event loop before it, run first, taken a round later:
          # `run_queued_before_reload`)
          next run_queued_before_reload(realm_id, plan[0]) if kind == 'queued'
          # (…a traversal that keeps the window's document, moving a frame of it, applied as the page's frames' are)
          next traverse_navigables_of(realm_id, *plan) if kind == 'traverse_navigables'
          # (…a `javascript:` URL's document, its URL and its markup: `plan_javascript_document`)
          next commit_window_javascript_document(realm_id, *plan.values_at(0, 8)) if kind == 'javascript'
          # (…a form's, of its own document or another's: its realm, its request, and its route and Referer:
          # `submission_route`)
          if kind == 'submit'
            source, spec, *route = plan
            next from_document(source) { submit_routed_form(source, spec, submission_route(*route)) }
          end
          # (…one a traversal of the window ends, told and asked of all the same: navigation_plan.rs `NavigationPlan::ended`)
          next ask_of_ended_submission(realm_id, *plan) if kind == 'ended'

          # (…a traversal that makes its document again, applied as the page's are)
          next traverse_window(realm_id, *plan) if kind == 'traverse'

          navigate_window_realm(realm_id, kind, plan)
        rescue StandardError => e
          log_console('warn', "window realm self-navigation failed: #{e.message}")
        end
      end
      private def ask_of_ended_submission(window, source, spec, *route)
        method, url = form_request(spec, spec['action'].to_s)
        return unless method && submission_navigates?(source, spec, submission_route(*route), url, method != 'GET')

        @runtime.realm_call window, 'askToUnload', window
      end
      # …one of them — or the driver's own, the user's (`by_user`: Capybara's `visit` / `refresh` in the window, which no
      # document initiates — its request's `Sec-Fetch-Site: none`, an about:blank one's origin a new opaque one, its
      # referrer none; what the app raises raised to the test, as a visit of the page's is) — the window's next document's
      # realm returned, nil where it made none. (…the response it was made of kept as the window's, `status_code`)
      # (…`post` a form's `[body, content type]`, its document's request a POST)
      # What it does to the window's session history and what it comes to are the engine's, as the page's are
      # (navigate.rs, navigation_commit.rs: `navigate`): its entry — or a replay's step — committed
      # as it makes a document, of the request its redirects made it, the history left as it is where it makes none; the
      # window's target name; the document it makes — each answer a step this host takes (`commit_window_navigation`).
      def navigate_window_realm(realm_id, kind, plan, by_user: false, post: nil, form_check: nil)
        invalidate_find_cache
        history = window_history(realm_id) or return
        case kind
        when 'location'
          url, replace, initiator, source, policy, activated, blob, begun, _document, container, prompted = plan
          handling = replace ? 'replace' : 'push'
        when 'reload'
          activated, blob, url = plan
          prompted = !by_user
          url    ||= @runtime.realm_url(realm_id)
          id, handling = history.active(0), 'reload'
        when 'traverse'
          at, id, by_user = plan
          handling = 'traverse'
        end
        # (…a replay's of an entry still there, at its URL: one pruned since it was planned makes nothing)
        return unless url || history.entry(id).key?(:url)

        # …made by the document that navigates it — or, that one gone since it began it, by the URL and the policy it
        # referred by then (`source`, `policy`: its source snapshot params); a script's reload or traversal by the window's
        # document, "as if navigable navigated itself", referred as that document refers; the user's by none, as the
        # page's (`replay_history_entry`) — its client the window's, Sec-Fetch-Site a user's (navigate.rs `request`).
        initiator ||= realm_id unless by_user
        navigation = new_navigation({
          kind:           'window',
          url:            url&.to_s,
          body:           post&.first&.b,
          content_type:   post&.last,
          handling:       handling,
          traversal:      ([at, id] if kind == 'traverse'),
          replayed:       id,
          by_user:        by_user,
          traversable:    history.id,
          begun:          begun&.to_i,
          initiator:      (navigation_source(initiator, form_check: form_check) if initiator),
          referrer:       ([source, policy.to_s] if source),
          # (…its source's policy container as its plan snapshotted it: navigation_plan.rs `Location::container`)
          source_policy:  container,
          activated:      activated == true,
          defers:         true,
          client:         (navigation_source(realm_id) if by_user),
          leaving_origin: document_origin(realm_id),
          opened:         @runtime.call('windowHasOpener', realm_id) == true,
          blob:           (blob = host_blob(blob)) && [blob[:type], blob[:bytes].to_s],
          prompted:       prompted == true
        }) { [true, nil, sw_replaced_document(realm_id)] }
        plan = {kind: kind, referred: (history.text(id, :referer) if id)}
        navigate_with(navigation, NavigationHost.new(kind: :window, realm: realm_id, history: history, initiator: initiator, source: source, by_user: by_user, plan: plan))
      end
      # …its navigation `fetch` ended in `step` (navigation_commit.rs `Step`, its session history done with as that
      # says): the document it makes replacing the one the window is at — of its last hop `hop`'s response (`document`
      # its body), of a local scheme's (a `blob:` URL's `blob`, about:blank of its initiator's origins and its referrer
      # — document_init.rs `creator`: the navigation's Referer, a traversal's its entry's — none the user's) — or none,
      # a download saved by the document of realm `source`. What the document is made of the engine's (document_init.rs,
      # as the page's: `boot_response_into_ctx`): `made` what the navigation makes of it besides its response
      # (navigation_commit.rs `Step::made`), to which the host adds what it names of its realms and its response.
      private def commit_window_navigation(fetch, host, (step, type, payload), hop, document, blob, made)
        realm_id, history, kind = host.realm, host.history, host.plan[:kind]
        source = host.initiator || realm_id
        url  = fetch.target
        referrer  = fetch.referrer
        case step
        # (…a 204 / 205: the window stays, no download after it closing it)
        when 'none'
          history.opening = false
          return
        when 'download'
          headers, body = hop ? [hop.headers, hop.rack_body || [hop.document]] : [{'content-type' => type.to_s}, [(payload || blob[:bytes]).to_s]]
          from_document(source) { save_downloaded_response(url, headers, body) }
          @runtime.realm_call(realm_id, 'closeWindow') if history.close_for_download
          return
        # (…a network error an error document at the URL it failed at, as the page's is: `commit_error_document`)
        when 'error'
          body, response = '', [0, {'content-type' => 'text/html'}]
        when 'inline'
          body = ''
        # (…about:blank a new empty document — HTML "navigate" to a URL matching about:blank, its reload too, which Chrome
        # measured makes a new one, its writes gone — of the initiator's origin and base URL, referred by the initiator as
        # its policy says (Chrome: its origin) — a reload as the document it replaces was, HTML's reload reusing its
        # document state's referrer; the user's of a new opaque origin, no referrer)
        when 'about_blank'
          body = ''
          unless host.by_user && kind != 'traverse'
            made[:creator] = [source, realm_id]
            # (…a reload's referrer the document's it replaces, the engine's to read: document_init.rs `reload_referrer`)
            made[:reload_referrer] = realm_id if kind == 'reload'
            # (…another's referred as its request would be — a traversal's as its entry was, sent as it is)
            referrer = host.plan[:referred] if kind == 'traverse'
          end
        when 'blob_document'
          body = document_payload(blob[:bytes])
        # (…the document of its response, the Referer it sent its referrer, its reserved client its own)
        when 'document'
          body = document_payload(hop ? document : payload)
          made.update(status: hop.status, headers: hop.headers) if hop
        end
        response ||= [hop.status, hop.headers] if hop
        sw  = [@sw_partition, Native.site(url).to_s] if hop && http_url?(url) && sw_registered?
        init = document_init(url, referrer: referrer.to_s, sw: sw, entry: active_entry(history), **made)
        client_id = hop&.client_id if %w[document inline].include?(step)
        # (…a response whose opener policy its browsing context group cannot hold, a group of its own: the window leaves
        # this isolate for a Browser of its own, the document it makes that one's — HTML "obtain a browsing context to
        # use for a navigation response")
        # (…decided before the document it replaces unloads, its policy committed after: `replace_window_document`)
        switch, = history.opener_policy_verdict(init['openerPolicy'], init['responseOrigin'], fetch.coop_switch?) { coop_leaving_facts(realm_id) }
        if switch && @driver.respond_to?(:move_window_to_new_group)
          moved = {
            init:      made_elsewhere(made, init),
            referrer:  init['referrer'],
            client_id: client_id,
            blob:      (blob.merge(type: init['contentType']) if step == 'blob_document')
          }
          return @driver.move_window_to_new_group(self, realm_id, url, response || [200, {'content-type' => init['contentType'] || 'text/html'}], body, moved)
        end
        # (…a replay's document made with its entry's classic history API state — `history.state` before its scripts run,
        # HTML "update document for history step application" — as the step left it: none where its origin changed,
        # navigation_commit.rs; the window's next Browser's to take where it leaves for one: `boot_response_into_ctx`)
        if (state = history.take_starting_state)
          init['historyState'] = state
        end
        new_id = replace_window_document(realm_id, body, init, client_id: client_id, reuses: kind == 'location', opener_policy: init['openerPolicy'])
        return unless new_id

        window_document_responded(new_id, response || [200, {'content-type' => init['contentType'] || 'text/html'}])
        retarget_scope(realm_id, new_id)
        new_id
      end
      # …what the navigation made of the document, `made`, for a Browser of its own the window leaves for to make it with:
      # what the engine read of this isolate's documents for it (`init`, document_init.rs: an about:blank one's initiator's
      # origins and base URL, a reload's referrer) as it read them, the other isolate having none of them.
      private def made_elsewhere(made, init)
        read = made.key?(:creator) || made.key?(:about_origin)
        made = made.except(:status, :headers, :creator, :reload_referrer, :about_origin, :replay)
        read ? made.merge(origin: init['origin'], location_origin: init['locationOrigin'], about_base: init['aboutBase']) : made
      end
      # …the document it makes replacing the one it is at, the window's next document's realm returned: `init` what the
      # document is made of (`document_init`), `client_id` the client its navigation reserved. (…`reuses` where its initial
      # about:blank's realm is the one a document of its origin is loaded into, its Window kept — and its Document object,
      # renewed: a location's, a `javascript:` URL's) (…`keep_traversals` the traversals the document it replaces queued
      # going on after it: a `javascript:` URL's, as the page's: `boot_response_into_ctx`)
      # (…`opener_policy` the one its navigation's response committed, the window's traversable's once the document it
      # replaces unloaded, as the page's: `commit_coop`)
      private def replace_window_document(realm_id, body, init, client_id: nil, reuses:, keep_traversals: false, opener_policy: nil)
        keeps = reuses && @runtime.realm_call(realm_id, 'keepsWindowFor', init['url'], init['csp'], *init['origin'])
        # (…the document it replaces gone in the order every commit takes, as the page's: `commit_steps` — unloaded first,
        # its frames' with it, while its realms still live, an initial about:blank's too, its renewed Document visible all
        # the same; the entry it leaves taking its controls' state as its handlers left it, which a traversal back to it
        # restores — none of an initial about:blank, which no entry is of; then the window's session history the next
        # document's: its document state the one `window.name` reads, the traversals the one it replaces queued let go of
        # with it — but a `javascript:` URL's — its opener policy the response's, its frames new navigables)
        history = window_history(realm_id)
        commit_steps(
          unload:           -> { @runtime.realm_call(realm_id, 'fireWindowUnloadDeep') },
          save_state:       lambda {
            next unless history && (id = history.take_leaving) && (state = @runtime.realm_call(realm_id, 'capturePersistedState', id))

            history.update(id, {form_state: state})
          },
          show:             -> { history&.show },
          clear_traversals: -> { history&.clear_queued unless keep_traversals },
          commit_policy:    -> { history&.commit_opener_policy(opener_policy) if opener_policy },
          discard:          -> { history&.rebuilt }
        )
        return @runtime.reuse_window_realm(realm_id, body.to_s, init, client_id: client_id) if keeps

        @runtime.reload_window_realm(realm_id, body.to_s, init, client_id: client_id, viewport: @runtime.realm_call(realm_id, 'viewportSize'))
      end
      # The document a `javascript:` URL's string result makes of window realm `realm_id` (`commit_javascript_document`, the
      # page's), its entry the engine's (session_history.rs `commit_javascript_document`).
      private def commit_window_javascript_document(realm_id, url, markup)
        invalidate_find_cache
        history = window_history(realm_id)
        return unless history

        history.commit_javascript_document(url.to_s)
        headers = javascript_document_headers(policy_container(realm_id))
        init    = document_init(url, headers: headers, javascript: realm_id, entry: active_entry(history))
        new_id = replace_window_document(realm_id, markup, init, reuses: true, keep_traversals: true)
        return unless new_id

        window_document_responded(new_id, [200, headers])
        retarget_scope(realm_id, new_id)
        # (…a traversal its script asked for applied after it, as the page's is: `commit_javascript_document`)
        @runtime.realm_call(new_id, 'applyOwnTraversals', true)
        new_id
      end
      # The session history of window realm `realm`'s document — its traversable's, a window `window.open` made in this
      # isolate (`traversable_history`).
      private def window_history(realm) = traversable_history(@runtime.frame_realm_tree(realm)[4])
      # The page's reload its `location.reload()` planned (navigation_plan.rs `plan_reload`), taken after the call returns:
      # running it inside the V8 call would rebuild the Context under it, which V8 terminates with a
      # `ScriptTerminatedError`. (…`activated` whether the page had transient activation as it was called)
      # (…the tasks queued on the page's event loop before it run first: `run_queued_before_reload`)
      def consume_pending_reload
        activated = @runtime.call('takeReload')
        if activated.is_a?(Array)
          run_queued_before_reload(0, activated[0])
          activated = @runtime.call('takeReload')
        end
        from_document(0) { refresh(user_activated: activated, through_ui: false) } unless activated.nil? || activated.is_a?(Array)
      end
      # …what the navigation turn made due (timers.js `queueNavigationTurn`) taken as the step it ended is left, what is
      # due after it to run after it — none for the flush of a page being left, whose plans go with it unless it stays
      # (`flush_outgoing_page_init`), nor of the settle a navigation being taken commits with, whose document's next
      # navigation the drain after it takes: a frame reloading itself as it loads nests no deeper. Whether it took any.
      # …the navigation turn run where one was queued since it was last asked (`navigation_turn_queued=`, told by the bindings
      # as they queue one): no call into the isolate on a drain of a page with none.
      attr_writer :navigation_turn_queued
      private def run_navigation_turn
        @navigation_turn_queued = @runtime.run_navigation_turn(SETTLE_MAX_ITER_TASKS) if @navigation_turn_queued
      end
      def take_frame_navigations_due
        return false if @flushing_outgoing_page || @taking_frame_navigations

        # (…the forms' first, each a task HTML "plan to navigate" queued, which runs ahead of the parallel steps a navigation
        # of the form's own document is at: a frame's form into its sibling goes on as its `location` is set after it)
        @taking_frame_navigations = true
        begin
          take_awaited_navigations
          # (…a traversal queued with them applied first, the one queue's: what a form after it navigates pushes from its step;
          # what the documents they made planned meanwhile, due already — the settle's step ran its turn — another turn's:
          # the driver waits for it, as it does for any task — in the order they were planned: `take_planned`)
          apply_planned_traversals_before_navigations(at_turn: true)
          take_planned(TURN_PLANS)
          # (…and the page asked of the link or the form that navigates it on as the response of its navigation is awaited)
          if @response_awaited
            ask_of_page_plan
            @navigation_overtaken = !@runtime.call('plannedNext', PAGE_NAVIGATIONS, 0).negative?
          else
            tell_planned_submission
            @step_cut ||= @step_ends_at_plan && page_goes_on?
          end
        ensure
          @taking_frame_navigations = false
        end
        @runtime.call('queueNavigationTurn') if own_planned.anybits?(Native::OWN_FRAMES_PLANNED)
        true
      end
      # Whether the page is to go on to a navigation begun as the response of another was awaited, which that ended: its request is
      # made at once in Chrome 159 and Firefox 162 (2026-12-29), so at the time it was begun here, the server's rest of the time
      # over the first no time of the page's.
      def navigation_overtaken? = @navigation_overtaken
      # …and a poll's step or a settle's, taken in the block, ends there as well: its request is made at the time a task of it
      # began it, the page's timers running on only as its server takes its time (Chrome 159 and Firefox 162, 2026-12-29). The
      # clock is where that task's own time put it, a time of the page's alone, as at any step's end. Whether it did is
      # `step_cut?`'s, until what the page planned is taken (`drain_pending_navigation`).
      private def ending_at_page_plan(ends = true)
        prior, @step_ends_at_plan = @step_ends_at_plan, ends
        @step_cut                 = false
        yield
      ensure
        @step_ends_at_plan = prior
      end
      def step_cut? = @step_cut
      # …whether the page has planned to go on to another document, or to its own again.
      private def page_goes_on?(departures = PAGE_DEPARTURES) = !@runtime.call('plannedNext', departures, 0).negative?
      # A reload's history step unloads the document by a task HTML "apply the history step" queues (step 12) on its event
      # loop after those queued on it by then — a `javascript:` URL's begun in the same task among them, before the reload or
      # after it: those run first, in the realm `realm` whose document it reloads, until none queued by the mark the take
      # of the reload answered instead of it is left (`mark`: navigation_plan.rs `reload_queued`) — none of a repeating
      # timer's later ones. (…a navigation one of them begins outruns the reload, whose history step is taken only after:
      # the traversal queue runs in parallel with the document's tasks — Chrome and Firefox navigate, not reload)
      private def run_queued_before_reload(realm, mark)
        @runtime.realm_call(realm, 'runQueued', mark.to_i)
      end
      # The reloads of frames planned for the host (frame_navigation.rs `plan_reload`), taken at the event loop's
      # navigation turn, behind the tasks queued before it.
      def consume_pending_frame_reload
        reloads = @runtime.call('takeFrameNavigations', 'reload', true)
        reloads.each do |realm_id, reload_url|
          parent    = @runtime.frame_realm_parent(realm_id)
          container = frame_container_handle(realm_id, parent)
          invalidate_find_cache
          # (…its session history entry's request made again — an HTTP(S) one's, a POST's re-posting (isReloadNavigation),
          # referred as its document state keeps (`navigate_realm_self`); any other by its container's own path, which reuses
          # the bytes it kept — a blob's surviving a revoke, a srcdoc's)
          _, id = frame_entry(realm_id)
          leave_frame_entry(realm_id, reload_url) unless @requests_alone
          if id && Native.frame_route(reload_url.to_s, 'GET') == 'fetch' && @runtime.frame_realm_alive?(realm_id)
            navigate_realm_self(realm_id, reload_url, handling: 'reload', replayed: id, initiator: realm_id, superseded: @requests_alone, prompted: true)
          elsif !@requests_alone
            # (…by the realm whose document holds its container: a nested frame's, its parent frame's)
            frame_realm_host_call(parent, 'reloadFrameByRealm', realm_id, reload_url)
          end
        rescue StandardError => e
          log_console('warn', "frame self-reload failed: #{e.message}")
        ensure
          frame_navigation_finalized(parent, container)
        end
      end
      def consume_pending_page_submission
        realm_id, spec, *route = @runtime.call('takeFrameSubmission')
        return unless realm_id

        invalidate_find_cache
        submit_routed_form(realm_id, spec, submission_route(*route))
      rescue StandardError => e
        log_console('warn', "nested-context form submission failed: #{e.message}")
      end
      # The submissions the host routes — of frames' documents, and any into a frame its target chose — taken at the
      # navigation turn one at a time in the order they were made (navigation_plan.rs `takeRoutedSubmission`: the frame one
      # chose may have a new document by the next): each its realm, its request, the navigable its target chose
      # (`submission_route`'s) and its Referer. (Never while the form's `submit()` is still on the V8 stack.) A frame's
      # navigation finalized with it, as `consume_pending_frame_nav`'s, what it made or not, by its container taken before
      # it ran.
      def consume_pending_frame_submit
        if (realm_id, spec, *route = @runtime.call('takeRoutedSubmission', @requests_alone))
          invalidate_find_cache
          route = submission_route(*route)
          frame = route[:at] if route[:how] == :frame
          parent = frame && @runtime.frame_realm_parent(frame)
          container = parent && frame_container_handle(frame, parent)
          begin
            from_document(realm_id) { submit_routed_form(realm_id, spec, route) }
          rescue StandardError => e
            log_console('warn', "nested-context form submission failed: #{e.message}")
          ensure
            frame_navigation_finalized(parent, container)
          end
        end
      end
      # ── Frame session history ──────────────────────────────────────────────
      # A nested browsing context (iframe) keeps its entries in its top-level traversable's joint session history
      # (session_history.rs) — the page's, or that of a window `window.open` made in this isolate: a nested history of its
      # parent's document state, by its navigable (navigables.rs's id for it: a container removed and inserted again has a
      # new one), each entry's form-control state captured for restoration (HTML "persisted user state" / bfcache). Its
      # `history.back()` traverses that history, as its top-level document's does (`apply_history_step`).
      #
      # Navigable of frame realm `realm_id`, its parent's (0 the top-level one), the parent realm, and the session history
      # its entries are in — nil for a realm that is no frame (session_history.rs `frame_navigable`).
      def frame_navigable(realm_id)
        return nil if realm_id.to_i.zero?

        nav, parent_nav, parent, traversable = @runtime.realm_direct_call(0, 'frameNavigable', realm_id.to_i)
        (history = nav && traversable_history(traversable)) && [nav, parent_nav, parent, history]
      end
      # The session history numbered `id`: the page's own, or a window's of this isolate (session_history.rs
      # `SessionHistory.of`) — nil for none.
      private def traversable_history(id)
        return nil if id.zero?

        id == @session_history.id ? @session_history : Native::SessionHistory.of(id)
      end
      # …what a frame's document at `url` is made of (`document_init`) in frame realm `realm`, its container's document realm
      # `parent`'s: its response's fields as its build read them (`response`, frame_response.rs, by the same reader as
      # `headers`, the response's own where the host has them) — a local URL's policy container its initiator's
      # (`initiator`: the document that began its navigation where another than its container's did, frame_response.rs),
      # else its container's document's — and the policy container its navigable's entry kept, a reload's or a
      # traversal's, kept by it where it is a new one's (document_init.rs); where a service worker may control it, a
      # fetch's matched in its top-level site, else (about:blank, srcdoc, a blob) its creator's, its container's document's
      # (Service Workers §2.5.1).
      def frame_document_init(url, parent, realm, status: nil, headers: nil, **made)
        url = url.to_s
        if sw_registered?
          sw = http_url?(url) ? [@sw_partition, blob_partition_site(parent)] : [@sw_partition, nil, @worker_host.client_id(parent.to_i), document_origin(parent)]
        end
        document_init(url.empty? ? 'about:blank' : url, status: status, headers: headers, parent_realm: parent.to_i, sw: sw, frame_entry: realm.to_i, **made)
      end
      # Frame realm `realm_id`'s document made, its referrer `referrer` (its navigation's request's Referer): kept in its
      # session history entry, where it has none yet — the document state's (HTML), which a reload or a traversal to the
      # entry makes its document with again rather than the Referer its own request sends.
      def frame_document_made(realm_id, referrer)
        return unless (history, id = frame_entry(realm_id))

        history.update(id, {referrer: referrer.to_s}) unless history.text(id, :referrer)
      end
      # …the live frame realm of navigable `nav`, or nil.
      def navigable_realm(nav)
        @runtime.navigable_realms(nav).select {|realm| @runtime.frame_realm_alive?(realm) }.max
      end
      # The active entry of frame realm `realm_id`'s navigable, with the session history it is of — `create`, made where
      # it has none (its parent's first), its URL the document's the frame is at, keeping that document's referrer; nil
      # for none (session_history.rs `frame_entry`).
      def frame_entry(realm_id, create: false)
        return nil if realm_id.to_i.zero?

        traversable, id = @runtime.realm_direct_call(0, 'frameEntry', realm_id.to_i, create)
        (history = id && traversable_history(traversable)) && [history, id]
      end
      # A navigation of frame realm `realm_id` to `url` begun — every frame navigation's, a form's, a link's, a location's —
      # and the entry it makes, which only the document it makes puts in the session history (HTML "finalize a
      # cross-document navigation": session_history.rs `begin_frame_entry`, committed by navigation_commit.rs `Commit` as
      # the host's fetch of it ends, or by the host as it makes its document of no fetch: `with_frame_entry`): after the
      # active entry, the joint history's forward steps dropped as it is made — or in place of the active one where
      # `replace` (a `location.replace`, a navigation of a document not completely loaded yet) and in place of the frame's
      # initial about:blank — none of a `javascript:` URL, which runs in the document the frame is at. The outgoing
      # document snapshotted (URL + form state) into the entry it stays at where the next is one after it. Returns the
      # navigation's `FrameEntry`, nil for none.
      # (…whatever its URL, so the entry a reload reads is the document's the frame is at: one a traversal cannot make
      # again alone — a data: one's, a srcdoc one's, whose bytes are its document's — passed over by a traversal,
      # session_history.rs `traversal`)
      def begin_frame_entry(realm_id, url, replace: false, srcdoc: nil)
        return if realm_id.to_i.zero?

        handling, nav, token = V8Runtime.engine_call(@runtime.ctx, 'beginFrameEntry', realm_id.to_i, url.to_s, replace, srcdoc)
        return unless handling

        leave_frame_entry(realm_id) if handling == 'push'
        FrameEntry.new(document_traversable(realm_id), nav, token)
      end
      # The entry a frame's navigation began (`begin_frame_entry`): the session history it is of, its navigable and the
      # navigation's number — made as its document is, or let go where none is: that navigation's alone, never one another
      # began since.
      FrameEntry = Struct.new(:history, :nav, :token) do
        def commit = history&.commit_frame_navigation(nav, token)
        def abandon = history&.abandon_frame_navigation(nav, token)
      end
      # …and one its container's own navigation makes as it commits (dom-nodes.js `recordFrameHistory`): its entry made now.
      def commit_frame_entry(realm_id, url, replace: false, srcdoc: nil)
        begin_frame_entry(realm_id, url, replace: replace, srcdoc: srcdoc)&.commit
      end
      # …and one whose document the host makes of no fetch — a `data:` URL's, about:blank's, a blob's, an error document —
      # its entry (`handling` :push, :replace; none for a replay) handed to the block that makes it (`commit_frame_document`'s
      # `began:`), let go where it makes none (the container gone, its unload refused).
      private def with_frame_entry(realm_id, url, handling)
        began = begin_frame_entry(realm_id, url, replace: handling == :replace) if handling
        yield began
      ensure
        began&.abandon
      end
      # A frame's navigation made no document — a download, a navigation handed off: neither is a navigation of the frame
      # (HTML, Chrome), its entry never made (`Commit`) — the container's `sandbox` the navigation began with let go
      # (frame_navigation.rs `releaseFrameTarget`), and a traversal applying its step told.
      def frame_navigation_made_no_document(realm_id)
        @runtime.call('releaseFrameTarget', realm_id)
        # (…a traversal's told whenever it is — as it makes the frame's document, or after, a navigation of it it deferred
        # made again: session_history.rs `late`)
        nav, _, _, history = frame_navigable(realm_id)
        history&.made_no_document(nav)
      end
      # The session history and navigable of frame realm `realm_id`, yielded while a traversal is applied — whether it
      # asked the frame already (session_history.rs `take_prompted`) — nil while none is.
      private def traversed_frame(realm_id)
        return unless Native::SessionHistory.applying? && (nav, _, _, history = frame_navigable(realm_id))

        yield history, nav
      end
      # The frame realm `realm_id` leaving its current entry: the entry's URL snapshotted now — keeping how it was reached
      # (a POST entry's body and content type: leaving a document doesn't change the request that loaded it, so a later
      # traversal back re-POSTs rather than GET-ing) — and its form state as the document is unloaded, as the next is
      # activated (`frame_document_unloaded`, HTML "save persisted state" in "activate history entry", the commit's
      # `save_state` step as the page's and a window's): what its pagehide / unload handlers left is what a traversal back
      # restores (Chrome). None of a navigation that never commits, whose document stays the entry's.
      # (…`url` its document's URL as the navigation began, where a handler since may have moved its location: a
      # traversal's, which asked it first)
      def leave_frame_entry(realm_id, url = frame_realm_url(realm_id))
        # (…a document no entry was recorded for leaving the entry before it as it is)
        return unless Native.history_recordable_url(url)
        return unless (history, id = frame_entry(realm_id))

        history.leave_frame(realm_id, id, url)
      end
      # A frame's document unloaded (its pagehide and unload fired, its realm still alive): the history entry it leaves,
      # `id` of session history `traversable` (session_history.rs `leftFrameEntry`), takes its form state as its handlers
      # left it.
      def frame_document_unloaded(realm_id, traversable, id)
        traversable_history(traversable)&.update(id, {form_state: capture_frame_state(realm_id, id)})
      end
      # …and its realm disposed: the slots of the fetches it made let go of. (The entry a document left with no unload of it
      # — its navigation made no document, a window of it closed — stays noted under a realm number no realm has again,
      # until the history is rebuilt or cleared: session_history.rs `leaving_frames`.)
      def frame_realm_disposed(realm_id)
        script_fetches_forget_realm(realm_id)
        @window_responses&.delete(realm_id)
      end
      # The referrer policy a response's `Referrer-Policy` header sets — its last valid token (Referrer Policy "parse a
      # referrer policy from a Referrer-Policy header") — nil for none: a redirect's for the next hop, a document's for its
      # policy container (HTML "create and initialize a Document object"), which its `<meta>` elements may set anew.
      def referrer_policy_header(headers)
        rp = header_field(headers || {}, 'referrer-policy') or return nil
        # (…its tokens matched as they are, case and all: an unknown one — `No-Referrer` — none, as the spec's parse has it)
        Native.referrer_policy_header(Array(rp).join(','))
      end
      # The client a subresource request of realm `realm`'s document is made as (Fetch "client"), the engine's (referrer.rs
      # `requestClient`) — a frame gone, the page's:
      # - its URL, whose origin it is of and whose site its cookies and Sec-Fetch-Site are judged by: a local document's
      #   (about:blank, srcdoc, blob:) its creator's;
      # - its origin where that is opaque ('null': a sandboxed document's) — `opaque` where the bindings tell it (a load
      #   the host makes for an image, its document still parsing perhaps), else the realm's;
      # - the realm itself, whose ancestors make it cross-site for cookies;
      # - the referrer and policy it refers by: its document's URL (a srcdoc one's container's) — or `referrer` where the
      #   request names one of its own: a font's sheet's location, an imported module's referring script's base URL, its
      #   initiator (Sec-Fetch-Site, Origin) the client's origin all the same — under the policy the request's element
      #   sets (`element_policy`), else its document's; an opaque one none;
      # - what its Content Security Policy checks the request's redirects by (csp.rs `RequestCheck`, nil for none).
      # Or, a negative `realm`, worker -`realm`'s: its script's URL under the default policy (a worker no document's realm
      # the host may ask from its thread).
      def client_for(realm, element_policy = nil, referrer: nil, opaque: nil)
        realm = realm.to_i
        # (…a worker's, as the network judges it: its script's URL where that is an HTTP(S) one, its origin — an opaque
        # one's `null`, a blob: worker's its creator's — which its URL may not say, and its policy container's referrer
        # policy where the request names none)
        if realm.negative?
          url, origin = @worker_host.worker_request_client(-realm)
          url    = nil unless http_url?(url)
          policy = element_policy.to_s.empty? ? @worker_host.worker_referrer_policy(-realm) : element_policy.to_s
          return {url: url, policy: policy, origin: origin, realm: nil, referrer: referrer || url, initiator: referrer && origin, csp: @worker_host.worker_csp_check(-realm)}
        end
        url, policy, opaque, realm, source, _ancestor, csp = request_client(realm, element_policy, opaque)
        origin = opaque ? 'null' : nil
        {url: url, policy: policy, origin: origin, realm: realm.zero? ? nil : realm, referrer: referrer || source, initiator: referrer && (origin || url_origin(url)), csp: csp}
      end
      # …as the engine answers it: [url, policy, opaque, realm, source, cross-site ancestor, CSP check] — the page's URL
      # alone before the page has a realm to ask. Asked on the page's context directly, as a frame's parser-time requests
      # ask it from inside a V8 callback.
      private def request_client(realm, element_policy = nil, opaque = nil)
        @runtime.realm_direct_call(0, 'requestClient', realm.to_i, element_policy.to_s, opaque) || [page_url, '', false, 0, page_url, false, nil]
      end
      # The origin a request of client `client` is made as — the one it says (an opaque one's, a worker's), else its URL's,
      # the page's for a client of no http(s) URL — as its fetch's plan judges it (fetch_plan.rs `request_client`).
      def client_origin_of(client) = Native.client_origin(client[:url], client[:origin], page_url)
      # …and `client` pinned for a fetch made off the main thread (an image's): the origins of its document and its
      # ancestors' up to the top-level one, which the fetch's plan judges its cookies by at every hop (fetch_plan.rs
      # `ancestors`) — asked here, as no realm is asked from a host thread; an opaque client's own origin is judged by
      # its `origin` (`null`) all the same.
      def pinned_client(client)
        ancestors = client[:realm] ? @runtime.realm_direct_call(0, 'ancestorDocuments', client[:realm].to_i, true) || [] : []
        client.merge(ancestors: ancestors, realm: nil)
      end
      # The document of realm `realm` (0 the page) as the initiator of a navigation of another window it begins, as its
      # plan takes it (Driver#navigate_window, session_history.rs `Initiator`), read at once — the page's for a realm gone
      # since, whose script began the navigation as the source snapshot names it: another window's plan is never left an
      # address bar's, of no initiator. Its Referer under `element_policy` where a link sets one (`navigation_source`).
      # (…`form_check` a form's submission's: `navigation_source`)
      def navigation_initiator(realm, element_policy = nil, form_check: nil)
        navigation_source(realm, element_policy, form_check: form_check) || navigation_source(0, element_policy, form_check: form_check)
      end
      def frame_realm_url(realm_id)
        return @runtime.loading_frame_realm_url(realm_id) unless @runtime.frame_realm_alive?(realm_id)

        @runtime.realm_url(realm_id)
      rescue StandardError
        nil
      end
      # Frame realm `realm_id`'s form state, as history entry `id` keeps it beside its scroll position
      # (`restore_frame_form_state`), nil for a realm gone.
      def capture_frame_state(realm_id, id)
        return nil unless @runtime.frame_realm_alive?(realm_id)
        @runtime.realm_call(realm_id, 'capturePersistedState', id)
      end
      # A traversal's step making frame realm `realm_id`'s document of entry `id` of `history` again (HTML "apply the
      # history step"), the entry's persisted form state restored before its container's `load` (bfcache): a document of
      # no server's — about:blank's, a `data:` URL's, a srcdoc's, its markup the entry's — made as a navigation to it is, by
      # its container's own path; a blob's of the blob its container loaded, else the one its URL names now in this
      # window's registry (`takeFrameNavBlob`: none a failed load at the URL); any other's request made again
      # (`navigate_realm_self`), referred as the entry's document's request was (HTML's document state), re-posting none (an
      # entry a POST made an error document: navigation_commit.rs `posts_none`), by the frame's document — "as if navigable
      # navigated itself" — or, the user's (`by_user`), by none: Sec-Fetch-Site `none`. Its document starts with the entry's
      # classic history API state, as the page's. (…its document not asked again whether it may be unloaded where the
      # traversal asked it before its step: `unload_traversed_frames`; an entered frame's scope following it:
      # `follow_frame_scope`)
      def traverse_frame_to_entry(realm_id, history, id, by_user: false)
        entry = history.entry(id)
        url = entry[:url].to_s
        return if url.empty?

        parent = @runtime.frame_realm_parent(realm_id)
        # (…where it goes of its URL's scheme the engine's: navigation_fetch.rs `frame_route`)
        route = Native.frame_route(url, 'GET')
        if route == 'blank'
          prompted = traversed_frame(realm_id) {|h, nav| h.take_prompted(nav) } || false
          return frame_realm_host_call(parent, 'navigateFrameByRealm', realm_id, url, nil, prompted)
        end
        srcdoc = entry[:srcdoc]
        if srcdoc || route == 'local'
          return unless prompt_to_unload_frame(realm_id)

          traversed_frame(realm_id) {|h, nav| h.frame_made_again(nav) }
          return frame_realm_host_call(parent, 'navigateFrameByRealm', realm_id, url, nil, true, srcdoc)
        end
        restored = {restore_state: entry[:form_state]}
        if route == 'blob'
          return unless prompt_to_unload_frame(realm_id)

          blob = host_blob(frame_realm_host_call(parent, 'takeFrameNavBlob', realm_id, url, false, false))
          return commit_frame_error_document(realm_id, url) unless blob

          traversed_frame(realm_id) {|h, nav| h.frame_made_again(nav) }
          return reload_frame_realm_by_id(realm_id, url, blob[:bytes], blob[:type], **restored, history_state: [entry[:state]])
        end
        navigate_realm_self(realm_id, url, handling: 'traverse', replayed: id, initiator: (realm_id unless by_user), restored: restored)
      end
      # A form submitted in realm `realm_id`'s document — the page's, an entered frame's, one a frame's script submitted —
      # its request as it was submitted (`spec`, serialized in that realm: its shadow trees' controls left out, its action
      # resolved against its document): routed, then navigated.
      def submit_form_in_realm(realm_id, spec)
        submit_routed_form(realm_id, spec, form_route(realm_id, spec))
      end
      # …where it goes, as the engine routes it (navigation_plan.rs `submissionRoute`).
      def form_route(realm_id, spec)
        route = submission_route(*@runtime.call('submissionRoute', realm_id.to_i, spec['target'].to_s, spec['rel'].to_s, spec['action'].to_s))
        spec['referrer'] ? route.merge(referrer: spec['referrer']) : route
      end
      # The route a submission takes, as the engine answers it (navigation_plan.rs `route_items`): `how` what it navigates —
      # `:page`, a `:window` of this isolate, a `:frame` (`at` the realm of its document: made now, where its navigable had
      # none), a `:new_window` named `name` ('' for `_blank`: made as the form is submitted, `open_form_window`), or none
      # (`:blocked` its sandbox refuses it, `:none` the frame is gone) — whether that is the form document's own navigable
      # (`own`), whether its action is a `javascript:` URL (`script`), and its Referer: the form document's, under its policy
      # or `noreferrer`'s.
      def submission_route(how, at, own, script, source, policy)
        {
          how:      how.to_sym,
          at:       (at unless how == 'new_window'),
          name:     (at.to_s if how == 'new_window'),
          own:      own == true,
          script:   script == true,
          referrer: [source, policy]
        }
      end
      def submit_routed_form(realm_id, spec, route)
        how, at = route.values_at(:how, :at)
        return unless %i[page window frame].include?(how)

        # (…a `javascript:` action its target navigated to it — the URL's script run there, where the form's document may
        # run it (location_navigation.rs `navigateFrom`): no request is made of it — HTML "submit", "navigate to a javascript:
        # URL")
        return javascript_form_action(at, spec['action'].to_s, realm_id) if route[:script]

        begin
          request = form_request(spec, spec['action'].to_s)
        rescue IOError
          raise unless how == :frame

          # (…a file gone since it was picked fails the frame's navigation, as Chrome's upload does: an error document)
          return commit_failed_frame_form(at, spec['action'].to_s)
        end
        return unless request

        method, url, body, content_type = request
        post = method == 'GET' ? nil : [body, content_type]
        referrer = route[:referrer]
        # (…whether its window had transient activation as it was submitted: navigation_plan.rs `planFormSubmission`)
        activated = spec['userActivated'] == true
        # (…and the number of the check its redirects are asked of: csp.rs `form_blocked`)
        form_check = spec['formCheck']
        # (…its own navigable's entry replaced where its document is not completely loaded yet — HTML "plan to navigate" —
        # and no other's: a new entry of the page's a frame's form navigates, whatever became of the frame's load — or a
        # GET's to the URL the navigable is at: a POST's, which HTML would have replace too, Chrome 159 and Firefox 162 push)
        replace = (route[:own] && spec['replace'] == true) || (!post && replaces_entry?(realm_id, at, url))
        # (…told the document it navigates first, whose `navigate` listener may cancel it or make it one within itself:
        # navigation.js `submissionNavigates`, of a page some document of which has a `navigation`)
        return unless submission_navigates?(realm_id, spec, route, url, !post.nil?)

        case how
        # (…a window's of this isolate navigated as its own location navigates it: `navigate_window_realm`)
        when :window
          navigate_window_realm(at, 'location', [url, replace, realm_id, *referrer, activated, nil], post: post, form_check: form_check)
        when :frame
          # (…a GET to a fragment of the document its frame is at moved within it: HTML "navigate to a fragment", the
          # frame's document's to tell — session_history.rs `navigateToFragment`, none of another URL)
          return if !post && @runtime.frame_realm_alive?(at) && @runtime.realm_call(at, 'fragmentNavigate', url, false, false, realm_id) == true

          navigate_frame_realm(at, url, post, handling: replace ? :replace : :push, referrer: referrer, initiator: realm_id, user_activated: activated, sandbox: [], form_check: form_check, superseded: @requests_alone)
        when :page
          submit_into_page(realm_id, url, post, referrer, activated, replace: replace, form_check: form_check, prompted: spec['prompted'] == true)
        end
      end
      # …whether it goes on, the document told — of a replaced entry only where the form's own isn't completely loaded: a GET's to
      # the URL it is at says `push` in Chrome 159 and Firefox 162, whatever becomes of its entry.
      private def submission_navigates?(realm_id, spec, route, url, posts)
        return true unless (kept = spec['navigation'])

        type = route[:own] && spec['replace'] == true ? 'replace' : 'push'
        @runtime.realm_call(realm_id, 'submissionNavigates', kept, route[:at], type, url, posts) != false
      end
      # The page's own form's submission, planned for the host to take once the script running is over, told to the page's
      # `navigation` at the navigation turn, as HTML "plan to navigate" queues a task: a script awaiting an intercepted one
      # goes on.
      private def tell_planned_submission
        return unless (spec = @runtime.call('untoldSubmission'))

        kept, route = spec['navigation'], form_route(0, spec)
        begin
          method, url = form_request(spec, spec['action'].to_s)
        rescue IOError
          return
        end
        return unless method

        goes_on = submission_navigates?(0, spec, route, url, method != 'GET')
        @runtime.call 'submissionTold', kept, goes_on, route[:referrer]
      end
      # Whether a navigation of realm `target`'s navigable to `url`, by realm `source`'s document — nil the user's — is to the
      # URL it is at, its session history entry replaced (navigables.rs `replaces_entry`).
      private def replaces_entry?(source, target, url)
        @runtime.realm_direct_call(0, 'replacesEntry', source, target.to_i, url.to_s) == true
      end
      # …a frame's navigation by a form whose request could not be made: its document asked whether it may be unloaded, its
      # entry made with an error document at the form's action.
      private def commit_failed_frame_form(frame, url)
        return unless @runtime.frame_realm_alive?(frame) && prompt_to_unload_frame(frame)

        with_frame_entry(frame, url, :push) do |began|
          commit_frame_error_document(frame, url, began: began)
        end
      end
      # …into the page: the page's own form navigating it in place, or a frame's (`replace`: `submit_routed_form`). Referred as its route says (`referrer`: the form document's, under its policy or
      # `rel=noreferrer`'s).
      private def submit_into_page(realm_id, url, post, referrer, activated, replace:, form_check:, prompted:)
        in_top_context { navigate_top_from(realm_id, referrer, url, post: post, replace: replace, user_activated: activated, form_check: form_check, prompted: prompted) }
      end
      # …a `javascript:` action's script run in realm `target`'s document, navigated by realm `realm_id`'s.
      # (…none of a frame realm disposed since it was routed: `realm_call` would run it in the page)
      private def javascript_form_action(target, url, realm_id)
        return unless target.zero? || @runtime.frame_realm_alive?(target)

        @runtime.realm_call(target, 'navigateFrom', url, realm_id)
      end
      # A form's submission into the new window its target chose — a name no navigable has, `_blank` — by the document of
      # realm `realm_id`, its request `spec` as it was submitted: the window made now, as the form is submitted, as a
      # hyperlink's is as it is followed (dom-nodes.js `submitIntoNewWindow`; three submissions in one task open three
      # windows) — named by its target but for `_blank`, with the opener HTML "get an element's noopener" leaves it
      # (token_list.rs `noopener`: `noopener` / `noreferrer` drop it, `_blank` without `opener` too, a named target keeps
      # it), told its initiator under that document's policy (the default where it sets none). One of this isolate is
      # made at its initial about:blank and its realm answered, which the engine plans the submission in — a task of the
      # window's, taken at the event loop's navigation turn and routed as one into a window a name found is
      # (navigation_plan.rs `planWindowSubmission`, `consume_pending_window_nav`). One without its opener is a Browser
      # of its own, its navigation its own plan's — its request a POST's where it is one — and nil answered; none made
      # for a `javascript:` action, whose script that window's about:blank would run: not modeled.
      # (…its request made first, either way — the files it uploads read — so that one that cannot be made, a file picked
      # gone since, makes no window: what it raises is the driver command's, as a submission into the page raises it
      # (`for_command`). A window of this isolate's is made again as its plan is taken, of the files as they are then.)
      def open_form_window(spec, realm_id)
        realm_id = realm_id.to_i
        unless @driver.respond_to?(:open_aux_window)
          log_console('warn', "form submit (target=#{spec['target'].to_s.inspect}) into a new window is not modeled")
          return
        end
        action  = spec['action'].to_s
        route   = form_route(realm_id, spec)
        request = form_request(spec, action) unless route[:script]
        made    = new_window(realm_id, action, route[:name], !Native.link_noopener(spec['rel'].to_s, spec['target'].to_s)) or return
        # (…referred under the policy its route says, its document's or `noreferrer`'s)
        window = {
          made:           made,
          source:         self,
          realm:          realm_id,
          activated:      spec['userActivated'] == true,
          element_policy: route[:referrer][1].to_s,
          form_check:     spec['formCheck']
        }
        if made['opener']
          window = @driver.window_browser(@driver.open_aux_window(**window)) or return
          window_history(window.realm).opening = true
          return window.realm
        end

        method, url, body, content_type = request
        return unless url

        handle = @driver.open_aux_window(url, **window, post: ({body: body, content_type: content_type} unless method == 'GET'))
        # (…its Referer its document's policy's as its navigation's task runs, which one that submitted it may set after: the
        # text and Firefox 162, where Chrome 159 has the policy it was submitted under, 2026-12-29)
        unless route[:referrer][1] == 'no-referrer'
          document = @worker_host.client_id(realm_id)
          @driver.window_browser(handle)&.submission_referrer = -> { navigation_source(realm_id)&.fetch(:referrer) if @worker_host.client_id(realm_id) == document }
        end
        nil
      end
      attr_writer :submission_referrer
      # A step of the host's that a page's script called for (a host function's), whose failure is no exception of the
      # script's — a browser's script never sees its user agent fail — but the driver command's whose task ran it: kept,
      # the first of them, and raised as that command takes what its task planned (`take_planned`), where the same step
      # made of a plan raises it.
      def for_command
        yield
      rescue StandardError => e
        @command_error ||= e
        nil
      end

      # A navigation of frame realm `realm_id` to `url` — its document's own, a link's or a form's targeting it, another
      # document's `location` of it — a GET, or a POST of `post` ([body, content type]): its entry (`handling` :push, or
      # :replace the active one: a `location.replace`, a navigation of a document not completely loaded yet,
      # `begin_frame_entry`) made as its document is, its initiator the document of realm `initiator` (its own by default:
      # an opaque one's cross-site, its Origin `null`) and its Referer `referrer` ([source, policy]: its source snapshot
      # params, the initiator's by default) — where it goes of its URL's scheme the engine's (navigation_fetch.rs
      # `frame_route`): an HTTP(S) URL's fetched (`navigate_realm_self`); a POST to a URL no network answers —
      # about:blank's, a `data:` URL's — answered as a GET is (Chrome and Firefox alike), any other's failing; a URL no
      # fetch here answers (blob:, data:, about:, javascript:, a relative one) made as the container's own path makes it
      # (`navigate_frame_by_realm`). An entered frame's alike: the driver's scope
      # follows its navigable to the document it makes (`follow_frame_scope`). None of a frame gone since — an ancestor
      # that navigated in the same drain discarded it — whose fetch's cookie and server side effects would be for a
      # navigation that never commits.
      # (…`sandbox` the container's sandboxing its plan began with, `[sandbox]` — empty for a form's submission:
      # frame_navigation.rs `renavigate_frame`)
      # (…`superseded` one a form's submission superseded after its fetch began: its request made, nothing made of its
      # response — none at all of a URL no request is made of)
      def navigate_frame_realm(realm_id, url, post = nil, handling: :push, referrer: nil, initiator: realm_id, user_activated: false, sandbox: nil, superseded: false, form_check: nil, prompted: false)
        return unless @runtime.frame_realm_alive?(realm_id)

        route = Native.frame_route(url.to_s, post ? 'POST' : 'GET')
        if route == 'none'
          prompt_to_unload_frame(realm_id, url: url.to_s) unless superseded || prompted
          return
        end
        return commit_failed_frame_form(realm_id, url) if route == 'fail'

        if route == 'fetch'
          navigate_realm_self(realm_id, url, *post, handling: handling.to_s, referrer: referrer, initiator: initiator, user_activated: user_activated, superseded: superseded, form_check: form_check, prompted: prompted)
        elsif !superseded
          navigate_frame_by_realm(realm_id, url, handling, sandbox, prompted: prompted || route == 'javascript')
        end
      end
      # …a frame's navigation to a URL no fetch here answers (blob:, data:, about:, javascript:, a relative one), by the
      # src-reassignment path in the realm whose document holds its container: its document asked whether it may be
      # unloaded first, but where `prompted` — asked as its script began it, or a `javascript:` URL's, which unloads nothing
      # (HTML "navigate" evaluates it in the document it is at) — its entry (`handling`, :push or :replace; none for a replay) made as that
      # path commits its document (dom-nodes.js `recordFrameHistory`).
      private def navigate_frame_by_realm(realm_id, url, handling, begun, prompted:)
        parent = @runtime.frame_realm_parent(realm_id)
        return unless prompted || prompt_to_unload_frame(realm_id, parent)

        frame_realm_host_call(parent, 'navigateFrameByRealm', realm_id, url, begun, true, nil, handling&.to_s)
      end
      # …the navigation of a frame that makes a request (navigate.rs): `handling` 'push', 'replace' — its entry begun as it
      # goes on, made as its document is — or 'reload' and 'traverse', a replay of the entry `replayed` its navigable is at
      # or goes to, referred and re-posted as its document state keeps (a traversal's of an entry a POST made an error
      # document, no request made: navigation_commit.rs `posts_none`), its document given `restored` (a traversal's form
      # state: `traverse_frame_to_entry`) where no redirect made it anew. `initiator` nil for the user's traversal, of no
      # initiator — Sec-Fetch-Site `none` — its client the frame's document all the same (HTML "apply the history step":
      # "as if navigable navigated itself"). A controlled one's hops through the SW's fetch event first (mode 'navigate' — a
      # POST's body the SW reads via event.request.text()), skipped where an https navigation sits under an insecure
      # ancestor (`sw_may_control_frame_navigation?`), its reserved client adopted by the rebuilt realm.
      private def navigate_realm_self(realm_id, url, body = nil, content_type = nil, handling:, initiator:, referrer: nil, user_activated: false, replayed: nil, restored: {}, superseded: false, form_check: nil, prompted: false)
        nav, _, _, history = frame_navigable(realm_id)
        dest, embedder     = @runtime.realm_direct_call(0, 'frameNavigationContainer', realm_id.to_i)
        navigation         = new_navigation({
          kind:         'frame',
          url:          url.to_s,
          body:         body&.b,
          content_type: content_type,
          handling:     handling,
          replayed:     replayed,
          by_user:      initiator.nil?,
          traversable:  history&.id,
          navigable:    nav,
          initiator:    (navigation_source(initiator, form_check: form_check) if initiator),
          referrer:     referrer && [referrer[0].to_s, referrer[1].to_s],
          activated:    user_activated,
          defers:       true,
          client:       (navigation_source(realm_id) if initiator.nil?),
          ancestors:    @runtime.realm_direct_call(0, 'ancestorDocuments', realm_id.to_i),
          dest:         dest,
          embedder:     embedder,
          superseded:   superseded,
          prompted:     prompted
        }) { [sw_may_control_frame_navigation?(realm_id), blob_partition_site(realm_id), sw_replaced_document(realm_id)] }
        navigate_with(navigation, NavigationHost.new(kind: :frame, realm: realm_id, history: history, restored: restored, slept: (0.0 unless handling == 'traverse'), superseded: superseded))
      end
      # The frame realm `realm_id`'s navigation `fetch` ended in `step` (navigation_commit.rs `Step`, its entry done with as
      # that says): the document it makes committed — an error document, a viewer's for inline content (a PDF's:
      # `commit_page_navigation`), its last hop `hop`'s response (`document` its body) — or none, a download saved.
      private def commit_frame_navigation(realm_id, fetch, (step, *), hop, document, restored, navigated)
        target = fetch.target
        case step
        when 'error'
          return commit_frame_error_document(realm_id, target, navigated: navigated)
        when 'none'
          return frame_navigation_made_no_document(realm_id)
        when 'download'
          return save_downloaded_response(target, hop.headers, hop.rack_body || [hop.document.to_s], realm: realm_id)
        when 'inline'
          return commit_frame_document(realm_id, target, '', 'text/html', doc_origin: 'null', inline: true, client_id: hop.client_id, navigated: navigated)
        end

        # (…and what the caller's document state gives it — `restored`, a traversal's form state — none where a redirect
        # made the request anew; a replay's its entry's classic history API state, as the step left it: none where a
        # redirect or another origin made it anew — HTML "create navigation params by fetching", navigation_commit.rs
        # `made_again`)
        # (…what its response makes of it read off its headers once, by the engine: document_init.rs)
        response = {client_id: hop.client_id, referrer: fetch.referrer, status: hop.status, headers: hop.headers, navigated: navigated}
        response.update(restored) unless fetch.redirected?
        if fetch.replay? && (history, id = frame_entry(realm_id))
          response[:history_state] = [history.entry(id)[:state]]
        end
        commit_frame_document(realm_id, target, document, hop.document_type, **response)
      end
      # A frame's document the host makes — of its navigation's response, of a traversal's blob, an error document — in
      # place of the one it shows: its container found in its parent realm's document, a fresh realm built from the
      # bytes, the container re-pointed at it, the element's `load` fired; an entered frame's scope following it.
      # (…`began` the entry its navigation began where the host made the document of no fetch: `with_frame_entry`)
      def reload_frame_realm_by_id(
        realm_id,
        url,
        bytes,
        content_type,
        restore_state: nil,
        history_state: nil,
        client_id: nil,
        status: nil,
        headers: nil,
        inline: false,
        referrer: nil,
        doc_origin: nil,
        navigated: nil,
        began: nil
      )
        parent = @runtime.frame_realm_parent(realm_id)
        handle = frame_container_handle(realm_id, parent)
        return if handle.zero?
        # (…none where its container is gone: no document of it made unsandboxed, as an empty seed would)
        seed = frame_seed(parent, handle, url, doc_origin) or return
        # (…loaded into the realm of the one it shows where that is the initial about:blank its `src`'s navigation, which this
        # one ended, was still to replace: its Window kept, as that navigation's document would keep it)
        policy = Native.document_response(status&.to_i, headers)[1] if headers
        keeps  = @runtime.realm_call(realm_id, 'keepsWindowFor', url.to_s, policy, seed['init']['origin'])
        # (…the document it shows gone in the order every commit takes, as the page's: `commit_steps` — unloaded, none
        # made where a handler of that removed the frame; then what it owned let go, its realm's with it as the next is
        # made: the bytes a reload of it loads again none but a blob document's, which the container kept as it took them —
        # `takeFrameNavBlob`. Its document state is its traversable's; its controls' state is saved as its unload walk
        # ends, before its realm goes: `frame_document_unloaded`)
        committing = commit_steps(
          unload:  -> { :abort unless unload_frame_document(parent, realm_id, keeps_window: keeps) },
          discard: lambda {
            frame_realm_host_call(parent, 'forgetFrameLoaded', realm_id) unless url.to_s.match?(/\Ablob:/i) && !bytes.to_s.empty?
            frame_realm_host_call(parent, 'hostCommitBegins', handle)
          }
        )
        return unless committing

        # (…its record as the bridge's would be: v8_runtime.rb `create_frame_realm`)
        load = seed.merge(
          'url'          => url,
          'body'         => document_payload(bytes),
          'parent'       => parent.to_i,
          'clientId'     => client_id,
          'historyState' => history_state,
          'status'       => status,
          'headers'      => headers,
          'init'         => seed['init'].merge('content_type' => content_type, 'referrer' => referrer, 'inline' => inline, 'navigated' => navigated)
        )
        new_id = (keeps ? @runtime.reuse_frame_realm(realm_id, load) : @runtime.reload_frame_realm(realm_id, load)).to_i
        return if new_id.zero?
        # (…the entry its navigation began made with it: `with_frame_entry`)
        began&.commit
        begin
          rebind_frame_realm(parent, handle, new_id)
          # (…an entered frame's scope following it to its new document: `follow_frame_scope`, at once)
          @frame_stack.each {|e| e[:realm_id] = new_id if e[:realm_id] == realm_id }
          @current_realm_id = new_id if @current_realm_id == realm_id
          # Restore captured form state (history traversal) BEFORE the element load
          # fires, so the restored values are in place by the time the parent's
          # `iframe.onload` handler — and any assertion after it — runs.
          @runtime.realm_call(new_id, 'restoreFormState', restore_state) if restore_state
          frame_realm_host_call(parent, 'fireFrameElementLoad', handle)
        rescue StandardError
          # The element rebind/load failed — don't strand the freshly built realm
          # (it's no longer referenced by any iframe), then surface the error — the WindowProxies of the frame, over its
          # window already, kept for its navigable's next document (or its destruction) to retarget or drop.
          @runtime.dispose_frame_realm(new_id, keep_proxies: true)
          raise
        end
        invalidate_find_cache
        settle
        new_id
      end
      # The iframe/frame element handle that owns `realm_id`, found in the document
      # of its parent realm (main realm for a top-level frame).
      def frame_container_handle(realm_id, parent)
        frame_realm_host_call(parent, 'getFrameHandle', realm_id).to_i
      end
      # Call a host fn in the realm that OWNS an iframe (main realm for 0/nil).
      # A frame's navigation asks its document whether it may be unloaded before it fetches anything (HTML "check if
      # unloading is canceled": its `beforeunload`, and its frames' — `promptToUnloadFrame`): false when a handler
      # removed the frame, the navigation then going no further, or where the user declined the prompt a handler asked for
      # (`handle_modal`) — a traversal's :canceled then, which stops every navigable it moves (`unload_traversed_frames`).
      # (…none a second time of one a traversal asked as it applied its step: `unload_traversed_frames`)
      # (…a traversal's, over several frames, one check — HTML "check if unloading is canceled" for all the documents its
      # step unloads: the user asked once — `shown` where an earlier frame's asked, :shown answered where this one's did)
      def prompt_to_unload_frame(realm_id, parent = @runtime.frame_realm_parent(realm_id), traversal: false, shown: false, url: '')
        return true if traversed_frame(realm_id) {|history, nav| history.take_prompted(nav) }

        case frame_realm_host_call(parent, 'promptToUnloadFrame', realm_id, traversal, shown, url)
        when false then false
        when 'canceled' then traversal ? :canceled : false
        when 'shown' then traversal ? :shown : true
        else true
        end
      end
      # …and, its response in, its document unloaded (pagehide and unload, its frames' after it) while still the frame's
      # — false when a handler of them removed the frame, the response then having nowhere to go: what is left of the old
      # realm disposed.
      def unload_frame_document(parent, realm_id, keeps_window: false)
        return true if frame_realm_host_call(parent, 'tearDownFrameDocument', realm_id, keeps_window) != false

        @runtime.dispose_frame_realm_tree(realm_id)
        false
      end
      def frame_realm_host_call(parent_realm_id, fn, *args)
        if parent_realm_id.nil? || parent_realm_id.zero?
          @runtime.call(fn, *args)
        else
          @runtime.realm_call(parent_realm_id, fn, *args)
        end
      end
      def drain_pending_navigation
        # (…a traversal ahead of a navigation another window asked of the page: the page traversing ignores it, HTML
        # "navigate" — `plan_on`)
        apply_planned_traversals_before_navigations
        take_window_tasks
        # (…a navigation of a frame the task planned, its turn on the event loop queued, due with what is due before it: a
        # script the driver ran on an idle page has no step following to run it — behind a traversal planned with it, which
        # cancels it)
        run_navigation_turn
        # (…and one moving a frame the turn made due, ahead of what it made due with it)
        consume_planned_traversal
        consume_pending_sw_client_nav
        consume_sw_deferred_navigations
        take_awaited_navigations unless @awaited_navigations.empty?
        take_planned
        wait_for_awaited_navigations
        # (…the step that ended for one of them over with it: `ending_at_page_plan`)
        @step_cut = false
      end
      # What the documents of this isolate planned taken as the one queue it is, plan by plan in the order it was planned
      # (navigation_plan.rs `plannedNext`): the plan made first taken, the queue asked again — what that one's document
      # planned as it loaded joining it — up to PLAN_TAKES_MAX plans a pass (a document that navigates itself as it loads,
      # again and again, goes on at the next). One host call where nothing is planned.
      # (…`within` the kinds a caller takes: none taken past a plan of another kind made before, which its own caller —
      # the drain — takes in its turn: the order holds across the two)
      # (…the plans made by the time it began, and then those the documents it made planned as they loaded of a kind it
      # has not taken — a pop-up's newly loaded document reloading its opener — but none of a kind it took again: a
      # `<meta>` refresh of 0, again and again, is the next pass's, as a browser's next task is:
      # navigation_plan.rs `plannedThrough`)
      # (…what it leaves is owed to the next poll — `@plans_left`, `take_plans_left`)
      private def take_planned(within = ALL_PLANS)
        if (error = @command_error)
          @command_error = nil
          raise error
        end
        kind = @runtime.call('plannedNext', ALL_PLANS, 0)
        @plans_left = !kind.negative?
        return unless @plans_left

        through = @runtime.call('plannedThrough')
        taken = 0
        PLAN_TAKES_MAX.times do
          break if kind.negative? || within.nobits?(1 << kind)

          taken |= 1 << kind
          ask_of_page_plan if PAGE_PLANS.nobits?(1 << kind)
          __send__(PLAN_TAKES[kind])
          kind = @runtime.call('plannedNext', ALL_PLANS, through)
          kind = @runtime.call('plannedNext', ALL_PLANS & ~taken, 0) if kind.negative?
        end
        @runtime.call('navigationsTaken')
        @plans_left = !(kind.negative? ? @runtime.call('plannedNext', ALL_PLANS, 0) : kind).negative?
      end
      # The page asked whether it may be unloaded for the link it follows or the form it submits — that one told to its
      # `navigation` first — before another navigable whose navigation was planned first makes its document: the page's is under
      # way by the time that one's response is in (Chrome 159 and Firefox 162, 2026-12-28).
      private def ask_of_page_plan
        tell_planned_submission
        @runtime.call 'askOfPagePlan'
      end
      PLAN_TAKES_MAX = 32
      # …each kind's take of one plan, by the engine's kinds (navigation_plan.rs `TakeKind`, `Native.plan_take_kinds`).
      PLAN_TAKE_STEPS = {
        'location'         => :consume_pending_location,
        'reload'           => :consume_pending_reload,
        'frame_to_page'    => :consume_pending_page_submission,
        'submission'       => :consume_pending_form_submit,
        'navigation'       => :consume_pending_navigation,
        'download'         => :consume_pending_download,
        'frame_navigation' => :consume_pending_frame_nav,
        'frame_reload'     => :consume_pending_frame_reload,
        'frame_submission' => :consume_pending_frame_submit,
        'window'           => :consume_pending_window_nav
      }.freeze
      PLAN_TAKES = Native.plan_take_kinds.map { PLAN_TAKE_STEPS.fetch(_1) }.freeze
      ALL_PLANS  = (1 << PLAN_TAKES.size) - 1
      # …those that go on from the page's document, or keep it.
      PAGE_PLANS = %i[consume_pending_location consume_pending_reload consume_pending_page_submission consume_pending_form_submit consume_pending_navigation consume_pending_download].sum {|k| 1 << PLAN_TAKES.index(k) }
      # …those that go on from it, ending the navigation under way as they were begun.
      PAGE_NAVIGATIONS = PAGE_PLANS & ~%i[consume_pending_reload consume_pending_download].sum {|k| 1 << PLAN_TAKES.index(k) }
      # …and with those that make its own document again.
      PAGE_DEPARTURES = PAGE_PLANS & ~(1 << PLAN_TAKES.index(:consume_pending_download))
      # …and the forms' among them.
      PAGE_SUBMISSIONS = %i[consume_pending_page_submission consume_pending_form_submit].sum {|k| 1 << PLAN_TAKES.index(k) }
      # …those the event loop's navigation turn makes due: the frames' and the windows'.
      TURN_PLANS = %i[consume_pending_frame_nav consume_pending_frame_reload consume_pending_frame_submit consume_pending_window_nav].sum {|k| 1 << PLAN_TAKES.index(k) }

      # POST-after-POST resubmits with the original body; GET-after-GET
      # is just a re-GET. Replay the current history entry.
      # (…`user_activated` whether the page had transient activation as the reload began: the driver's own reload asks it now;
      # `through_ui` whether it is the driver's own — a user interface element's — not the page's `location.reload()`)
      def refresh(user_activated: source_activated?(0), through_ui: true)
        # Before the replay below commits anything (see `flush_outgoing_page_init`).
        flush_outgoing_page_init if @timers_active
        replay_history_entry(@session_history.active(0), is_reload: true, user_activated: user_activated, by_user: through_ui, prompted: !through_ui)
        restore_flushed_nav_intents
      end
      # (…the time a cookie expires by: the app's clock, which a test may travel)
      def cookie_now = Time.now.to_f * 1000

      # Every cookie of the session gone (WebDriver "Delete All Cookies", which the WPT harness's testdriver asks for).
      def delete_all_cookies = Native.cookie_jar_clear(@cookie_jar)

      # `document.cookie` reads/writes the cookies of a document's cookie URL `url` in `context`, both the engine's
      # (referrer.rs `documentCookieURL`: Chrome's cookie URL, cross-site where a document above its browsing context is).
      # (…its text: HTML's UTF-8 decode of the bytes)
      def document_cookie(url, context)
        RuntimeShared.utf8_text(Native.cookie_jar_get(@cookie_jar, url, context, cookie_now))
      end
      def write_document_cookie(s, url, context)
        Native.cookie_jar_set(@cookie_jar, url, s, context, cookie_now) unless s.empty?
      end

      # The top-level traversable a modal handler is for — this window's, whose dialogs it answers (Driver#run_modal) —
      # and that of realm `realm`'s document: the page's, a frame's of it, or a window's `window.open` made in this
      # isolate, by its session history's number.
      def traversable_id = @session_history.id
      def traversable_id_of(realm) = realm.to_i.zero? ? @session_history.id : @runtime.frame_realm_tree(realm)[4]

      # JS-side `alert(...)` / `confirm(...)` / `prompt(...)` route here.
      # If no handler is pushed (typical of apps under test), accept
      # the dialog (Rails system-test default) so `data-turbo-confirm`
      # / similar progress without an explicit `accept_confirm` in
      # the test.
      # (…a dialog of realm `realm`'s document answered by a handler of its window's alone, as selenium's
      # `switch_to.alert` finds the current window's: Driver#take_modal_handler — another window's taking the default)
      # (…and told the suite's listeners first, any of which may answer it — `listen_page_event`: a handler armed by
      # `accept_confirm` and the like answers it over theirs)
      def handle_modal(type, message, default_value, realm = 0)
        answered = nil
        emit_page_event('dialog', type.to_s, message.to_s, default_value.to_s, ->(answer) { answered ||= [answer] })
        handler = @driver&.take_modal_handler(traversable_id_of(realm))
        if handler
          handler.call(type, message, default_value)
        elsif answered
          answered.first
        else
          case type.to_s
          when 'alert'   then nil
          when 'confirm', 'beforeunload' then true
          when 'prompt'  then default_value.to_s
          end
        end
      end

      private

      # The page navigated by the document of realm `realm` — a link followed in it, a `target=_top` one from a frame within
      # it, a form, a script's `location` — its Referer `referrer` ([url, policy]), nil for that document's own — a GET, or a
      # POST of `post` ([body, content type]).
      # (…the navigation's initiator, whose site `Sec-Fetch-Site` compares and whose origin a POST's Origin carries, that
      # document's — one of an opaque origin, a sandboxed frame's, cross-site to every URL; the page's, that one gone since:
      # `navigation_initiator`)
      # (…`ongoing` the number of the navigation it is, where its plan began it: `navigate` — and `container` the
      # policy container of its source as the plan snapshotted it, navigation_plan.rs `Location::container`: that
      # document's now otherwise)
      def navigate_top_from(realm, referrer, url, post: nil, replace: false, blob: nil, user_activated: false, ongoing: nil, container: nil, form_check: nil, prompted: false)
        source, policy = referrer
        initiating     = {referer: source, referrer_policy: policy, initiator: navigation_initiator(realm, form_check: form_check), source_policy: container}
        from_document(realm) do
          handling = replace ? 'replace' : 'push'
          navigate(url, post: post, history_handling: handling, blob: blob, user_activated: user_activated, ongoing: ongoing, prompted: prompted, **initiating)
        end
      end
      # The document of realm `realm` (0 the page) as the initiator of a navigation — or its client, the navigable's own of
      # a traversal no document began (navigate.rs, session_history.rs `Initiator`), read at once: the URL its site and
      # origin are of — an about:blank one's creator's — whether that origin is opaque (a sandboxed document's: its Origin
      # `null`, of no site, cross-site to every URL, for Fetch Metadata and cookies alike), whether it has a cross-site
      # ancestor (Fetch "determine the same-site mode" step 4, of the request's client), the Referer it sends — under
      # `element_policy`, a link's or a container's, else its own — and its policy container, which a navigation it begins
      # snapshots where it names none (navigate.rs `Machine::new`), its service worker client, and the realm it is (which
      # the host's steps read; the engine none of) — one read of it (referrer.rs `navigationSource`); none for a realm gone
      # since.
      # (…and `form_check` the number of the CSP check a form of its submitted is asked of, csp.rs `form_blocked`)
      private def navigation_source(realm, element_policy = nil, form_check: nil)
        realm = realm.to_i
        return unless realm.zero? || @runtime.frame_realm_present?(realm)

        # (…the page's URL alone before the page has a realm to ask, as `request_client`'s)
        url, opaque, cross_site_ancestor, referrer, policy, container =
          @runtime.realm_direct_call(0, 'navigationSource', realm, element_policy.to_s) || [page_url, false, false, page_url, element_policy.to_s]
        {
          url:                 url,
          opaque:              opaque == true,
          cross_site_ancestor: cross_site_ancestor == true,
          client_id:           @worker_host.client_id(realm.to_i),
          realm:               realm,
          referrer:            [referrer, policy],
          policy_container:    container,
          form_check:          form_check
        }
      end
      # The document a navigation replaces, `[its client id, its origin]`: `event.replacesClientId`, HTML's "replaces client id",
      # for a request of its origin alone (w3c/ServiceWorker#1679 asks for that check, open: Chrome and Firefox expose none).
      private def sw_replaced_document(realm) = [@worker_host.client_id(realm.to_i), document_origin(realm)]

      # What the container `handle` in realm `parent` gives the document it is to hold at `url` (`frameSeed`) — its
      # origin `doc_origin` where the caller decides it (an error document's, a new opaque one: 'null'). (…the sandboxing
      # its policy container's CSP list adds the document's to take as it is made: v8_runtime.rb `load_frame_document`)
      private def frame_seed(parent, handle, url, doc_origin)
        seed = frame_realm_host_call(parent, 'frameSeed', handle, url.to_s) or return
        seed['init']['origin'] = doc_origin if doc_origin
        seed
      end

      def rebind_frame_realm(parent_realm_id, iframe_handle, new_id)
        if parent_realm_id.nil? || parent_realm_id.zero?
          @runtime.call('rebindFrameRealm', iframe_handle, new_id)
        else
          @runtime.realm_call(parent_realm_id, 'rebindFrameRealm', iframe_handle, new_id)
        end
      end

      # (…`blob`: a `blob:` URL's blob as the navigation began — `{bytes:, type:}`, `blob_snapshot` — which a revoke after
      # it began does not take back: HTML resolves the URL's blob URL entry as it parses it)
      # (…`user_activated` its source snapshot's transient activation — the address bar's always: `visit` — which its
      # request carries across its redirects: Fetch's `Sec-Fetch-User`)
      # (…`initiator` the initiating document as it is now — `navigation_source` — none for one no document began: the
      # user's; `referer` / `referrer_policy` and `source_policy` its Referer and policy container as its source snapshot
      # took them, where they are not the initiator's now)
      # (…`history_handling` how it is of the page's session history: 'push' an entry after the current one, 'replace' one
      # in its place, 'reload' and 'traverse' a replay — `traversal` a traversal's `[step, entry]`, the step it goes to and
      # the entry it makes the document of again: navigation_commit.rs `Handling` — `replayed` the entry a replay makes the
      # document of again, at its URL — and, a POST's, that POST — where none is given: navigate.rs `Machine::new`)
      # (…`post` a form's `[body, content type]`: a POST, its origin the initiating document's — 'null' where that is
      # opaque — or, re-posted from its entry, the one it was first sent with: navigate.rs `request`)
      # Its request goes hop by hop (navigation_fetch.rs): its Referer the initiating document's URL — `referer` —
      # under that document's referrer policy, the policy its `<meta name="referrer">` sets (the default where none does)
      # read before the page goes, determined anew at each redirect hop as Fetch's main fetch does, a redirect's
      # `Referrer-Policy` the next hop's; a driver's visit sends none on any hop. Sec-Fetch-Site is the initiator's
      # relation to each hop, widened across the chain — an opaque initiator's (`origin_null`) cross-site to every URL —
      # and its cookies judged by Fetch's "determine the same-site mode" (navigation_fetch.rs `Nav::cookies`: the
      # initiator's origin and the chain's redirect-taint); no initiator (a visit, the address bar) is 'none', its cookies
      # same-site. A controlled hop goes to the controlling SW's fetch event first
      # (mode 'navigate', dest 'document') — the session's registration, whose worker the session's host runs
      # (`sw_host`) — respondWith serving the document, a network error failing it, none falling through
      # to the network. Its redirects followed, an SW's as the network's: a POST's 307 / 308 re-POSTing, the others
      # GETting, a fragment the redirect names none of carried over.
      # What it does to the session history and what it comes to are the engine's (navigate.rs, navigation_commit.rs): its
      # entry — or a replay's step — committed as it makes a document, of the request its redirects made it, the history
      # left as it is where it makes none (a failure of this host's among them); its navigable's target name; the
      # document it makes — each answer a step this host takes (`run_navigation`, `commit_page_navigation`).
      def navigate(
        url,
        initiator:,
        post: nil,
        referer: nil,
        referrer_policy: nil,
        history_handling: 'push',
        traversal: nil,
        replayed: nil,
        source_policy: nil,
        blob: nil,
        user_activated: false,
        ongoing: nil,
        prompted: false
      )
        navigation = new_navigation({
          kind:           'page',
          url:            url&.to_s,
          body:           post&.first&.b,
          content_type:   post&.last,
          handling:       history_handling,
          traversal:      traversal,
          replayed:       replayed,
          by_user:        initiator.nil?,
          traversable:    @session_history.id,
          begun:          ongoing,
          initiator:      initiator,
          referrer:       referer && [referer, referrer_policy.to_s],
          source_policy:  source_policy,
          activated:      user_activated,
          defers:         true,
          client:         (navigation_source(0) if replayed && !initiator),
          leaving_origin: (leaving_document_origin unless replayed),
          blob:           blob && [blob[:type], blob[:bytes].to_s],
          flushes:        true,
          prompted:       prompted
        }) { [true, nil, (sw_replaced_document(0) if window_has_document?)] }
        # (…the URL it referred by: the one given, else its source snapshot's)
        source = referer || initiator&.dig(:referrer, 0)
        navigate_with(navigation, NavigationHost.new(kind: :page, realm: 0, history: @session_history, initiator: initiator, source: source))
      end
      # A navigation (`run_navigation`), with what its navigable's kind does around it: the page's — its tasks flushed as it
      # went (`flush_outgoing_page_init`), which still stand where it made no document or parked: HTML "navigate" asks
      # whether the page may be unloaded before the fetch whose Handle Fetch waits on an activating worker, and the page
      # lives on through that wait as through any response awaited.
      private def navigate_with(navigation, host)
        return run_navigation(navigation, host) unless host.kind == :page

        prior, awaited, overtaken = @navigating, @response_awaited, @navigation_overtaken
        @navigation_overtaken = false
        begin
          run_navigation(navigation, host)
        ensure
          @navigating, @response_awaited, @navigation_overtaken = prior, awaited, overtaken
          if host.started
            note_url_changes
            # No document committed (a download, a raise mid-fetch) → the page that flushed is still live and still means
            # what its timers asked for.
            restore_flushed_nav_intents
          end
          # (…and, where one begun as its response was awaited ended it — or it parked on a worker activating, the page
          # it would leave living on — what the page planned meanwhile taken: a timer's `location` in the wait)
          drain_pending_navigation if navigation.superseded? || navigation.deferred?
        end
      end
      # The navigations of the page's frames planned by the time it goes on to its next document, whose requests are made all the
      # same, nothing made of their responses: Chrome 159 and Firefox 162 for one begun after a `location` or a link of the page's,
      # Chrome for one after its form too, as HTML has it (2026-12-29).
      private def request_frames_left
        @requests_alone = true
        until (kind = @runtime.call('frameNavigationLeft')).negative?
          __send__(PLAN_TAKES[kind])
        end
      ensure
        @requests_alone = false
      end
      # The page's navigation `fetch` ended in `step` (navigation_commit.rs `Step`, its session history done with as that
      # says): the document it makes committed — of its last hop `hop`'s response (`document` its body), or of a local
      # scheme's (a `blob:` URL's `blob`, about:blank of initiator `initiator`'s origin) — or none.
      private def commit_page_navigation(fetch, (step, type, payload), hop, document, blob, made, initiator)
        url = fetch.target
        # (…the document's referrer the request's, the last hop's: a redirect determines it anew)
        referrer = fetch.referrer
        forget_leaving_url_changes unless NO_DOCUMENT_STEPS.include?(step)
        case step
        # (…a 204 / 205: the window stays, no download after it closing it)
        when 'none'
          @session_history.opening = false
          navigation_made_no_document
        # A response that downloads makes no document: a window stays at the one it has.
        when 'download'
          headers, body = hop ? [hop.headers, hop.rack_body || [hop.document]] : [{'content-type' => type.to_s}, [(payload || blob[:bytes]).to_s]]
          save_downloaded_response(url, headers, body)
          navigation_made_no_document
          script_close if @session_history.close_for_download
        when 'error'
          commit_error_document(url, coop_switch: fetch.coop_switch?, referrer: referrer, navigated: made[:navigated])
        # HTML "create a document for inline content that doesn't have a DOM", a PDF's — its viewer's (mime.rs
        # `Load::Inline`): an empty `text/html` document at the response's URL, of a new opaque origin, and of no policy its
        # response sets — no Content-Security-Policy, Referrer-Policy, Refresh or opener policy (a new policy container) but
        # the one a blob's inherits; the response recorded as it came.
        when 'inline'
          self.page_url = url
          response = hop ? [hop.status, hop.headers] : [200, {'content-type' => type}]
          boot_response_into_ctx('', response, referrer: referrer, coop_switch: fetch.coop_switch?, client_id: hop&.client_id, **made)
        # A URL that matches about:blank names an empty, network-less document (HTML "navigate": about:blank's navigation
        # params made with no fetch): its origin its initiator's (`type`), an opaque one for none (a visit's — HTML
        # "determine the origin", Chrome measured — or an opaque initiator's: a sandboxed document's), and its base URL that
        # document's base URL — the page's, or a frame's of it (`navigation_source`), read as it commits, as a window's is
        # (document_init.rs `creator`) — its URL where that frame is gone since; a replay's its entry's document state's
        # (document_init.rs `about_origin`); its referrer the request's, under the initiator's policy — the initiator's,
        # though the window be at its initial about:blank still (that one made with the window, its creator's:
        # `open_initial_document`).
        when 'about_blank'
          realm = initiator&.fetch(:realm, nil)
          base = realm && (realm.zero? || @runtime.frame_realm_alive?(realm)) ? {base_realm: realm} : {about_base: initiator&.fetch(:url).to_s}
          self.page_url = url
          boot_response_into_ctx('', ABOUT_BLANK_RESPONSE, referrer: referrer, **made, **base)
        when 'blob_document'
          boot_blob_document(url, blob[:bytes], type, flushed: true, referrer: referrer, **made)
        # Full-reload navigation rebuilds the JS Context from the warm
        # snapshot. Per-visit fresh VM avoids partial-reset drift
        # (jQuery `.ready`, rails-ujs `_rails_loaded`, accumulated
        # `$(document).on(...)` delegates) — snapshot warmup keeps the
        # rebuild itself cheap; app-bundle re-eval dominates.
        # (…a `data:` URL's its own response, of a new opaque origin: navigation_fetch.rs `data_navigation`)
        when 'document'
          self.page_url = url
          if hop
            boot_response_into_ctx(document, [hop.status, hop.headers], referrer: referrer, coop_switch: fetch.coop_switch?, client_id: hop.client_id, **made)
          else
            boot_response_into_ctx(payload, [200, {'content-type' => type}], referrer: referrer, **made)
          end
        end
      end
      # The steps of a navigation that make no document (navigation_commit.rs `Step`).
      NO_DOCUMENT_STEPS = %w[none download].freeze
      # The URLs the document a navigation leaves moved through as its response was awaited (a pushState of its timers'),
      # let go as the next one commits: no intermediate of the document a polling `current_url` reads (`note_url_changes`).
      private def forget_leaving_url_changes
        @session_history.note_url_changes(@ticking || @navigating || @event_loop_running)
        @recent_urls&.clear
      end
      # The origin of the page's document a navigation leaves, serialized — `null` an opaque one's — none for a window of no
      # entry yet, at its initial about:blank, which no creator made: a window a Browser hosts is the driver's or a
      # `noopener` one's (navigation_commit.rs `Commit::leaving_origin`).
      private def leaving_document_origin = (document_origin(0) if @session_history.active(0))
      # The origin of realm `realm`'s document, serialized — `null` an opaque one's: the origin of the client a traversal
      # of its navigable is made by (HTML "apply the history step": its active document's source snapshot params).
      private def document_origin(realm)
        @runtime.realm_direct_call(0, 'documentOrigin', realm.to_i) || url_origin(page_url)
      end
      # A navigation's response that makes no document — a download, a hand-off (navigation_fetch.rs `redirect`), a 204 /
      # 205 (`response`) — its session history as it stood (navigation_commit.rs): a window that has a document stays at
      # it — its URL and its session history its document's (Chrome: `location.href = '/dl'` on /a reports /a, and a
      # reload after reloads /a), and what its flushed timers planned still stands, the page they ran in being the one that
      # stays. One with no document yet — one `window.open` made on such a URL, the session's first before its first visit
      # — left at the initial about:blank it was made with (`open_initial_document`), which fires no load: its URL
      # about:blank (Chrome: `about:blank`, from the window and its opener alike) — the URL of its document, which the
      # driver's `current_url` reports, never the URL of a response that made none. (…one the driver made no initial
      # document for given one now)
      private def navigation_made_no_document
        restore_flushed_nav_intents
        return if window_has_document?

        self.page_url = 'about:blank'
        open_initial_document if @document_handle.zero?
        nil
      end
      private def window_has_document?
        !['', 'about:blank'].include?(page_url.to_s)
      end

      # The top-level traversable of the document of realm `realm`: the page's, or a window's `window.open` made in this
      # isolate — none for a realm with no top-level document.
      private def document_traversable(realm) = realm.to_i.zero? ? @session_history : traversable_history(@runtime.frame_realm_tree(realm)[4])
      # …the origin of that document and of its top-level one: what the opener policy of the second is read by.
      private def top_level_origins(realm) = [document_origin(realm).to_s, document_origin(@runtime.top_level_realm(realm)).to_s]
      # …the opener policy a document of no headers that document makes takes (coop.rs `inherited`), none of no such document.
      # (…`source` the URL it navigated from as the navigation began, HTML's source snapshot: `navigated` the traversable it
      # navigated, whose document is what its origin is read against where its realm has gone since — a frame that navigated
      # top and removed itself, Chrome and Firefox keeping the group)
      private def inherited_opener_policy(realm, navigated: nil, navigated_realm: 0, source: nil)
        return 'unsafe-none' unless realm

        creator = document_traversable(realm)
        return creator.inherited_opener_policy { top_level_origins(realm) } if creator
        return 'unsafe-none' unless navigated && source

        navigated.inherited_opener_policy { [url_origin(source).to_s, document_origin(navigated_realm).to_s] }
      end
      # The facts of the document of realm `realm` a navigation of its top-level traversable leaves that its responses'
      # opener policies are enforced against, asked only where a policy but "unsafe-none" is in play: its origin and whether it
      # is its initial about:blank (session_history.rs `opener_policy_verdict`) — and for each response as it comes
      # (navigation_fetch.rs `response`, HTML "enforce a response's opener policy") its navigable's popup sandboxing flag set
      # (realm_location.rs `pageSandbox` of no Content-Security-Policy).
      private def coop_leaving_facts(realm) = [document_origin(realm).to_s, @runtime.realm_call(realm, 'initialAboutBlank') == true]
      private def coop_facts(realm) = [*coop_leaving_facts(realm), @runtime.realm_call(realm, 'navigationSandbox', nil).to_i]
      # A commit's replacing of the document its navigable is at, in the one order the engine gives every kind's (the
      # page's, a window's, a frame's: document_init.rs `COMMIT_ORDER`): `steps` the host's for its kind by name — one it
      # has none of left out — none after one that answered `:abort` (a frame a handler of its unload removed). Whether all
      # ran.
      private def commit_steps(**steps)
        Browser.document_commit_order.all? {|name| (step = steps[name]).nil? || step.call != :abort }
      end
      def self.document_commit_order = (@document_commit_order ||= Native.document_commit_order.map(&:to_sym).freeze)
      # The page's document committed, of opener policy `coop` and origin `origin` — the one place every commit goes through
      # (a response's, an about:blank's, a blob's, an error document's: `boot_response_into_ctx`) — where its browsing context
      # group is to be left for a new one where needed (session_history.rs `opener_policy_verdict`, then
      # `commit_opener_policy`), `carried` what its navigation's enforcement result needed (navigation_fetch.rs
      # `CoopEnforcement`) — and whether the next document is cross-origin isolated as that makes it: `[switch, isolated]`,
      # which `leave_browsing_context_group` carries out. (…a response in a context not secure of no policy: coop.rs
      # `obtain`) Not modelled: a cross-origin frame's own `allow="cross-origin-isolated"` permission (it shares the
      # top-level document's here), nor a service worker's own COEP (it is never isolated here).
      private def commit_coop(coop, origin, carried)
        verdict = @session_history.opener_policy_verdict(coop, origin.to_s, carried == true) { coop_leaving_facts(0) }
        @session_history.commit_opener_policy(coop)
        verdict
      end
      # The page's browsing context group left for a new one (HTML "obtain a browsing context to use for a navigation
      # response"): the next document a new browsing context's, of a group of its own — named anew, which its realms are
      # made in — and the windows the documents before it opened none of its: their `opener` null (navigables.rs
      # `forget_page_openings`), of the group the page leaves, which they keep (v8_runtime.rb `window_group`).
      # (…its document state's target name none: Chrome and Firefox, of the same origin too; HTML's own rule is of another
      # origin's, WPT coep-navigate-popup and coop-navigated-popup of both)
      # (…named anew: a group of no documents yet, the historical agent cluster key map it keeps an empty one —
      # realm_location.rs `origin_keyed_cluster` — as a session reset's is: `reset!`)
      private def leave_browsing_context_group(isolated)
        @session_history.clear_name
        @runtime.call('forgetPageOpenings')
        @browsing_context_group.leave(isolated)
      end
      # Rebuild the JS Context — or take the one the session's reset left untouched —
      # and load `html` into it. Called from every code path that handles a
      # full-page Rack response (`navigate`).
      #
      # The post-nav grace bridges Capybara's outer-synchronize gap when
      # the new page has no scripts of its own to flip `@timers_active`
      # (e.g. Avo's `redirect_to main_app.hey_path` → static view). Kept
      # small (~10 retry intervals) so failing-assertion paths don't pay
      # for the wait.
      # (…`response` its response, `[status, headers]` — the one the driver reports from now on (`status_code`) — at the
      # page's URL, `referrer` the Referer its request sent, '' none, and `made` what the navigation made of it besides: what
      # HTML "create and initialize a Document object" makes it of — `page_document_init`, document_init.rs)
      # (…`coop_switch` the enforcement result's of the navigation whose response it is, whether its browsing context group
      # is to be left: `commit_coop`)
      # (…`client_id` the reserved client id of the navigation whose response it is: `run_navigation`)
      # (…`keep_traversals`, the traversals the document it replaces queued going on after it: `commit_javascript_document`'s)
      def boot_response_into_ctx(html, response, referrer: nil, initial: false, coop_switch: false, client_id: nil, keep_traversals: false, **made)
        headers = record_response(*response)
        # (…a replay's its entry's classic history API state as the step left it — `history.state` before its scripts run,
        # HTML "update document for history step application" — none where its origin changed: navigation_commit.rs;
        # taken first, so no boot that fails leaves it for the next document)
        history_state = @session_history.take_starting_state
        # (…what it is made of — its type, its policy container, its referrer, its origin, its Refresh, its controller, its
        # opener policy: document_init.rs)
        init = page_document_init(@last_response_status, headers, referrer, **made)
        # (The outgoing page's due-now init ran back at the navigation's entry
        # point — `flush_outgoing_page_init`, called before anything commits.)
        # This IS the commit, so whatever that page stashed dies with it.
        # …and the document it replaces gone, in the order every commit takes (`commit_steps`, document_init.rs
        # `COMMIT_ORDER`): unloaded first (HTML "unload a document and its descendants"): its pagehide and unload, and
        # its frames', while its realms still live — what their handlers send (a beacon, a keepalive fetch) is the old
        # document's, its fetch group's quota with it (`keepalive_document_gone` below). (…what they do to the session
        # history taken by none: navigables.rs `session_history_takes`, HTML's explicit step over Chrome, which keeps a
        # pagehide's pushState — and a navigation they begin made once this document has loaded: `hidden`)
        hidden = false
        commit_steps(
          unload:           -> { hidden = fire_document_teardown },
          # (…its controls' state, as its handlers left it, kept by the entry it leaves)
          save_state:       -> { capture_left_page_state },
          # (…the document state the next one is of the one its `window.name` reads and writes from here on: the leaving
          # one's pagehide wrote its own)
          show:             -> { @session_history.show },
          # (…and the traversals it asked for that no task of it applied: its realm's tasks are gone — but for those the
          # host applies after it, `keep_traversals`: `commit_javascript_document`)
          clear_traversals: -> { @session_history.clear_queued unless keep_traversals },
          # (…its opener policy, what a navigation of the page after is judged by — committed once the document it replaces
          # unloaded, whose handlers' `window.open` its own policy judges — the page's browsing context group left for a
          # new one where it needs, and the next document as cross-origin isolated as that makes it: `commit_coop`)
          commit_policy:    lambda {
            next if initial

            switch, isolated = commit_coop(init['openerPolicy'], init['responseOrigin'], coop_switch)
            leave_browsing_context_group(isolated) if switch
          },
          # The outgoing page's raced fetches die with its VM (fetch ids are per-VM) — a leg delivering after this point
          # would resolve the NEW page's same-numbered fetch with the old page's response — and its workers, its service
          # worker clients and its sockets with it — and the navigations of its frames whose responses were awaited.
          discard:          lambda {
            let_go_of_awaited_navigations
            @worker_host.races_clear
            terminate_document_workers
            sw_unload_document_clients
            drop_document_websockets
            drop_document_long_polls
          }
        )
        # (…the page's next document a fetch group of its own: its keepalive quota anew)
        keepalive_document_gone
        # (…its time origin now, as `Date` reads it: the wall clock's, as its server's `Time.now` is — not where the last
        # page's `Date` had gone on to, however far its virtual clock ran ahead of real time: a page's `Date` 30 s ahead of
        # its server's misreads every "x minutes ago", every expiry it is sent. A document's own clock is the one that
        # never goes back, `performance.now()` its own from 0 — agent_clock.rs)
        clock_epoch_ms = Process.clock_gettime(Process::CLOCK_REALTIME, :float_millisecond)
        # (…and the host's clock's offset from it, of the same read)
        epoch_offset_ms = time_travel_offset_ms(clock_epoch_ms)
        # (…a new environment, as every document is, though its realm is the last one's: V8Runtime#init_page_realm)
        @runtime.rebuild_ctx(client_id: client_id)
        # (…and what the caller's new page holds before its document loads: a blob: document's copy of its own bytes)
        yield if block_given?
        # The lifecycle steps queued on the outgoing page's event loop are the new page's to run.
        Native.sw_queued_steps(@sw_partition).each do |h|
          @runtime.call('swQueueStep', h)
        end
        Native.sw_queued_jobs(@sw_partition).each do |id|
          @runtime.call('swQueueJob', id)
        end
        # The service workers that outlive the navigation follow the new page's clock (timers.js `followWindowClock`).
        @runtime.call('followWindowClock') unless @workers.empty?
        # A full page (re)build disposes every frame realm, so any active
        # `within_frame` scope is now stale — fall back to the main document.
        # Its frames are new navigables, which the nested histories its document state kept from before are not.
        reset_page_scope
        @session_history.rebuilt
        reset_timer_state
        # The response content type drives both the parser choice (XML vs HTML —
        # XHTML/XML/SVG parse case-sensitively, no html/head/body skeleton,
        # `isHtmlDocument` false) and the encoding's HTTP-charset signal.
        init['historyState'] = history_state if history_state
        opts = {
          'traceActive'        => console_wanted?,
          'timezone'           => ENV['TZ'].to_s,
          'timeTravelOffsetMs' => epoch_offset_ms,
          'clockEpochMs'       => clock_epoch_ms,
          'init'               => init,
          'html'               => document_payload(html)
        }
        if @viewport_width && @viewport_height
          opts['viewportW'] = @viewport_width
          opts['viewportH'] = @viewport_height
        end
        opts['touch'] = true if @touch_input
        opts['autoplay'] = true if @autoplay
        opts['mail'] = @mailbox.id
        opts['popupBlocking'] = true if @popup_blocking
        @document_handle = @runtime.call('bootContext', opts).to_i
        @documents_made += 1
        # Drain the app's deferred external-script (chunk) boot chain to quiescence.
        # A dynamically-inserted external <script> runs async (setTimeout 0; HTML
        # "prepare the script" force-async), so a module/chunk loader's scripts
        # haven't executed when boot returns — leaving the page half-booted, where a
        # negative assertion (have_no_*) passes early or a reactive control (a toggle
        # whose handler a chunk wires up) does nothing. `run_loop_step(0)` fires only
        # ALREADY-due timers (the setTimeout(0) chunks + their .then chains, which
        # may insert further due-now chunks), NOT delayed app timers — so a test can
        # still observe the state before a delayed one (smoke_spec "has run the page
        # init a browser runs during the load, but not its later timers"). Bounded by
        # the finite pending-script count.
        BOOT_SCRIPT_DRAIN_MAX_ITER.times do
          break if @runtime.call('pendingExternalScriptCount').to_i.zero?
          @runtime.run_loop_step(0, SETTLE_MAX_ITER_TASKS, yield_on_gen: false)
        end
        # (…its service-worker client record made as it was created — bridge.entry.js `initializeDocument` — a navigation's
        # reserved one let go of where it made none)
        sw_document_loaded(0)
        # (…a new window's initial about:blank completely loaded as it is made, which no parse made and whose `load` never
        # fires: `open_initial_document`)
        if initial
          @runtime.call('completeInitialDocument')
          return
        end
        @polling_grace = POST_NAV_POLL_GRACE_POLLS
        # Its DOMContentLoaded and its `load` are tasks "the end" of its parse queued (bridge.entry.js
        # `realmHooks.taskOfTheEnd`), which the page's due tasks run below — delayed, where its images' responses are still
        # to land, until they do (each a load gate due as far after its fetch as its server took: `await_document_load`).
        flush_page_init
        await_document_load
        @runtime.call('planAfterHiding') if hidden
        @load_navigations_due = true
      end

      # A visit returns once its document has loaded, as a browser's driver waits for `load`: where the load waits on work
      # queued for later — a style sheet, a frame or a script whose server took its time, one a DOMContentLoaded listener
      # inserted, an `@import` tree's next level, its frames' the same however deep, as HTML's iframe delays its document's
      # load by its content's — the event loop is stepped to the time that work is due (`loadDueIn`), task by task, a page
      # timer due before it run as it would be. Never to a timer the load does not wait on: a load held by what no time
      # brings — a testdriver action, a host's answer — lets go after VISIT_LOAD_STALLED_STEPS steps of nothing due later,
      # and none goes past VISIT_LOAD_BUDGET_MS of virtual time, a resource that never lands left to a later drain. (The
      # cap bounds the visit alone: the next read's clock step goes on from where it stopped, as any read's does —
      # `tick_real_time` — so a 20 s sheet still lands, and a page timer still fires, at its own time.)
      def await_document_load
        deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + VISIT_IMAGE_WAIT_S
        await_load_images(deadline)
        return unless @timers_active

        waited = stalled = 0
        while waited < VISIT_LOAD_BUDGET_MS && stalled < VISIT_LOAD_STALLED_STEPS
          await_load_images(deadline)
          due = @runtime.call('loadDueIn').to_f
          break if due.negative?

          step = due.ceil.clamp(0, VISIT_LOAD_BUDGET_MS - waited)
          stalled = step.zero? ? stalled + 1 : 0
          await_images_within step if image_fetches_pending?
          @runtime.run_loop_step(step, SETTLE_MAX_ITER_TASKS, yield_on_gen: false)
          waited += step
        end
        @find_cache_dirty = true if waited.positive? || stalled.positive?
      end

      # …an image whose fetch is under way on a thread of its own, which the document's load waits for: that thread waited
      # for in real time — the one wait for it, the slowest's — the response it brings landing at its time on the clock;
      # none of one begun after the load, which a browser's driver does not wait for either.
      private def await_load_images(deadline)
        while image_fetches_pending? && @runtime.call('loadWaitsOnImages') == true && Process.clock_gettime(Process::CLOCK_MONOTONIC) < deadline
          await_image_fetch(deadline)
        end
      end

      # …and one the load waits for none of, a lazy one, for as long as it may land in the next `ms` of the clock: until its
      # thread has been at work for the time from its beginning to then.
      private def await_images_within(ms)
        at = @runtime.realm_direct_call(0, 'eventLoopNow').to_f + ms
        while image_fetches_pending?
          deliver_image_fetches
          deadline = @image_fetch_results.each_value.map {|slot| slot[:started] + ((at - slot[:began]) / 1000.0) }.max
          break if deadline.nil? || Process.clock_gettime(Process::CLOCK_MONOTONIC) >= deadline

          await_image_fetch(deadline)
        end
      end

      # Run the page's own DUE-NOW init as the load ends — the `setTimeout(0)` a
      # framework queues while parsing, and the microtasks behind it.
      #
      # This is where a browser runs it: Chrome 151 on
      # `<div id=t>…</div><script>setTimeout(() => t.remove(), 0)</script>` serves a
      # document with no `#t` at all. The driver used to leave it pending and let the
      # first element READ fire it instead, which put the page's first re-render in
      # the middle of whatever the test was doing at the time — for Discourse's tag
      # list, in the middle of `all(…).map(&:text)`, detaching the elements the map
      # was walking.
      #
      # `maxMs: 0` fires only what is ALREADY due, so a `setTimeout(fn, 50)` stays
      # pending and a test can still observe the state before it.
      # The document's DOMContentLoaded and `load` are among those tasks — "the end" queued them (bridge.entry.js
      # `realmHooks.taskOfTheEnd`) — each ahead of a `setTimeout(0)` or a message its parse queued, the load where nothing
      # delays it (else in turn, once it no longer is), one its load handlers queue after it. (HTML leaves the order of
      # two task sources to the UA, and the engines differ by the page's shape, measured 2026-11-01: on a page whose
      # parse ends at once, Chrome 156 fires DOMContentLoaded and the load before a parse-time `setTimeout(0)` and a
      # message (`dcl, load, msg, t0`), Firefox 159 the timer before the load, the message after it; on one whose parse
      # waits for a slow external script, Chrome runs the timer and the message before DOMContentLoaded — a parse here
      # never waits, its scripts fetched as it runs. The order here is Chrome's.)
      def flush_page_init
        return unless @timers_active

        # `maxMs: 0` — fire what is already DUE and advance the clock by nothing, so
        # a `setTimeout(fn, 50)` stays pending and a test can still observe the state
        # before it. Capped like every other drain (a page whose zero-delay timer
        # reschedules itself would otherwise burn the full 10 000-iteration budget on
        # every load: measured 33 ms per visit against 9 ms). Swallowed for the same
        # reason `flush_outgoing_page_init` swallows: a page that throws from its own
        # init has a problem, but `visit` isn't it.
        r = @runtime.run_loop_step(0, SETTLE_MAX_ITER_TASKS, yield_on_gen: false)
        @find_cache_dirty = true if r['dirtied'] || r['fired'].to_i > 0
      rescue StandardError => e
        log_console('warn', "page init failed: #{e.class}: #{e.message}")
      end

      # Run one due-now event-loop step on the page being navigated AWAY from,
      # before this navigation commits anything. Two reasons it exists, and the
      # ordering is what makes both work:
      #
      # 1. Its due-now init has persistent side effects the next page reads.
      #    forem's login redirect kicks off `fetchBaseData` — a `setTimeout(0)`
      #    (fetch.js) whose `.then` writes `current_user` to localStorage — but
      #    the interactive gen-yield `settle` bails on the first init mutation
      #    before that due-now fetch fires; without this flush the cache write is
      #    lost on rebuild and the next page (which reads it synchronously to
      #    reveal logged-in UI) renders as logged-out. `maxMs: 0` fires only
      #    ALREADY-due timers (the setTimeout(0) + its `.then` chain), NOT delayed
      #    ones, so the lazy wall-sync timer model is preserved (a freshly-loaded,
      #    not-yet-navigated-away page keeps its own pending setTimeout(0)s
      #    untouched; smoke_spec "has run the page init a browser runs during the
      #    load, but not its later timers").
      #
      # 2. Those tasks can still touch the URL, and a browser lets them — the
      #    outgoing document keeps running until the new response COMMITS.
      #    Measured (Chrome 151, a page whose timers `replaceState('/replaced')`
      #    then `pushState('/pushed')` while a slow `/arrived` is in flight):
      #    `/arrived` loads at `/arrived`, and going back from it lands on
      #    `/pushed` — the outgoing document's entries are real, they just don't
      #    move the incoming document's URL. Running here reproduces that: the
      #    history updates (pushState, replaceState, a traversal's task, which all take
      #    effect IMMEDIATELY on the page URL and the session history) act on the outgoing
      #    entry, and this navigation's own entry (navigation_commit.rs) and its URL
      #    then commit on top. Flushing AFTER the commit — where this used to
      #    live — let a late SPA redirect rewrite the incoming URL instead:
      #    Mastodon signs in to `/`, whose router schedules a `<Redirect to=
      #    '/home'>`, and a `visit` of a profile URL came back reporting — and
      #    rendering — `/home`.
      #
      # `location.* / reload` only PLAN a navigation, which IS moot once we
      # are leaving (the next find's `tick_real_time` would otherwise take a
      # stray planned location and navigate off the freshly-loaded page), so
      # those slots are cleared for the step and restored after — except on the
      # paths where nothing commits, which put them back (`restore_flushed_nav_intents`).
      # Any throw is swallowed: a flaky outgoing-page timer must not abort loading
      # the next page.
      #
      # Two consequences of running here rather than at the rebuild, both intended
      # and both more browser-like: the outgoing page's due-now cookie / storage /
      # `serviceWorker.register()` writes now land BEFORE the navigation request is
      # dispatched (so the request carries what a browser's would), and
      # `capture_left_page_state` sees values its timers set. One is invisible
      # rather than intended: `@navigating` is still false here, so a URL the flush
      # produces doesn't join `@recent_urls` — which is what keeps a polling
      # `have_current_path` from seeing the discarded page's URL.
      # Every "navigate later" slot a page's JS can stash into. Cleared for the
      # duration of the flush and restored after, so the outgoing page's intents
      # neither leak into the incoming page nor clobber the live one. Listed here
      # (rather than saved individually) because a re-assignment does NOT restore a
      # slot mutated IN PLACE.
      # (The page's own plan — its location navigation, its reload, a frame's submission to it — its windows', the
      # host's navigations of its frames and the frames' submissions it routes are stashed alike, in the engine:
      # navigation_plan.rs `flushBegin`.)
      def flush_outgoing_page_init
        # A same-document `history.back()` the flushed page asks for would move the history step under the navigation
        # now committing — the document would end up being the incoming page while the step pointed at the entry the
        # outgoing page stepped to, so a later `go_forward` replayed the wrong entry. Chrome resolves the race the other
        # way (measured, 151: a `history.back()` fired while a slow document is in flight CANCELS that navigation and
        # traverses), but a `visit` that silently doesn't happen is worse for a test driver than a dropped traversal, so
        # the navigation wins and the traversal is let go — the same last-wins rule planned navigations use
        # (session_history.rs `flush_mark`).
        @session_history.flush_begin
        @flushing_outgoing_page = true
        begin
          @runtime.call('flushBegin')
          @runtime.run_loop_step(0, SETTLE_MAX_ITER_TASKS, yield_on_gen: false)
          # (…and the traversals the page asked for before the navigation began, whose tasks a browser would have run by
          # now: the driver took the navigation first)
          @runtime.call('applyOwnTraversals', true)
        rescue StandardError
          # Outgoing page is discarded by this navigation; its flush error is moot.
        ensure
          @flushing_outgoing_page = false
          # What the flush itself planned, kept for the paths that DON'T commit a new
          # document (a `Content-Disposition: attachment` response, a raise mid-fetch):
          # there the page lives on, so its `location.href = …` must still happen.
          @session_history.flush_end
          @runtime.call('flushEnd')
        end
      end

      # Put back what `flush_outgoing_page_init` took from a page that turned out to
      # be staying (see above). `boot_response_into_ctx` drops the stash instead — a
      # committed navigation really does discard the document that stashed it
      # (navigation_plan.rs `flushRestore`: a traversal the flush planned among them).
      def restore_flushed_nav_intents
        # (…let go with the rest where a restore is under way)
        return @runtime.call('flushRestore', true) if @restoring_flushed_nav_intents
        return unless @runtime.call('flushRestore', false) == true

        # And run them. The flush consumed the task that stashed them, so the
        # settle that follows a user action sees nothing left to do and would
        # leave the page sitting on a redirect it has already asked for.
        @restoring_flushed_nav_intents = true
        begin
          # (…a traversal moving a frame among them taken first: its turn, which the flush's tasks ran up to, is over)
          consume_planned_traversal
          drain_pending_navigation
        ensure
          @restoring_flushed_nav_intents = false
        end
      end

      def content_disposition_header(headers)
        value = header_field(headers, 'content-disposition')
        value && header_text(value)
      end

      # …refused where the navigation's source — the realm whose document made it (`@source_realm`, none for the
      # driver's own) — or its target — a frame's (`realm`, the frame realm), none for the top-level one — is sandboxed
      # against downloads: no `allow-downloads` (HTML "allowed to download", navigables.rs `download_allowed`).
      # (…`sandbox` the `[attribute]` the navigation began with where it carries one — else the frame's container's snapshot
      # of it: frame_navigation.rs `frame_sandbox`, asked before the navigation lets it go)
      # (…saved under the name its Content-Disposition gives, else the one a `<a download>` suggests (`hint`), else its URL's
      # last path segment: downloads.rs `filename`)
      def save_downloaded_response(url, headers, body, realm: nil, sandbox: nil, hint: nil)
        source  = @source_realm || realm
        allowed = @runtime.call('downloadAllowed', source.nil? ? -1 : source.to_i, realm.nil? ? -1 : realm.to_i, sandbox)
        # (…a frame's session history as it stood before: a download is no navigation of it)
        frame_navigation_made_no_document(realm) if realm
        # (…the download fails where its body never came whole (Chrome), and none is made where it is not allowed: its body
        # let go unread either way, Rack's close contract)
        unless allowed && !body.is_a?(CutShortBody)
          close_rack_body(body)
          return
        end

        ctype    = (ct = header_field(headers, 'content-type')) && header_text(ct)
        filename = Native.download_filename(content_disposition_header(headers), url.to_s, hint, ctype)
        dir = downloads_directory
        FileUtils.mkdir_p(dir)
        File.binwrite(path = File.join(dir, filename), read_rack_body(body))
        (@saved_downloads ||= []) << [url.to_s, path]
      end

      # …a `data:` URL's, its response its own: no request made of it, and nothing saved of one that is no such URL.
      private def save_data_url(url, hint: nil, sandbox: nil)
        mime, bytes = Native.data_url(url)
        save_downloaded_response(url, {'content-type' => mime}, [bytes], hint: hint, sandbox: sandbox) if mime
      end

      def downloads_directory
        ENV['CSIM_DOWNLOADS_DIR'] || Capybara.save_path || File.join(Dir.pwd, 'tmp', 'downloads')
      end

      # Stamps the default headers every driver-originated request
      # carries: UA, REMOTE_ADDR, cookies, referer, and any sticky
      # headers a previous response asked us to echo. `force: false`
      # (the rack_fetch path) preserves any value the caller already
      # set on `env`, so JS-supplied `XHR.setRequestHeader` /
      # `fetch(..., {headers: ...})` overrides win.
      DEFAULT_HTTP_ACCEPT = 'text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8'.freeze

      # A Rack env for a request to `url`, a URL the URL Standard parsed. Its request target is what a server reads off
      # the request line — the path and query as the URL has them (`request_target`), as a browser sends them: a `[`, a
      # `|`, a backtick unescaped. Rack's builder parses its URL again with Ruby's URI, which refuses some of what the URL
      # Standard keeps, so it is handed the scheme and host alone (`uri_for`'s), and the env takes the target as it is.
      def rack_env_for(url, **opts)
        root, path, query = request_target(url)
        env = Rack::MockRequest.env_for(uri_legal(root || url.to_s.sub(/#.*/m, '')), **opts)
        if root
          env['PATH_INFO']    = path
          env['QUERY_STRING'] = query
        end
        env
      end

      # The headers every request the host sends carries — its user agent, its client's address, a test's sticky headers,
      # an `Accept`, its `Referer` — and its cookies, as `cookie_context` lets the jar give them (the engine's for the
      # request: fetch_hop.rs, navigation_fetch.rs; nil, none).
      # (…its cookies the jar's for the request's URL, `url` — whatever `Host` a test's sticky header sends — as a
      # navigation's are: navigation_fetch.rs `request_headers`)
      def apply_default_request_env(env, url, referer:, cookie_context:, force: true)
        apply_user_agent_env(env, force: force)
        referrer = Native.referrer_url(referer)
        env['HTTP_REFERER'] = referrer if referrer
        attach_cookies(env, url, cookie_context)
      end
      # …those of them the user agent sets of itself, whatever the request: its user agent, its client's address, a test's
      # sticky headers and an `Accept` (`force: false` keeping any the caller set already).
      def apply_user_agent_env(env, force: true)
        # `Rack::MockRequest.env_for` populates `SERVER_NAME` /
        # `SERVER_PORT` from the URL but leaves `HTTP_HOST` nil: the Host every real request sends, set here — but the default
        # host's, the stand-in a real run's 127.0.0.1 is no name of, which an app's host check (Sinatra's) refuses. The
        # IPv4/IPv6 loopback choice reads SERVER_NAME, which matches what real Chrome would have done after DNS resolution.
        unless loopback_stand_in? && env['SERVER_NAME'] == 'www.example.com'
          default_port = env['rack.url_scheme'] == 'https' ? '443' : '80'
          env['HTTP_HOST'] ||= env['SERVER_PORT'].to_s == default_port ? env['SERVER_NAME'] : "#{env['SERVER_NAME']}:#{env['SERVER_PORT']}"
        end
        if force
          env['HTTP_USER_AGENT'] = @default_user_agent || USER_AGENT
          env['REMOTE_ADDR']     = self.class.remote_addr_for(env['SERVER_NAME'])
          @sticky_headers.each {|k, v| env["HTTP_#{k.upcase.tr('-', '_')}"] = v }
        else
          env['HTTP_USER_AGENT'] ||= (@default_user_agent || USER_AGENT)
          env['REMOTE_ADDR']     ||= self.class.remote_addr_for(env['SERVER_NAME'])
          @sticky_headers.each {|k, v| env["HTTP_#{k.upcase.tr('-', '_')}"] ||= v }
        end
        # Browsers always send an `Accept` header; Rack::MockRequest
        # leaves it nil, which Rails reads as `Mime::HTML` *only* in
        # its formats list. Controllers with only `format.turbo_stream`
        # (Avo's actions / flash-render path) then raise
        # `ActionController::UnknownFormat`. Send the same
        # wildcard-trailing Accept Chromium / Firefox use so the
        # server can negotiate — HTML-only routes still pick html,
        # both-available pick the first registered.
        env['HTTP_ACCEPT'] ||= DEFAULT_HTTP_ACCEPT
      end

      # A request's `Cookie`, as its cookie context lets the jar give it (cookie_jar.rs) — none for nil, a request that
      # includes no credentials.
      # (…a script's fetch's carrying its earlier hops' Set-Cookie — Fetch stores each hop's as its response comes, which the
      # next hop's request carries — though the jar has them only as the fetch lands, as its responses come on the event
      # loop's clock: `script_fetch_take`; a script that runs before then reads none of them)
      def attach_cookies(env, url, context)
        kept = Thread.current[:csim_script_fetch]&.[](:cookies)
        cookies =
          if context && kept && !kept.empty?
            Native.cookie_jar_get_with(@cookie_jar, url.to_s, context, cookie_now, kept)
          elsif context
            Native.cookie_jar_get(@cookie_jar, url.to_s, context, cookie_now)
          end
        if cookies.nil? || cookies.empty?
          env.delete('HTTP_COOKIE')
        else
          env['HTTP_COOKIE'] = cookies
        end
      end
      # The mode, credentials mode and referrer policy of the request a subresource's `plan` (subresource_plan.rs) is, as a
      # request the asset cache and `subresource_fetch` make takes them: a no-cors one none — the mode-less request an
      # element's load always was, of no response tainting of its own — but a CORS one's, a plugin's navigation.
      # (…and its destination — subresource_plan.rs `destination` — '' for the empty one: a prefetch's, a `fetch()`'s — and
      # its headers: its `Accept`, a prefetch's a document's with the purpose Fetch has "HTTP-network-or-cache fetch"
      # say of it, which no CORS preflight asks about)
      PREFETCH_HEADERS = %w[Sec-Purpose].freeze
      private_constant :PREFETCH_HEADERS
      private def request_of_plan(plan)
        mode, credentials, policy, _, dest, accept, prefetch = Native.subresource_plan_fields(plan.to_i)
        headers = {'Accept' => accept}
        headers['Sec-Purpose'] = 'prefetch' if prefetch
        mode == 'no-cors' ? [nil, 'same-origin', policy, dest, headers] : [mode, credentials, policy, dest, headers]
      end
      # …and the request a load the host makes for a subresource's `plan` (subresource_plan.rs) is: whether it is a CORS
      # one, its credentials mode, its client — pinned, as it is fetched off the main thread, its opacity the bindings'
      # (`client_for`).
      private def planned_request(plan, realm, referrer: nil)
        mode, credentials, policy, opaque = Native.subresource_plan_fields(plan.to_i)
        [mode == 'cors', credentials, pinned_client(client_for(realm, policy, referrer: referrer.to_s.empty? ? nil : referrer, opaque: opaque))]
      end

      # A navigation's hop's request as its Rack env — to `url` by method `method`, of `body` (nil none) and
      # `content_type` — carrying the headers its navigation gives it (navigation_fetch.rs `hop`: its Fetch metadata,
      # Referer, Origin and cookies, as Rack env pairs; `extra_headers` beside them: the navigation preload marker) and
      # those the user agent sets of itself.
      # (…`cookie_context` the hop's where a service worker could answer it first, whose headers carry no Cookie: the jar's
      # read now, as the request is made — Fetch's "HTTP-network-or-cache fetch" — after the worker's leg)
      private def navigation_hop_env(url, method, headers, body: nil, content_type: nil, extra_headers: nil, cookie_context: nil)
        # (…a body's length sent with it alone — a POST's, an empty one's `0` — a GET's none: Fetch "HTTP-network fetch")
        env = body ? rack_env_for(url, method: method, input: body) : rack_env_for(url, method: method)
        if content_type
          env['CONTENT_TYPE']   = content_type.to_s.empty? ? 'application/x-www-form-urlencoded' : content_type
          env['CONTENT_LENGTH'] = body.to_s.bytesize.to_s
        end
        apply_user_agent_env(env)
        # (…its Cookie the jar's alone, none where the jar gives none — a test's sticky one too)
        env.delete('HTTP_COOKIE')
        headers.each {|k, v| env[k] = v }
        attach_cookies(env, url, cookie_context) if cookie_context
        extra_headers&.each {|k, v| env[k] = v }
        env
      end
      # …sent over the network: its response [status, headers, body], its status an Integer, or nil for a network error;
      # the caller has the engine judge it (`response`), its Set-Cookie with it.
      private def dispatch_navigation_hop(url, env, method, body: nil)
        response = dispatch_rack_or_http(url, env, method: method, body: body) or return nil
        response[0] = response[0].to_i
        # (…a form's POST, answered without error, the end of what the cache stored for its URL, as a script's is:
        # `rack_fetch`)
        @http_cache.invalidate(url.to_s, method, response[0], response[1])
        response
      end

      # The Navigation Preload request: a parallel GET the browser issues for a navigation whose
      # controlling SW has preload enabled, exposed to the SW as `event.preloadResponse`. It IS the
      # hop's navigation request (its `network_headers`: navigation_fetch.rs `hop` — dest, mode
      # 'navigate', Referer, Sec-Fetch-Site, cookies — so the server sees exactly what a no-SW navigation
      # would) plus the `Service-Worker-Navigation-Preload` header carrying the registration's header
      # value, its Set-Cookie stored in the hop's `cookie_context`. The SW intercepts the FINAL URL (a
      # pre-SW network redirect already happened), so this is a single hop — no redirect loop. Returns
      # the response as the fetch event's JSON carries it (`Native.preload_response_wire`), or a network error's.
      def navigation_preload_response(url, network_headers, header_value, cookie_context:)
        env = navigation_hop_env(
          url,
          'GET',
          network_headers,
          extra_headers:  {'HTTP_SERVICE_WORKER_NAVIGATION_PRELOAD' => header_value.to_s},
          cookie_context: cookie_context
        )
        response = dispatch_navigation_hop(url, env, 'GET') or return NETWORK_ERROR_REPLY
        status, headers, resp_body, reason = response
        store_set_cookies(headers, url, cookie_context)
        cut_short = resp_body.is_a?(CutShortBody)
        # The UA transparently decodes a Content-Encoding'd body before the SW's `event.preloadResponse.text()` sees it —
        # the header stays, the bytes are inflated (as the regular fetch path does), one that fails a network error, as
        # a preload that fails is: `event.preloadResponse` rejects (Service Workers "Handle Fetch").
        raw  = read_rack_body(resp_body)
        body = decode_content_encoding(raw, headers) or return NETWORK_ERROR_REPLY
        Native.preload_response_wire(status.to_i, headers, body, url.to_s, reason, cut_short, raw.bytesize) || NETWORK_ERROR_REPLY
      rescue StandardError
        NETWORK_ERROR_REPLY
      end

      # A frame's navigation that FAILED — a network error: the frame commits an error document at the target URL (an empty
      # one, as a failed `src` does), not keeping the document it unloaded — one of inline content, made with no reserved
      # client (HTML "create a document for inline content"), so no service worker's client nor one it controls, and of a
      # new opaque origin, as a top-level one's is (`commit_error_document`).
      def commit_frame_error_document(realm_id, url, navigated: nil, began: nil)
        commit_frame_document(realm_id, url.to_s, '', 'text/html', doc_origin: 'null', inline: true, navigated: navigated, began: began)
      end
      # The document a frame's navigation makes, committed into it — an entered one's scope following it
      # (`reload_frame_realm_by_id`).
      private def commit_frame_document(realm_id, url, bytes, content_type, **response)
        reload_frame_realm_by_id(realm_id, url, bytes, content_type, **response)
      end

      # A top-level navigation that FAILED — a network error: Chrome still commits an error document at the target URL, so
      # the URL moves even though nothing loaded.
      # (…its origin a new opaque one, whatever its URL's: HTML "determine the origin" for a navigation params' error —
      # Chrome and Firefox measured: a window of the failed URL's origin finds it by no name)
      # (…`coop_switch` what its navigation's responses needed, which its opener policy of none adds to: `commit_coop`)
      def commit_error_document(url, coop_switch: false, referrer: nil, navigated: nil)
        self.page_url = url
        boot_response_into_ctx('', [0, {'content-type' => 'text/html'}], referrer: referrer, coop_switch: coop_switch, inline: true, origin: 'null', navigated: navigated)
      end
      # Whether `url` is an HTTP(S) URL — one a fetch goes over the network for, and the only kind a redirect is followed to.
      def http_url?(url) = url.to_s.match?(%r{\Ahttps?://}i)
      # Cross-host hop (e.g. Discourse's `discourse_connect` flow
      # redirecting to a real WEBrick on `localhost:9100`) must cross
      # the wire — Rails' router doesn't have routes for the external
      # server's paths, and the external server's redirect back to the
      # app host needs to come through @app again. Real-browser drivers
      # get this for free; we have to detect the boundary. nil for a network error (`framed_response`).
      # (…`transport` the caller's own, where it sends every hop the app does not serve itself — an event stream's, which
      # Net::HTTP would read whole: `event_stream_transport`; the app's own it answers as it answers any, on the caller's
      # thread, its body read as the app writes it)
      # (…a worker's thread marked as it waits on the network, the app's or another host's: no hang, `await_worker_reply`)
      private def on_network
        record = Thread.current[:csim_worker_record]
        return yield unless record

        begin
          record[:host].on_network(record[:handle], true)
          yield
        ensure
          record[:host].on_network(record[:handle], false)
        end
      end
      def dispatch_rack_or_http(url, env, method: 'GET', body: nil, transport: nil) = on_network { dispatched(url, env, method:, body:, transport:) }
      private def dispatched(url, env, method:, body:, transport:)
        # (…its Fetch Metadata sent to a potentially trustworthy URL alone — Fetch "append the Fetch metadata headers for a
        # request" — which the request's own verdicts read all the same: its SameSite cookies, already attached)
        env = env.reject {|k, _| k.start_with?('HTTP_SEC_FETCH_') } unless potentially_trustworthy_url?(url)
        # A request of a host the app does not serve (`reaches_app?`) is a network error — none goes out of the process —
        # unless the session allows the network (`external_network:`): a test's page is the app's, and an outside host's
        # response — an embed's, a CDN's, an API's — would make it depend on the network (a connect that stalls, a third
        # party's script run in-process). Where it is allowed and the network is blocked (WebMock) or the host is
        # unreachable, the request falls back to @app — Rails will 404 or otherwise handle it, for tests that route
        # through an external OAuth provider URL without intending the call to land. Every kind of request comes here — a
        # navigation's hop, a subresource's, a worker's, an event stream's (`transport`) — but a WebSocket's, which
        # `ws_open` gates the same way.
        own = reaches_app?(url)
        unless own
          return nil if network_refused?(url, own)

          remote = transport ? transport.(url, env) : net_http_fetch(url, env, method: method, body: body)
          return nil if remote == :network_error
        end
        # (…an interim response the app sends ahead of its own, 103 Early Hints: its time alone kept, the first's)
        interim = nil
        env['rack.early_hints'] = ->(_headers) { interim ||= server_slept }
        status, headers, body, reason = remote || [*app_call(env, deferring: !transport.nil?, own_host: own), said_reason_phrase(env)]
        # (…how long the servers had slept as its headers came, and as that did, its last members: its body may be read
        # here, `framed_response`)
        answered = server_slept
        response = framed_response(method, status, headers, body)
        # (…the app's body the caller's own from here, which a cancel while it was framed left to the reader: app_call)
        Thread.current[:csim_event_stream_app_body] = nil if transport
        return nil unless response
        status, headers, body = response
        [status, utf8_tagged_headers(headers), body, reason, answered, interim]
      end

      # A response's reason phrase is what its status line gave, which a Rack response has none of: its status message is
      # its status's own (response_wire.rs) unless whoever serves it says what its status line would read — a test
      # server that writes one, in the request's `env` under REASON_PHRASE_ENV (an empty one: a response with no reason
      # phrase, HTTP/2's) — or the host read one off a wire (`net_http_fetch`, a hijacked response's). It is a part of
      # the response beside its status, headers and body, the fourth, which the HTTP cache keeps with it and the wire
      # takes (`status_text:`): no header's to give.
      REASON_PHRASE_ENV = 'capybara.simulated.reason_phrase'
      # (…RFC 9110 §15.1's `reason-phrase`: tabs, spaces, visible characters and obs-text — no CR or LF. A NUL is let
      # through to the engine, which fails the response for it as for one in a header: response_wire.rs)
      REASON_PHRASE     = /\A[\0\t\x20-\x7E\x80-\xFF]*\z/n
      private_constant :REASON_PHRASE

      # …what the server of `env`'s request said its is, nil for none — or for one no status line could carry.
      private def said_reason_phrase(env)
        reason = env[REASON_PHRASE_ENV]
        reason if reason.is_a?(String) && reason.b.match?(REASON_PHRASE)
      end

      # The app's answer to `env`. A reader thread the session may cancel as it goes (an event stream's:
      # `EventSourceCancelled`) calls it `deferring` that cancellation until the app has answered — a thread stopped in
      # the middle of a middleware or a query on the test's shared database connection would leave it mid-way for the
      # next request — and lets go of the body the app gave before it ends. The session's cancellation alone: the app's
      # own `Timeout.timeout` (Rack::Timeout, a client library's) still interrupts it.
      # (…`own_host` that a browser's request would have reached the app — `reaches_app?`: another host's that the network
      # refused comes to it as well, for a 404, and what it raises of that is no error of the test's: it goes up to what asked, a
      # network error)
      def app_call(env, deferring: false, own_host: true)
        return hijacked_by_header(env, rack_response(in_app_call { @app.call(env) })) unless deferring

        in_app_call {
          Thread.handle_interrupt(EventSourceCancelled => :never) {
            response = rack_response(@app.call(env))
            response[2].close if Thread.pending_interrupt?(EventSourceCancelled) && response[2].respond_to?(:close)
            # (…and kept where the reader finds it, which a cancel before the response reaches it — while it is framed —
            # would otherwise leave open)
            Thread.current[:csim_event_stream_app_body] = response[2]
            response
          }
        }
      rescue Exception => e # rubocop:disable Lint/RescueException
        raise unless own_host && app_exception?(e)

        # (…as the stack a browser run has: Capybara::Server::Middleware records it, and Puma answers every client a 500 of
        # its message and backtrace, no Content-Type — Puma 8 under Capybara, measured)
        @driver&.app_raised(e)
        env[HIJACK_UNDONE]&.call
        puma_error_response(e)
      end
      # What a request offered `rack.hijack` has called where the app took it and then raised: the 500 is its answer.
      HIJACK_UNDONE = 'csim.hijack_undone'
      # …an answer whose `rack.hijack` header takes the connection once the head has gone out on it (Rack SPEC "partial hijack"),
      # where the request offered it: the head written, the rest the app's to write, now or later, the body ignored. (…but a
      # redirect's, which is followed whatever is written after it)
      private def hijacked_by_header(env, response)
        status, headers, body = response
        take = env['rack.hijack?'] && headers.respond_to?(:to_h) && headers.to_h['rack.hijack']
        return response if !take.respond_to?(:call) || [301, 302, 303, 307, 308].include?(status.to_i)

        body.close if body.respond_to?(:close)
        fields = headers.to_h.except('rack.hijack').flat_map {|name, value| Array(value).flat_map {|v| v.to_s.split("\n") }.map {|v| "#{name}: #{v}\r\n" } }
        io     = env['rack.hijack'].call
        io.write "HTTP/1.1 #{status.to_i} \r\n#{fields.join}\r\n"
        # (…on a thread of its own, as a server's is: it may write for as long as it likes)
        Thread.new do
          take.call io
        rescue SystemCallError, IOError
          # (…the page gone, and its connection with it)
          io.close
        rescue Exception => e # rubocop:disable Lint/RescueException
          @driver&.app_raised(e) if app_exception?(e)
          io.close
        end
        [-1, {}, []]
      end
      # …what the app answered, where Puma can write it: one whose headers or body it cannot iterate — no Rack response at
      # all, an app's `nil`, a branch's stray value — is the 500 of the error writing it raises, which Puma answers every
      # client (its lowlevel error, Puma 8 measured), and which no middleware records: the app raised nothing.
      private def rack_response(response)
        _, headers, body = response
        return response if headers.respond_to?(:each) && (body.respond_to?(:each) || body.respond_to?(:call))

        unwritable = headers.respond_to?(:each) ? body : headers
        # (…its body closed all the same, as a server does every body it is done with — Rack SPEC; the error's backtrace
        # none, which Puma's has, the error raised by no code of the app's)
        body.close if body.respond_to?(:close)
        puma_error_response(NoMethodError.new("undefined method 'each' for #{unwritable.inspect}", :each, receiver: unwritable))
      end
      private def puma_error_response(e)
        body = "Puma caught this error: #{e.message} (#{e.class})\n#{e.backtrace&.join("\n") || '<no backtrace available>'}"
        [500, {'content-length' => body.bytesize.to_s}, [body]]
      end
      # Whether `e` is what the app raised, of what goes up through its call — not a process's or a thread's own way out, nor
      # the driver's cancelling of it — any class of exception, a LoadError's or a test's, as Middleware's `rescue` has it.
      private def app_exception?(e) = !(e.is_a?(SystemExit) || e.is_a?(SignalException) || e.is_a?(EventSourceCancelled))

      # A body that ended before its Content-Length did: the bytes that came, and then a network error.
      CutShortBody = Struct.new(:bytes) {
        def each = yield(bytes)
      }

      # A response read as an HTTP/1.1 client reads it off the wire (RFC 9112 §6.3) — the app's, and a remote one as
      # Net::HTTP gave it (a body short of its length read as far as it came, a decoded one given its decoded length):
      # unless a Transfer-Encoding frames its body, its Content-Length values that differ are a network error (nil — a
      # navigation fails, Chrome and Firefox measured), and its body — but a HEAD's, a 1xx's, a 204's, a 205's and a
      # 304's, which have none whatever the app gave (Chrome's and Firefox's) — is as long as one says (the engine's
      # `message_length`): what is past it dropped, what falls short of it a `CutShortBody` (a fetch's body then fails as
      # it is read; a document renders what came, as Firefox does — Chrome commits an empty one).
      # (…one of a status no response can have — no three digits — none at all: a network error, as a malformed one is)
      def framed_response(method, status, headers, body)
        return nil unless (0..999).cover?(status.to_i)

        # (…what paced the response before it, a redirect's, none of this one's)
        Thread.current.thread_variable_get(:csim_server_slept)&.delete :paced
        return [status, headers, body] if headers.any? {|k, _| field_name?(k, 'transfer-encoding') }

        fields         = headers.filter_map {|k, v| v if field_name?(k, 'content-length') }
        framed, length = Native.message_length(fields.empty? ? nil : Native.combined_field(fields.flatten))
        unless framed
          close_rack_body(body)
          return nil
        end
        code = status.to_i
        return [status, headers, body] if length.nil? || method.to_s.casecmp?('HEAD') || code < 200 || [204, 205, 304].include?(code)

        # (…read no further than its length: what is past it is the next message's, which may never end)
        bytes = read_rack_body(body, length)
        return [status, headers, CutShortBody.new(bytes)] if bytes.bytesize < length

        [status, headers, [bytes.bytesize > length ? bytes.byteslice(0, length) : bytes]]
      end

      # A response's header values tagged by what their bytes are — UTF-8 where they are that, binary where not: a
      # binary-tagged one (a Net::HTTP-backed proxy's — rack-proxy's) is the wire's bytes all the same, and a reader takes
      # a header as text — a Timing-Allow-Origin handed to the page, a Last-Modified; one that is no UTF-8 (a Latin-1
      # filename or cookie byte), tagged UTF-8 or not, every reader takes as bytes. The app's own hash is left as it gave
      # it.
      def utf8_tagged_headers(headers)
        retag = ->(v) {
          next v unless v.is_a?(String) && (v.encoding == Encoding::BINARY || (v.encoding == Encoding::UTF_8 && !v.valid_encoding?))

          utf8 = v.dup.force_encoding(Encoding::UTF_8)
          utf8.valid_encoding? ? utf8 : (v.encoding == Encoding::BINARY ? v : v.b)
        }
        return headers unless headers.respond_to?(:each_pair) && headers.any? {|_, v| Array(v).any? {|e| !retag.(e).equal?(e) } }

        out = headers.dup
        headers.each_pair {|k, v| out[k] = v.is_a?(Array) ? v.map(&retag) : retag.(v) }
        out
      end

      # The app's host — `Capybara.app_host`, the server's, or the default stand-in — as Capybara has it NOW: a test may set
      # `Capybara.app_host` whenever it likes (a tenant's subdomain per test), and the session's Browsers live across tests.
      # Read as each request is made; its parts parsed once per host (`app_url_parts`).
      private def default_host
        app_host, server_host, server_port = ::Capybara.app_host, ::Capybara.server_host, ::Capybara.server_port
        memo = @default_host_memo
        return memo[3] if memo && memo[0] == app_host && memo[1] == server_host && memo[2] == server_port

        (@default_host_memo = [app_host, server_host, server_port, self.class.default_host].freeze)[3]
      end
      # …and whether that host is the stand-in for the app's server on 127.0.0.1 — a secure context as that is (url_ops.rs
      # `LOOPBACK_STAND_IN`), the session history told as it changes — none for a session that serves every host at the URL
      # it asks for.
      private def loopback_stand_in?
        on = self.class.default_host_stands_in? && !@all_hosts_local
        unless on == @loopback_stand_in
          @loopback_stand_in = on
          @session_history.loopback_stand_in = on
        end
        on
      end

      # Whether a browser's request of `url` would have reached the app's server — asked of its host, whatever page made it:
      # the app's own host and port (`default_host`), or that port under another name that resolves to the server, which a
      # run with one listens on under any: a subdomain's, an apex's — a name of the app's site, or any name at a port no CDN
      # is on (cuprite with `host-resolver-rules`, measured). A limit: another site's name at the same non-default port
      # counts, which a browser reaches only where it resolves here. (…none of the sibling names on the default stand-in: a
      # real run's server is 127.0.0.1 and a port, which `www.example.com`'s sibling names do not reach.) A loopback name —
      # `127.0.0.1`, `localhost`, `[::1]` — at `Capybara.server_port` reaches the app's own server whatever stands in for it
      # (a mailer's link from `default_url_options`); and so does the origin of a document the app served this session —
      # a page loaded under an `app_host` a test has since moved on from (`app_served`). Every host does where the session
      # serves them all in-process (the WPT runner's `@all_hosts_local`); a URL of no host — relative, or a scheme's of
      # none — is no other host's. The last URL's answer kept: a hop asks it of its cache and of its dispatch alike.
      private def reaches_app?(url)
        return true if @all_hosts_local

        url  = url.to_s
        host = default_host
        memo = @reaches_app_memo
        return memo[2] if memo && memo[0] == url && memo[1].equal?(host)

        verdict = judge_reaches_app(url, host)
        @reaches_app_memo = [url, host, verdict].freeze
        verdict
      end
      private def judge_reaches_app(url, host)
        uri = parse_url(url)
        return true if uri.nil? || uri[:hostname].empty?
        return true if LOOPBACK_NAMES.include?(uri[:hostname]) && (port = ::Capybara.server_port.to_i).positive? && effective_port(uri) == port
        return true if @app_served_origins&.include?(uri[:origin])

        app = app_url_parts(host)
        return true if app.nil? || app[:hostname].empty?
        return false if effective_port(uri) != effective_port(app)
        return true if uri[:hostname] == app[:hostname]
        return false if loopback_stand_in?

        ![80, 443].include?(effective_port(uri).to_i) || Native.site(url).to_s == Native.site(host.to_s).to_s
      end
      LOOPBACK_NAMES = %w[127.0.0.1 localhost [::1]].freeze

      # The app's host's URL parts (`default_host`'s), parsed once per host.
      private def app_url_parts(host = default_host)
        @app_url_parts = [host, parse_url(host.to_s)].freeze unless @app_url_parts&.first.equal?(host)
        @app_url_parts.last
      end

      # A document the app served — a navigation's response that reached it (`navigation_network_hop`): its origin the
      # app's from here on in this session, whatever `Capybara.app_host` says next (`reaches_app?`); forgotten by `reset!`.
      private def app_served(url)
        origin = parse_url(url.to_s)&.[](:origin)
        return if origin.nil? || origin == 'null' || (@app_served_origins ||= Set.new).include?(origin)

        @app_served_origins << origin
        @reaches_app_memo = nil
      end

      # Whether a request of `url` is refused — a host the app does not serve, which the session sends nothing to
      # (`external_network:` false), or none it lists (an Array of `host` / `host:port`: `Browser.external_network_hosts`):
      # `dispatched`, and the caches a response of the network may be served from without coming to it.
      def network_refused?(url, own = reaches_app?(url))
        return false if own
        return true unless @external_network
        return false if @external_network == true

        uri = parse_url(url.to_s) or return true
        hostname = uri[:hostname].delete_suffix('.')
        !@external_network.any? {|allowed| allowed == hostname || allowed == "#{hostname}:#{effective_port(uri)}" }
      end
      public :network_refused?

      # The hosts of an `external_network:` Array, each a host or `host:port` — a name, an IPv4 address, an IPv6 one in
      # brackets — as the URL parser writes a URL's host (lowercased, an IDN its A-label) with no trailing dot; anything else
      # (a scheme, a path, whitespace, an IPv6 address unbracketed, a wildcard — no pattern is matched — a port out of range)
      # an ArgumentError.
      def self.external_network_hosts(list)
        list.map do |entry|
          text = entry.to_s
          raise ArgumentError, "external_network: #{entry.inspect} is no host or host:port" unless text.match?(/\A(?:\[[0-9A-Fa-f:.]+\]|[^\s\/:@?#\[\]*]+)(?::\d{1,5})?\z/)

          port   = text[/:(\d+)\z/, 1]&.to_i
          raise ArgumentError, "external_network: #{entry.inspect} has a port out of range" if port && !(1..65_535).cover?(port)

          host   = port ? text.delete_suffix(":#{port}") : text
          parsed = Native.url_parts("http://#{host}/", nil) or raise ArgumentError, "external_network: #{entry.inspect} is no host"
          name   = URL_PARTS.zip(parsed).to_h[:hostname].delete_suffix('.')
          port ? "#{name}:#{port}" : name
        end.uniq.freeze
      end

      def effective_port(url)
        url[:port].empty? ? (%w[https: wss:].include?(url[:protocol]) ? 443 : 80) : url[:port].to_i
      end

      # Returns a Rack-shaped triple, `:network_error` where the server
      # answered with no message to read, or `nil` if the network attempt
      # failed otherwise — the caller falls back to @app.call so
      # WebMock-blocked external URLs (Discourse's OAuth provider
      # redirects) still round-trip through Rails like before. Its
      # Cookie is the one the jar gave the request's own URL
      # (`attach_cookies`), as every request's is. No redirect-follow
      # either — navigate / rack_fetch's loop chooses per hop.
      def net_http_fetch(url, env, method: 'GET', body: nil)
        uri = uri_for(url)
        Net::HTTP.start(uri.host, uri.port, use_ssl: uri.scheme == 'https', open_timeout: 5, read_timeout: 30) do |http|
          req = net_http_request(method.to_s, env_request_target(env))
          env_header_fields(env).each {|name, value| req[name] = value }
          req['Content-Type'] = env['CONTENT_TYPE'] if env['CONTENT_TYPE']
          req.body = body if body && !body.empty?
          resp = http.request(req)
          # (…each name's fields as they came — Rack 3's Array for a repeated one — where `each_capitalized` joins them,
          # and two Set-Cookie fields, the first's Expires holding a comma, made one cookie)
          headers = {}
          resp.each_capitalized_name {|k| fields = resp.get_fields(k); headers[k] = fields.one? ? fields.first : fields }
          # (…and the reason phrase its status line gave, which is its status message)
          [resp.code.to_i, headers, [resp.body || ''], resp.message.to_s]
        end
      rescue SystemExit, Interrupt, NoMemoryError
        raise
      rescue EOFError, Net::HTTPBadResponse, Net::HTTPHeaderSyntaxError, Zlib::Error
        # (…the server answered with no message Net::HTTP could read — closing before a status line, a malformed one, a
        # body its coding cannot be undone of: a network error, not a request for the app to serve)
        :network_error
      rescue Exception  # WebMock::NetConnectNotAllowedError descends from Exception, not StandardError
        nil
      end

      # Net::HTTP's request classes by the method each sends (`Net::HTTP::Get` for `GET`, …), which know whether their
      # response has a body: a HEAD's has none to read.
      NET_HTTP_REQUESTS = Net::HTTP.constants(false).filter_map {|name|
        request = Net::HTTP.const_get(name, false)
        [request::METHOD, request] if request.is_a?(Class) && request < Net::HTTPRequest
      }.to_h.freeze
      private_constant :NET_HTTP_REQUESTS

      # A request of `method` for `path`: Net::HTTP's class for it, or — any other token, which Fetch sends as the page
      # wrote it (a `patch` too: only the six it normalizes are uppercased) — a generic request of that token. Never a
      # constant the page names: a lookup by the token would find any class there is (`Logger`, `File`) and make one.
      private def net_http_request(method, path)
        NET_HTTP_REQUESTS[method]&.new(path) || Net::HTTPGenericRequest.new(method, true, true, path)
      end

      # The header fields a Rack env's request sends, by their names on the wire: its `HTTP_*` entries but `Host`, which the
      # connection's URL names.
      def env_header_fields(env)
        env.filter_map {|k, v|
          next unless k.is_a?(String) && k.start_with?('HTTP_') && k != 'HTTP_HOST'

          [k.delete_prefix('HTTP_').split('_').map(&:capitalize).join('-'), v.to_s]
        }
      end

      # Whether a URL is potentially trustworthy (Secure Contexts §3.2, the engine's: url_ops.rs `potentially_trustworthy_url`
      # — of an https or wss origin, a loopback host's or a `localhost` one's): one a request's Fetch Metadata goes to (Fetch
      # "append the Fetch metadata headers for a request").
      def potentially_trustworthy_url?(url) = Native.potentially_trustworthy_url(url.to_s)

      # A response's Set-Cookie fields — one cookie each (Rack 2 joins them with a newline, Rack 3 gives an Array;
      # splitting first keeps the second of two, Rails' session cookie beside `remember_user_token`) — stored for `url`
      # in `context`, the engine's for the request that got the response (fetch_hop.rs) — none for nil, a request
      # that included no credentials (Fetch "HTTP-network fetch": a response's cookies are stored only where it did).
      def store_set_cookies(headers, url, context)
        return unless context

        sc = header_field(headers, 'set-cookie')
        return if sc.nil? || sc.empty?

        # (…a script's fetch's kept for it to store as it lands: `script_fetch_take`)
        fetch = Thread.current[:csim_script_fetch]
        (sc.is_a?(Array) ? sc : sc.split("\n")).each do |line|
          next (fetch[:cookies] ||= []) << [url.to_s, line.to_s, context] if fetch

          Native.cookie_jar_set(@cookie_jar, url.to_s, line.to_s, context, cookie_now)
        end
      end

      # A response's headers as a map: a Hash as it is, a header list given as pairs — a Rack 2 app's, a service worker's —
      # one of them, a repeated name's fields all kept (response_headers.rs `header_map`).
      def header_map(headers) = headers.is_a?(Hash) ? headers : (Native.header_map(headers) || {})

      # A response's header `name`, by its name ASCII case-insensitively — a Rack 2 app may spell it any way — or nil.
      def header_field(headers, name)
        headers&.each {|key, value| return value if field_name?(key, name) }
        nil
      end
      # Whether a response header's `key` is the field `name`: ASCII case-insensitively, as field names compare (RFC 9110
      # §5.1) — not by Unicode case folding, under which `ſet-cookie` would be `set-cookie` — and with none of the folded
      # copies of both that `casecmp?` makes, which every lookup paid per header of the response it scanned.
      def field_name?(key, name) = key.to_s.casecmp(name)&.zero? || false

      # Header names/values are BYTE sequences (RFC 9110), and script reads them
      # isomorphic-decoded — each byte the code point it is (Fetch's header list,
      # Chrome measured: UTF-8 `café` reads `cafÃ©`, a lone 0xE9 `é`). Per-value HTTP
      # -whitespace normalization happens upstream, BEFORE duplicate values are
      # combined (WptRunner.combine_headers) — not here, where a combined value like
      # `", "` (two empty fields) would wrongly lose its trailing space. An
      # Array-valued header (a Rack app emitting a repeated field) is combined with
      # `, ` — the WHATWG "combine" separator getAllResponseHeaders exposes, matching
      # both real browsers and the harness's combine_headers. So a header's value as script reads it is its fields
      # combined (http_cache.rs `combine`), each byte the code point it is — what a response's whole header list is shaped
      # by (response_wire.rs `header_text`).
      def header_text(value) = Native.header_text(value)


      # …parsed as the page parses a URL (url_ops.rs): Ruby's URI refused what the URL Standard keeps, and the URL came
      # back unresolved (`location.href = '/a|b'` left `current_url` the bare path).
      def resolve_against_current(url, use_base: false)
        # Inside a `within_frame` block the "current document" is the frame's,
        # so links / form actions resolve against the frame's URL + <base href>.
        doc_url = current_browsing_context_url || default_host
        # The document's base URL — its `<base href>`'s — when the page's own links / form actions are being resolved,
        # there being a document (before the first visit there is only the empty one, at about:blank); `visit` passes no
        # `use_base`, so an address-bar navigation reaches the URL the test typed.
        base = (use_base && current_browsing_context_url && document_base_url) || doc_url
        parse_url(url.to_s, base)&.fetch(:href) || url
      end

      # The active document's base URL (the engine's, as `document.baseURI` reads it) — routed to the current frame realm
      # inside `within_frame`, else the main document — or nil for none.
      def document_base_url
        url = dom_call('baseURL').to_s
        url.empty? ? nil : url
      end

      # The fields of a CORS-preflight's response its verdict reads (fetch_plan.rs `preflight_answer`, cors.rs `preflight`).
      PREFLIGHT_RESPONSE_HEADERS = %w[
        access-control-allow-origin access-control-allow-credentials access-control-allow-methods access-control-allow-headers
        access-control-max-age
      ].freeze

      # Fetch "CORS-preflight fetch": an OPTIONS with Access-Control-Request-Method / -Headers (`unsafe`, the request's
      # CORS-unsafe header names) + Origin, sent — its [status, headers], or nil where nothing answered (what comes of it:
      # cors.rs `preflight`).
      def cors_run_preflight(target, method, unsafe, req_origin, referer, sec_fetch)
        env = rack_env_for(target, method: 'OPTIONS')
        env['REQUEST_METHOD'] = 'OPTIONS'
        # The preflight's Referer is the request's referrer under its referrer policy —
        # the SAME value the actual request sends (computed by the caller), not the raw
        # document URL (cors-preflight-referrer).
        # (…and no cookies: a CORS-preflight is always uncredentialed, even where the request that follows is)
        apply_default_request_env(env, target, referer: referer, force: false, cookie_context: nil)
        # A CORS-preflight is a fetch, so it carries fetch's default `Accept: */*` (NOT
        # the navigation Accept apply_default_request_env sets) — some handlers reject a
        # preflight whose Accept isn't */* (preflight.py).
        env['HTTP_ACCEPT'] = '*/*'
        env['HTTP_ORIGIN'] = req_origin
        # (…its Fetch Metadata the request's, whose origin, URL list, mode and destination it has)
        env['HTTP_SEC_FETCH_SITE'], env['HTTP_SEC_FETCH_MODE'], env['HTTP_SEC_FETCH_DEST'] = sec_fetch if sec_fetch
        # Access-Control-Request-Method carries the request's (already-normalized) method
        # VERBATIM — `patch` stays `patch`, matching the byte-case-sensitive grant check.
        env['HTTP_ACCESS_CONTROL_REQUEST_METHOD'] = method.to_s
        env['HTTP_ACCESS_CONTROL_REQUEST_HEADERS'] = unsafe.join(',') unless unsafe.empty?
        response = dispatch_rack_or_http(target, env, method: 'OPTIONS', body: nil) or return nil
        status, ph, pbody = response
        close_rack_body(pbody)
        [status, ph]
      end

      # The last event ID string the request of an EventSource's reconnection sends, '' for none: its header's bytes, UTF-8.
      def last_event_id(request) = request.dig('headers', 'Last-Event-ID').to_s.encode(Encoding::ISO_8859_1).force_encoding(Encoding::UTF_8)
      # A request's author headers as [name, value] pairs, the plan's to carry across its hops (fetch_plan.rs), each value
      # the bytes it is sent as: script's text has a code point for each (Fetch "isomorphic encode").
      def request_header_pairs(headers)
        return [] unless headers.is_a?(Hash)

        headers.map {|name, value|
          value = value.to_s
          [name.to_s, value.ascii_only? ? value : value.encode(Encoding::ISO_8859_1).b]
        }
      end
      # …and the fields of a hop's response it reads: WWW-Authenticate, Access-Control-Allow-Origin and -Credentials,
      # Referrer-Policy (parsed) and the Location fields.
      def response_fields(headers)
        www = header_field(headers, 'www-authenticate')
        [
          www && header_text(www),
          cors_value(headers, 'access-control-allow-origin'),
          cors_value(headers, 'access-control-allow-credentials'),
          referrer_policy_header(headers),
          Native.location_fields(headers)
        ]
      end
      # A response `plan`'s chain of hops ended in, as its host reads it: marked tainted where the chain left its client's
      # origin though its mode makes it no CORS one — what a mode-less load's resource is not CORS-same-origin by (a sheet's
      # origin-clean flag unset, sheet_fetch.rs `fetch`) — and carrying the URLs its redirects went through to it (its URL
      # list, where it was redirected: the network's hops alone where a service worker's redirects came before them) and
      # what its entry in the timeline is told of the chain (`FetchPlan#timing`).
      def chain_response(out, plan, tainted, timing)
        return out unless out

        out['tainted']  = true if tainted
        out['timing']   = timing
        out['url_list'] = plan.url_list if plan.redirected?
        out
      end

      # The response headers a cross-origin "cors" response exposes to getResponseHeader / getAllResponseHeaders
      # (cors.rs `exposed_names_for_ruby`): the CORS-safelisted ones and those Access-Control-Expose-Headers names — every
      # one for its `*`, but for a credentialed response — never a forbidden one (Set-Cookie).
      def cors_exposed_headers(headers, credentialed = false)
        names = headers.keys
        kept  = Native.cors_exposed_names(names.map(&:to_s), cors_value(headers, 'access-control-expose-headers'), credentialed == true)
        kept.to_h {|i| [names[i], headers[names[i]]] }
      end

      # A response header's value as text, by its name in any case — nil for none.
      def cors_value(headers, name)
        pair = (headers || {}).find {|k, _| field_name?(k, name) }
        pair && header_text(pair.last)
      end

      # The origin of a URL — `scheme://host[:port]` with the default port (80/443)
      # elided — for the CORS same/cross-origin comparison. nil for a non-http(s) or
      # unparseable URL (about:blank / data: / a relative current_url) so CORS never
      # treats those as a comparable origin.
      def url_origin(url)
        # (…serialized by the parser: scheme and host lowercased, a default port dropped)
        u = parse_url(url.to_s)
        u && %w[http: https:].include?(u[:protocol]) ? u[:origin] : nil
      end

      # Trace-wrap layer: prepended so the canonical method bodies above
      # stay un-instrumented and a no-trace caller pays only the
      # `record_action` early-exit. `super` forwards to the real impl
      # within the `record_action` block, which handles begin/finish
      # step bookkeeping + on-failure DOM snapshot.
      module RecordedActions
        def visit(url, **)
          driver_action(:visit, "visit #{url}") { super }
        end
        def refresh(**)
          driver_action(:refresh, 'refresh') { super }
        end
        def go_back
          driver_action(:go_back, 'go_back') { super }
        end
        def go_forward
          driver_action(:go_forward, 'go_forward') { super }
        end
        def click(handle, keys = [], **opts)
          driver_action(:click, -> { "click #{describe_node_handle(handle)}" }) { super }
        end
        def set_value_with_events(handle, value)
          driver_action(:set, -> { "set #{describe_node_handle(handle)} = #{value.inspect[0, 80]}" }) { super }
        end
        def send_keys(handle, keys)
          driver_action(:send_keys, -> { "send_keys #{describe_node_handle(handle.zero? ? dom_call('activeElement').to_i : handle)} #{keys.inspect[0, 80]}" }) { super }
        end
        def select_option(handle)
          driver_action(:select, -> { "select #{describe_node_handle(handle)}" }) { super }
        end
        def unselect_option(handle)
          driver_action(:unselect, -> { "unselect #{describe_node_handle(handle)}" }) { super }
        end
        def submit_form(handle)
          driver_action(:submit, -> { "submit #{describe_node_handle(handle)}" }) { super }
        end

        # A driver's action recorded, and the navigations the documents it loaded planned as they loaded taken as it
        # ends (`take_load_navigations`) — and what it asked of the session's other windows, the navigation of a pop-up
        # it opened among it, taken by their event loops then (`deliver_asked_tasks`): a `window_opened_by` block's
        # window is at the document it was opened for as the block returns, as it was when its load ran within the
        # action — after the tasks of this window's already due (`flush_page_init`), which a browser runs before a
        # network fetch of that document answers: a handler's `setTimeout(() => w.onload = f, 0)` after its `open()`.
        private def driver_action(kind, description)
          result = record_action(kind, description) { yield }
          take_load_navigations
          if Native.window_tasks_pending
            flush_page_init
            deliver_asked_tasks
          end
          result
        end
      end
      prepend RecordedActions
    end
  end
end
