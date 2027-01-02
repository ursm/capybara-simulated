# frozen_string_literal: true

require 'capybara/driver/base'
require 'capybara/server/animation_disabler'
require 'weakref'
require_relative 'browser'
require_relative 'realm_window'
require_relative 'node'
require_relative 'env'

module Capybara
  module Simulated
    # A test's `sleep(n)` is time its page lives through, as a browser's
    # does: it forwards to the driver, so any `setTimeout(n')` callbacks
    # the test is waiting on fire. The JS clock is otherwise
    # wall-clock-independent for determinism; this is the bridge that
    # lets a test pace itself via `sleep`, whatever the length — a helper's
    # `sleep(0.05)` between two looks is 50 ms of the page's.
    #
    # Capybara's own sleep between two tries of a matcher
    # (its session's `default_retry_interval`) is not that: the page gets the
    # step its failed try owed it (`Driver#retry_slept`) — a sleep of that
    # length right after the matcher asked whether to try again
    # (`Driver#wait?`), and no other.
    module SleepHook
      def sleep(seconds = nil)
        return super if seconds.nil?

        n = super
        SleepHook.slept(seconds)
        n
      end

      # What `seconds` slept on this thread is: a server's time, or a test's pacing. Called by a sleep once it is over, and
      # by a server that models one without running it (the WPT harness's handlers' `time.sleep`, its `trickle` pipe).
      def self.slept(seconds)
        # (…inside a fetch whose server's time is counted, whatever its length — a script's, which lands that far after it
        # began by, an XMLHttpRequest's, a frame navigation's: Browser#script_fetch_start, #server_timed)
        if (slept = Thread.current.thread_variable_get(:csim_server_slept))
          slept[:slept] += (seconds.to_f * 1000).round(3)
          return
        end
        # Broadcast to every Driver constructed on the current thread. Background threads (`MessageBus::TimerThread`, etc.)
        # sleep too, but their Drivers — if any — were registered under a different thread, so they skip; the filter is
        # load-bearing because rusty_racer VMs aren't thread-safe. An idle Driver's clock moves all the same — the time
        # slept passes for its page's `Date` — a step with nothing due, so the broadcast is cheap.
        # (…the app's own, called on this thread in the middle of a fetch of that driver's, whatever its length — the server's
        # time, which a counted fetch counts the same: Browser#server_slept_ms; to another session's, and a
        # test's own, any time passing)
        # (…to the microsecond, as the count is: `sleep(0.03)` is 30 ms on both)
        # (…and a matcher's retry interval the step its failed try owed its page: Driver#retry_slept)
        ms = (seconds.to_f * 1000).round(3)
        if ms.positive?
          Capybara::Simulated::Driver.each_live_on_thread(Thread.current) {|d|
            if Capybara::Simulated::Browser.in_app_call?(d)
              d.browser.server_slept_ms(ms)
            elsif !d.retry_slept(seconds == d.retry_interval)
              d.browser.slept_ms(ms)
            end
          }
        end
        nil
      end
    end
    Kernel.prepend(SleepHook)

    class Driver < Capybara::Driver::Base
      attr_reader :app, :owner_thread

      @@live_lock = Mutex.new
      @@live      = []  # [WeakRef<Driver>] — dead refs filtered on read.

      # Every driver still live at exit is disposed — its windows', workers' and sockets' threads stopped the way a
      # dropped session's are — before V8Runtime's sweep disposes the isolates (this hook, registered after that one,
      # runs first). A worker's isolate disposed from the main thread while its own thread still waits on its inbox
      # hung the process's exit.
      at_exit do
        drivers = @@live_lock.synchronize { @@live.filter_map {|ref| ref.__getobj__ rescue nil } }
        drivers.each {|d| d.dispose rescue nil }
      end

      def self.live
        @@live_lock.synchronize {
          @@live.select!(&:weakref_alive?)
          @@live.filter_map {|ref| ref.__getobj__ rescue nil }
        }
      end
      private_class_method :live

      def self.each_live_on_thread(thread)
        drivers = live
        # A DISPOSED driver is not live: its runtime context is gone, so calling into it raises
        # (`undefined method 'call' for nil` out of `run_loop_step`). `dispose` deregisters, but the
        # predicate is the belt — a WeakRef stays in the list until GC actually collects.
        drivers.each {|d| yield d if d.owner_thread == thread && !d.disposed? }
      end

      # `viewport: [w, h]` and `user_agent:` (typically supplied via
      # `Capybara.register_driver`) force the JS-side
      # `innerWidth`/`innerHeight` and `navigator.userAgent` (plus
      # `HTTP_USER_AGENT` on Rack requests) before the first navigate,
      # so `matchMedia` / mobile-breakpoint branches and server-side
      # UA-based mobile detection both resolve before any document
      # loads. The Browser tracks both as "defaults" so `reset!`
      # (per-test teardown) restores them between specs. `touch: true` is a
      # session whose pointer is a touchscreen, as Playwright's `hasTouch`
      # emulates a phone's: `(pointer: coarse)` and nothing hovers, in the
      # page's CSS and its `matchMedia` alike.
      # `external_network: true` lets a request of a host the app does not serve
      # — any kind: a page, a frame, a subresource, a worker's, a WebSocket —
      # go to the network; by default it is a network error (Browser#dispatched).
      # An Array of `host` / `host:port` lets those alone (a local streaming
      # server: `['localhost:4020']`).
      # `autoplay: true` lets a media element play with no user having interacted with the page, audible or not — as
      # Chrome's `--autoplay-policy=no-user-gesture-required` and Firefox's `media.autoplay.default` 0 do, which the
      # web-platform-tests' runner sets; by default an audible one's play() is rejected (media.rs `allowed_to_play`).
      # `popup_blocking: true` turns the pop-up blocker on, as the browsers a user runs have it: a `window.open`, a
      # `target=_blank` link's `click()` or such a form's `submit()` made with no transient activation opens nothing
      # (navigables.rs `popup_allowed`). Off by default, as a test driver's browser is — Chrome's
      # `--disable-popup-blocking` and Firefox's `dom.disable_open_during_load` false, which Selenium, Playwright, Cuprite
      # and the web-platform-tests' runner all set.
      def initialize(app, viewport: nil, user_agent: nil, touch: false, external_network: false, autoplay: false, popup_blocking: false)
        # `Capybara.disable_animation` is delivered to the real drivers by a SERVER
        # middleware (session.rb adds AnimationDisabler to the Puma stack), which
        # injects `animation-duration: 0s !important` CSS into every HTML response.
        # This driver calls the Rack app in-process and never builds that server, so
        # the same wrap happens here — an app suite that turns animations off
        # (Discourse's rails_helper) must see the same 0s durations a real browser
        # run sees, or every `await`-on-animation close path (FloatKit's menu) parks
        # on a full-length animation-fallback timer no user action waits for.
        @app             = Capybara.disable_animation ? Capybara::Server::AnimationDisabler.new(app) : app
        # Capture the universal-server flag ONCE, at session construction — the WPT
        # runner sets CSIM_LOCAL_ALL_HOSTS only while building the session, then
        # restores it. Every window (incl. aux windows opened later) inherits this so
        # another host's request is served by the app consistently across the whole session.
        @all_hosts_local = Simulated.env_flag?('CSIM_LOCAL_ALL_HOSTS')
        # …and the session's device, every window's: its viewport, its user agent and whether its pointer is a
        # touchscreen.
        @viewport        = viewport
        @user_agent      = user_agent
        @touch           = touch
        @autoplay        = autoplay
        @popup_blocking  = popup_blocking
        # …and whether its requests may go to hosts the app does not serve (Browser#dispatched).
        @external_network = external_network
        # …and how many windows it has opened, each one's handle its number: no handle names two windows, a browser
        # launched after a `quit` counting on.
        @next_window_seq = 0
        # …and what the app raised under its requests, from any thread (`app_raised`).
        @app_errors_lock = Mutex.new
        launch
      end

      # The session's browser, launched: its profile — cookies, caches, storage, service workers — empty, and its one
      # window, whose isolate is built as its first page is (V8Runtime#ctx). A driver's first, and the one a driver
      # whose browser closed is asked for next (`browser`).
      private def launch
        # The thread its isolates are built on and stepped from (`each_live_on_thread`) — the one that launches it.
        @owner_thread    = Thread.current
        # The modal handlers of the `accept_*` / `dismiss_*` blocks open, the innermost last, each with the window it is for
        # — the current one as its block opened, by its traversable's number — the session's: whichever Browser hosts the
        # window that raises the dialog (Browser#handle_modal, `take_modal_handler`).
        @modal_handlers  = []
        # Cookies + localStorage are origin-shared across windows
        # (real browser semantics), so we own the jars at the Driver
        # level and inject them into every per-window Browser. Each
        # Browser still has its own sessionStorage + DOM + JS VM.
        # Cookies: the session's cookie store in the engine (cookie_jar.rs), every window's.
        @cookie_jar      = Native.cookie_jar_new
        # The HTTP cache: the session's — a browser profile's — every window's and worker's, kept across `reset!`
        # but for its pages (`clear_http_cache`), never another session's: a second session, of this app or another one,
        # starts with its own.
        @http_cache      = Native::HttpCache.new
        # HTTP authentication: the session's entries in the engine (http_auth.rs), every window's.
        @auth_cache      = Native.http_auth_new
        # localStorage: the session's storage shed in the engine (storage_areas.rs), an area per origin, every window's.
        @local_storage   = Native.storage_partition_new
        # …and IndexedDB, Cache Storage and the system clipboard, the session's partition of the engine's registries,
        # which a service worker and every same-origin window share — and every window and frame and the next visit the
        # clipboard (idb_databases.rs, cache_storage.rs, system_clipboard.rs).
        @session_partition = Native.session_partition_new
        # …and its service workers: their registrations, jobs and clients, each of a storage key, in the engine's
        # registry (sw_registry.rs), every window's — and the workers themselves, which one window's Browser hosts
        # (`sw_host`).
        @sw_partition      = Native.sw_partition_new
        # …and how many windows it has made: each mints its contexts' ids in a space of its own (worker_host.rs `client_id`),
        # and is known by its number (Browser#window_number: what the engine's registries keep a realm of it by), each
        # window's Browser by its number as long as it is open (`browser_of_window`), and the number of the one with the
        # system focus (`sw_window_activated`).
        @client_spaces        = 0
        @windows_by_number    = {}
        @active_window_number = 0
        @browser         = build_window_browser
        @browser.window_handle = PRIMARY_HANDLE
        # The session's other windows, `{handle:, window:}` each: a window a Browser of its own hosts — its own isolate, a
        # browsing context group of its own (a `noopener` pop-up, the driver's `open_new_window`) — or a pop-up of a
        # Browser's browsing context group, a realm of its isolate (RealmWindow), addressed in its host.
        @aux_windows     = []
        # (…the handles of the windows `window.open` made in an isolate, by its Browser and their keys, gone ones' too: what a
        # script's answer names one by)
        @realm_windows   = {}
        # Browsers whose own window closed while windows `window.open` made in their isolates are open still: those
        # windows' hosts, stepped with them, retired with the last (`reap_closed_windows`).
        @hosts           = []
        @active_handle   = nil
        @reaped_gens     = nil
        @disposed        = false
        @@live_lock.synchronize { @@live << WeakRef.new(self) }
      end

      private def build_window_browser
        Browser.new(@app,
                    driver:          self,
                    cookie_jar:      @cookie_jar,
                    auth_cache:      @auth_cache,
                    local_storage:   @local_storage,
                    session_partition: @session_partition,
                    sw_partition:    @sw_partition,
                    all_hosts_local: @all_hosts_local,
                    external_network: @external_network,
                    http_cache:      @http_cache,
                    client_space:    (@client_spaces += 1) == 1 ? '' : "w#{@client_spaces}-",
                    window_number:   @client_spaces - 1).tap do |b|
          @windows_by_number[b.window_number] = b
          b.touch_input        = @touch
          b.autoplay           = @autoplay
          b.popup_blocking     = @popup_blocking
          b.default_viewport   = @viewport   if @viewport
          b.default_user_agent = @user_agent if @user_agent
        end
      end

      # Per-test trace recording. Mirrors capybara-playwright-driver's
      # `start_tracing` / `stop_tracing` shape so suites can swap
      # drivers without rewriting hooks.
      def start_tracing(**metadata) = browser.start_trace(metadata)

      def stop_tracing(path: nil)
        active = current_trace&.resolve! or return nil
        result = path ? browser.finish_trace_to(path, active) : active
        browser.clear_trace!
        result
      end

      # The ACTIVE window's page, painted for the trace's final state (`TracePersistence`) —
      # `current_browser`, like every other user-facing read here, not the primary `browser`: a
      # test that ended inside `switch_to_window` would otherwise be handed a picture of the
      # window it was not looking at. (…the primary's where the active window closed: the test ended on none)
      def trace_screenshot = (active_browser || @browser).trace_screenshot

      # (…none of a closed browser's: asked of every live driver as each test ends, which launches none to answer)
      def tracing?      = !current_trace.nil?
      def current_trace = (@browser.trace || @browser.pending_trace unless @disposed)

      # The session's primary window's Browser — launched anew where the last one closed (`quit`, `dispose`), as
      # Selenium's and Cuprite's drivers launch theirs when next asked for one: a closed browser stays closed, no window,
      # isolate or clock of its own, until a command needs one — every one that addresses a page or a window (`browser`,
      # `current_browser`, `window_browser!`, `window_handles`, `open_new_window`, `run_event_loop_frame`), none that only
      # ends something (`reset!`, a switch back to the top frame, `close_window`) or asks what a closed browser answers
      # as well (`tracing?`, `trace_screenshot`). The steps a Browser asks of its driver (`window_browsers`, `window_browser`,
      # `sw_host`, `window_gone`) launch none: they run as it closes.
      def browser
        relaunch_closed
        @browser
      end
      private def relaunch_closed = (launch if @disposed)

      # Active window's Browser. Primary by default; switches when the
      # test calls `switch_to_window(aux_handle)`. Every DOM / URL /
      # JS-touching driver method routes through here so per-window
      # state (DOM, sessionStorage, history) stays window-scoped.
      # The active window closed — by Capybara's `Window#close`, or its own script's `close()` — every command is
      # `no_such_window_error` until another window is switched to (Capybara::Window#close), as WebDriver's "no such
      # window": none falls back to the primary, nor reaches the unloaded document.
      def current_browser
        relaunch_closed
        reap_changed_windows
        active_browser or raise Capybara::WindowError, "Window #{@active_handle} is closed; switch to another window"
      end
      # The windows whose close ran let go of as the next command begins (`reap_closed_windows`) — a pop-up its script
      # closed holding its realms, megabytes a page, no longer than that — where a window of the session changed since
      # the last time (a host's window generation, Browser#window_realm_gen): a session of one window pays nothing.
      private def reap_changed_windows
        return if @aux_windows.empty?

        gens = window_browsers.map {|b| [b.object_id, b.window_realm_gen] }
        return if gens == @reaped_gens

        reap_closed_windows
        @reaped_gens = window_browsers.map {|b| [b.object_id, b.window_realm_gen] }
      end
      # …nil for one closed: its close run (Browser#discard_due?), or discarded.
      private def active_browser
        return @browser unless @active_handle

        window = @aux_windows.find {|w| w[:handle] == @active_handle }&.fetch(:window) or return
        settle_close(window)
        window unless window.discard_due?
      end
      # A window `window.open` made in a Browser's isolate whose script asked to close it, its close a task of its host's
      # event loop due now: run, as the driver is between calls (Browser#run_due_tasks) — as a Browser's own page's close
      # is taken as the action that asked for it ends (Browser#take_window_tasks).
      private def settle_close(window)
        window.host.run_due_tasks if window.is_a?(RealmWindow) && window.closing? && !window.discard_due?
      end

      def needs_server?       = false
      def javascript_enabled? = true

      # What the app raised under any request, as a browser run's server has it (Capybara::Server::Middleware), from any
      # thread — a service worker's fetch is its worker's — for the session to raise the first of what its `server_errors`
      # names at its next `raise_server_error!` (capybara/simulated.rb): the first of each class, in order, so that a page
      # raising in a loop with no navigation holds no more than that.
      # (…under a lock: a request's thread may raise as the test's takes them)
      def app_raised(error)
        @app_errors_lock.synchronize { (@app_errors ||= {})[error.class] ||= error }
      end

      def take_app_errors
        @app_errors_lock.synchronize do
          errors = @app_errors
          @app_errors = nil
          errors
        end
      end

      # Playwright-driver compatibility: a suite written for capybara-playwright-driver reaches the browser through
      # `page.driver.with_playwright_page { |pw_page| … }` — Discourse's system specs on every example (a console logger, a
      # CDP timezone override, a fixed clock), Mastodon's to listen to the console. Yields a `FakePlaywrightPage`: the part
      # of Playwright's Page this engine models, by name — what it can do, done (`evaluate`, `locator`, the page's events,
      # its clock's start, the viewport, a screenshot, a download), and what a suite only arms and that has nothing to act
      # on here, taken and ignored, each named below. Anything else raises Capybara::NotSupportedByDriverError, so a test
      # never goes on believing an action ran that did not.
      def with_playwright_page
        yield FakePlaywrightPage.new(self, current_browser) if block_given?
      end

      # What a browser's automation grants a page, here the session's: `clipboard-read` and `clipboard-write`, without which
      # a script reads no clipboard and writes it only with a user activation, as in a browser.
      #
      #   page.driver.grant_permissions('clipboard-read', 'clipboard-write')
      def grant_permissions(*names)
        names.flatten.each {|name| current_browser.set_permission(name.to_s, 'granted') }
      end

      # …and back to what the browser gives a page itself.
      def clear_permissions
        current_browser.clear_permissions
      end

      class FakePlaywrightPage
        def initialize(driver, browser)
          @driver  = driver
          @browser = browser
        end

        # (…`pw_page.context`, a Playwright test's way to the browser: its permissions and cookies the session's, a CDP
        # session to say what our engine has no use for — and nothing else, which raises)
        FakeContext = Struct.new(:browser) do
          def grant_permissions(names, **) = Array(names).each {|name| browser.set_permission(name.to_s, 'granted') }
          def clear_permissions = browser.clear_permissions
          def add_cookies(cookies) = browser.add_cookies(cookies)
          def cookies(urls = nil) = browser.cookies(urls)
          def new_cdp_session(*) = FakeCdpSession.new
        end
        # (…a CDP session's messages — a timezone override, a debugger — taken and answered with nothing)
        class FakeCdpSession
          def send_message(*, **) = {}
          def detach = nil
        end
        # (…`pw_page.clock`, Playwright's fake timers, as far as a page's clock here can be set: the time the documents
        # loaded from now on begin their `Date` at, which goes on as their clock runs (Browser#install_page_clock). So
        # `set_fixed_time` and `set_system_time` set where it starts, as `install` does, and do not freeze it; what drives
        # the clock by hand — `fast_forward`, `run_for`, `pause_at` — raises, the page's clock the driver's own.)
        FakeClock = Struct.new(:browser) do
          def install(time: nil)
            browser.install_page_clock(time) if time
            nil
          end
          def set_fixed_time(time)  = install(time: time)
          def set_system_time(time) = install(time: time)

          def method_missing(name, *)
            raise Capybara::NotSupportedByDriverError,
                  "capybara-simulated does not model Playwright's Clock##{name} (with_playwright_page)"
          end
          def respond_to_missing?(*) = false
        end
        # (…what the page's events hand a listener (`on`): a console line, an uncaught error, a dialog — whose `accept` and
        # `dismiss` answer it as `alert` / `confirm` / `prompt` / `beforeunload` would be)
        FakeConsoleMessage = Struct.new(:type, :text)
        FakePageError      = Struct.new(:name, :message, :stack)
        FakeDialog         = Struct.new(:type, :message, :default_value, :answer) do
          def accept(prompt_text = nil)
            answer.call(type == 'prompt' ? (prompt_text || default_value).to_s : (type == 'alert' ? nil : true))
          end
          def dismiss = answer.call(type == 'confirm' || type == 'beforeunload' ? false : nil)
        end
        # (…the console's levels by Playwright's name for each, where it has another)
        CONSOLE_TYPES = {'warn' => 'warning', 'group' => 'startGroup', 'groupCollapsed' => 'startGroupCollapsed'}.freeze
        # (…`expect_download`'s answer: the file the download was saved to, under `downloads_directory`)
        FakeDownload = Struct.new(:url, :path) do
          def suggested_filename = File.basename(path)
          def save_as(to) = FileUtils.cp(path, to)
          def failure = nil
        end

        def context = FakeContext.new(@browser)
        def clock   = FakeClock.new(@browser)
        def url     = @browser.current_url

        # `pw_page.on(event, handler)`, for the page's events this engine has: 'console', 'pageerror' and 'dialog', each
        # until the session's reset (Browser#listen_page_event). A dialog a listener neither accepts nor dismisses takes
        # the default answer, where Playwright's would wait for one.
        def on(event, handler = nil, &block)
          handler ||= block
          listener =
            case event.to_s
            when 'console'   then ->(level, text) { handler.call(FakeConsoleMessage.new(CONSOLE_TYPES.fetch(level, level), text)) }
            when 'pageerror' then ->(name, message, stack) { handler.call(FakePageError.new(name, message, stack)) }
            when 'dialog'    then ->(*dialog) { handler.call(FakeDialog.new(*dialog)) }
            else raise Capybara::NotSupportedByDriverError, "capybara-simulated has no Playwright page event #{event.to_s.inspect}"
            end
          @browser.listen_page_event(event.to_s, listener)
          nil
        end

        # Playwright's `page.evaluate(expression, arg:)`: the expression's value — called, with `arg`, where it is a
        # function, as Playwright decides by the value — awaited where it is a promise, its elements as nodes.
        def evaluate(expression, arg: nil) = settled(<<~JS, expression.to_s, arg)
          const v = arguments[0];
          return typeof v === 'function' ? v(arguments[1]) : v;
        JS
        # …and `page.eval_on_selector(selector, expression, arg:)`: the function called with the selector's first match.
        def eval_on_selector(selector, expression, arg: nil, **)
          element = @driver.find_css(selector.to_s).first
          raise Capybara::ElementNotFound, "eval_on_selector: no element matches #{selector.inspect}" unless element

          settled(<<~JS, expression.to_s, element, arg)
            return arguments[0](arguments[1], arguments[2]);
          JS
        end
        # `pw_page.locator(selector)` returns a Locator that proxies
        # click / fill / count / etc. through Capybara's current
        # session. Discourse's SelectKit / system_helpers `locator`
        # method drives the suspend / silence / penalize / dropdown
        # chains via `pw_page.locator(...).click` — without a real
        # locator the click is a no-op and the modal never advances.
        def locator(selector) = FakePlaywrightLocator.new(selector)

        def viewport_size = {width: @browser.viewport_width, height: @browser.viewport_height}
        def set_viewport_size(width:, height:)
          @browser.set_viewport(width, height)
          nil
        end
        def screenshot(path: nil, full_page: false, **)
          data = @browser.screenshot_png(full: full_page)
          raise Capybara::Simulated::ScreenshotFailed, 'screenshot: the page painted nothing' if data.nil?

          File.binwrite(path, data) if path
          data
        end
        def add_style_tag(content:)
          @browser.execute_script(<<~JS, [content])
            const style = document.createElement('style');
            style.textContent = arguments[0];
            document.head.append(style);
          JS
          nil
        end
        # (…a wait for a time: a test's sleep, which the page's clock lives through — `SleepHook`)
        def wait_for_timeout(ms)
          sleep(ms / 1000.0)
          nil
        end

        # `pw_page.expect_download { … }`: the download the block's action began, once it is saved — or
        # Capybara::ExpectationNotMet where none is, by `timeout` (ms; Capybara's wait time by default).
        def expect_download(timeout: nil, **)
          seen = @browser.saved_downloads.size
          yield if block_given?
          deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + (timeout ? timeout / 1000.0 : Capybara.default_max_wait_time)
          until (download = @browser.saved_downloads[seen])
            raise Capybara::ExpectationNotMet, 'expect_download: no download began' if Process.clock_gettime(Process::CLOCK_MONOTONIC) >= deadline

            Simulated.pause 0.01
            @browser.tick_real_time
          end
          FakeDownload.new(*download)
        end

        # What a suite arms that has nothing to act on here, taken and ignored: a media emulation and a route, which no
        # request of the page's passes through, and a wait for a load state, which every command already settles.
        def emulate_media(**) = nil
        def route(*) = nil
        def wait_for_load_state(**) = nil

        # Anything else of Playwright's Page — the mouse, the touchscreen, the keyboard, a selector's wait — is not
        # modelled: raised, rather than answered with a stand-in a test would take for the action done.
        def method_missing(name, *)
          raise Capybara::NotSupportedByDriverError,
                "capybara-simulated does not model Playwright's Page##{name} (with_playwright_page)"
        end
        def respond_to_missing?(*) = false

        # (…`body` run with `expression` evaluated, once — as a parenthesised expression where it compiles as one, so that a
        # function's text is a function, else as a script — and the rest of `args` after it, its answer awaited, a
        # rejection raised as a throw is)
        private def settled(body, expression, *args)
          @driver.evaluate_script(<<~JS, expression, *args)
            (() => {
              const args = Array.prototype.slice.call(arguments), wrapped = '(' + args[0] + '\\n)';
              let expression = true;
              try { new Function('return ' + wrapped); } catch (e) { expression = false; }
              args[0] = (0, eval)(expression ? wrapped : args[0]);
              return (function () { #{body} }).apply(null, args);
            })()
          JS
        end
      end

      # A Playwright Locator: `first` and `all` pick the selector's matches by their place among the matches (`@index`),
      # as `nth(i)` does — not by their place among their siblings, which `:nth-of-type` would.
      class FakePlaywrightLocator
        def initialize(selector, scope = nil, index = nil)
          @selector = selector
          @scope    = scope
          @index    = index
        end
        def locator(child)    = FakePlaywrightLocator.new(child, self)
        def click             = node.click
        def fill(value)       = node.set(value)
        def click_via_js      = node.click
        def count             = @index ? (nodes.size > @index ? 1 : 0) : nodes.size
        def first             = FakePlaywrightLocator.new(@selector, @scope, 0)
        def text_content      = node.text
        def inner_text        = node.text
        def visible?          = node.visible?
        def hover             = node.hover
        def press(key)        = node.send_keys(key)
        def get_attribute(name) = node[name]
        def all               = Array.new(nodes.size) {|i| FakePlaywrightLocator.new(@selector, @scope, i) }
        private
        def session = Capybara.current_session
        def context = @scope ? @scope.send(:node) : session
        def node    = @index ? context.all(:css, @selector, minimum: @index + 1)[@index] : context.find(:css, @selector)
        def nodes   = context.all(:css, @selector)
      end
      # Whether a matcher whose try failed tries again: while the page has work
      # under way that could change the answer — with nothing left to run,
      # polling changes nothing, so it fails fast via the `wait? = false`
      # synchronize path — the sleep before the next try owing the page the
      # time it stands for (`Browser#retry_wait?`, `#retry_slept`).
      # (…asked in the rescue of the try's error, which says what may have kept the element from coming: `HeldBackNote`)
      def wait?
        note_held_back_submission $! if $!.is_a?(Capybara::ElementNotFound) && !$!.is_a?(Capybara::Ambiguous)
        retry_asked(current_browser, :retry_wait?)
      end
      # A line more in the message of a failed find, or of a matcher's expectation, right after a click or a key whose form a
      # browser does not submit, a control of it being invalid: the error Capybara raises, itself.
      module HeldBackNote
        attr_writer :held_back
        def to_s = "#{super}\n#{@held_back}"
      end
      private def note_held_back_submission(error)
        line = current_browser.held_back_submission(error) or return
        error.extend(HeldBackNote).held_back = line unless error.is_a?(HeldBackNote)
      end
      # …and whether a modal not raised yet still may be (`Browser#modal_wait?`), the sleep before the next look owing the
      # page as a matcher's does.
      private def modal_wait? = retry_asked(current_browser, :modal_wait?)
      # (…the window asked, whose page the sleep to come may owe)
      private def retry_asked(window, question)
        @retry_asked_of = window
        window.public_send(question)
      end
      # What Capybara sleeps between two tries of a matcher: its session's `default_retry_interval`, or the 10 ms a
      # Capybara older than the option (3.40) sleeps.
      def retry_interval
        options = session_options
        options.respond_to?(:default_retry_interval) ? options.default_retry_interval : 0.01
      end
      # A sleep on this driver's thread over, `matcher` one of a retry interval's length: whether it was a matcher's —
      # of the window asked last, if it is open still — which got its page what the matcher owed it.
      def retry_slept(matcher)
        window, @retry_asked_of = @retry_asked_of, nil
        window && window_browsers.include?(host_of(window)) ? window.retry_slept(matcher) : false
      end

      # Run one real-cadence event-loop frame and return the loop's observable
      # state. Drives "advance the page one frame" without the full poll tick
      # `evaluate_script` would incur per read; the wpt_runner uses it to drain a
      # page to completion at browser cadence.
      #
      # EVERY live window steps, not just the active one — the primary too while a
      # pop-up is the active window: an auxiliary window is a separate VM, but the
      # cross-context orchestration the dispatcher framework builds on (a popup running
      # an executor that polls a shared queue while the opener waits) needs those
      # background windows to make progress autonomously. The active window's state
      # leads; each other window folds its progress / raf / async / nearest-timer in so
      # the caller keeps pumping while any window works. The windows a `close()` closed
      # are discarded after (`reap_closed_windows`), none of theirs on the stack.
      def run_event_loop_frame(frame_ms)
        relaunch_closed
        reap_closed_windows
        # (…the primary's where the active window closed: no command of the test's, which alone are refused then)
        current = host_of(active_browser || @browser)
        state = current.run_event_loop_frame(frame_ms)
        # Iterate a SNAPSHOT: a window's drain can open or close windows mid-loop (a
        # popup spawning another). Re-check each window is still open before stepping
        # it, and isolate a per-window failure so one dead/half-torn-down VM can't abort
        # the whole frame pump.
        window_browsers.each do |b|
          next if b.equal?(current) || !window_browsers.include?(b)

          begin
            state = merge_frame_state(state, b.run_event_loop_frame(frame_ms))
          rescue StandardError
            next
          end
        end
        reap_closed_windows
        state
      end

      # Worker cross-thread work in flight in ANY window — the same aggregate scope
      # as run_event_loop_frame's merged `async` (which folds every window in), so a
      # caller distinguishing "waiting on a worker thread" from other async channels
      # (the wpt_runner's clock-hold) sees a popup-hosted worker/SW round trip too,
      # not just the active window's.
      def worker_drive_pending? = window_browsers.any?(&:worker_drive_pending?)
      # …and that work under way on a worker's thread, in any window (`Browser#worker_drive_under_way?`).
      def worker_drive_under_way? = window_browsers.any?(&:worker_drive_under_way?)

      # Fold an aux window's frame state into the running aggregate: any window that
      # progressed / has a queued rAF / has an async channel in flight keeps the
      # whole loop live, and `next_timer` becomes the nearest pending timer across
      # all windows (-1 only when every window is timer-idle).
      private def merge_frame_state(a, b)
        an = a['next_timer'].to_f
        bn = b['next_timer'].to_f
        merged =
          if an.negative? then bn
          elsif bn.negative? then an
          else [an, bn].min
          end
        {
          'raf'        => a['raf'] || b['raf'],
          'async'      => a['async'] || b['async'],
          'next_timer' => merged,
          'progressed' => a['progressed'] || b['progressed']
        }
      end

      # Clock-free read of a JS expression in the active browsing context (no
      # virtual-time advance, unlike evaluate_script) — for polling page state
      # between event-loop frames without perturbing the clock.
      def peek_script(expr) = current_browser.peek_script(expr)

      def visit(path)          = current_browser.visit(path)
      def refresh              = current_browser.refresh
      # (…a closed browser has nothing to reset — Capybara resets a session whose suite quit its driver all the same — and
      # is launched for no reset, as Selenium's driver starts none for one)
      def reset!
        return if @disposed

        reset_windows!
        @browser.reset!
        settle_system_focus
      ensure
        # (…what a request of the last test's still under way stores is of before it too: `rack_fetch`)
        @http_cache.session_reset
      end

      # Start the next fetches from a cold HTTP cache: the session's RFC 9111 store behind `rack_fetch`, with what it keeps
      # of its responses (http_cache.rs: script / stylesheet source, @font-face files), and the source maps. `reset!`
      # keeps the cache, as Chrome's and Firefox's profiles keep theirs across Capybara's reset — what a response's own
      # Cache-Control / Expires / validators allow is reused, but for a page, which is asked of the app again
      # (http_cache.rs `lookup_page`; of the pages and JSON asked for again at each use it keeps 16 MB) — so a test whose
      # app serves NEW bytes at a URL it said would stay fresh (Discourse's colour-palette stylesheet, `immutable` and
      # digested from a DB row's id + version, both reused across rolled-back examples) asks for the cold cache a fresh
      # Playwright / Cuprite context starts with. Content-addressed caches (bytecode, parsed sheets, decoded images, font
      # files) stay, each to its own limit: they can't go stale.
      # Documents already loaded keep their in-memory subresources, as a browser's per-document memory cache does — the
      # next fetch is what hits the network.
      def clear_http_cache
        @http_cache.clear
        StackResolver.clear
        nil
      end

      # Every live session's (`Capybara::Simulated.clear_http_cache`).
      def self.clear_http_caches
        live.each(&:clear_http_cache)
        StackResolver.clear
        nil
      end

      # Join every window's background app-request threads (async <img> loads,
      # keepalive fetches) without resetting anything else. The test harness calls
      # this ahead of the app's own after-hooks: cleanup that bypasses
      # ActiveRecord's per-connection lock (Discourse's mini_sql `DB.exec`) must
      # not interleave with a still-running background request on the same raw
      # socket — `reset!`'s drain alone runs after those hooks.
      def drain_background_requests
        window_browsers.each {|b| b.drain_app_request_threads rescue nil }
      end

      # Wait — `timeout` seconds at most a window — until the app has got the reports its pages' Content Security Policies
      # have had sent so far (`report-uri`, `report-to`), which no find or visit waits for: what a test of the app's own
      # report controller asks before it looks at what that recorded.
      def await_reports(timeout: 5)
        window_browsers.each {|b| b.await_reports(timeout) }
        nil
      end

      # Dispose every auxiliary window and return focus to the primary — a fresh
      # browsing context has no sibling windows. Disposing each aux Browser tears
      # down its worker / SSE / websocket threads and its V8 isolate eagerly; left
      # alone they are reclaimed by nothing until the at_exit hook (the engine
      # roots every attached host fn — see V8Runtime's `@@live`), which on a
      # long-lived multi-file session (the WPT runner) means a slow — sometimes
      # minutes-long — process exit. Split
      # out of `reset!` so a caller can drop windows WITHOUT resetting the primary's
      # page state (the WPT runner rebuilds the primary itself, per file, via visit).
      # (…a window `window.open` made in a Browser's isolate, which outlives its page's navigations, let go of in its host)
      def reset_windows!
        @aux_windows.each do |w|
          window = w[:window]
          tearing_down { window.is_a?(Browser) ? window.dispose : window.discard! }
        end
        @aux_windows.clear
        @realm_windows.clear
        @hosts.each {|b| tearing_down { b.dispose } }
        @hosts.clear
        @active_handle = nil
        sw_window_activated
      end

      # Full teardown of the whole driver: aux windows AND the primary browser's
      # V8 isolate. `reset_windows!` deliberately keeps the primary alive (the
      # per-test reset path rebuilds only its page); this is for permanently
      # DROPPING a session. A caller that nils its session without this leaks the
      # primary isolate — with its heap, canvas pixel buffers, and worker threads —
      # until at_exit, no GC being able to reach it (V8Runtime's `@@live` explains
      # why: the engine roots the attached host fns). The WPT runner recycles
      # the cross-origin session per `.sub.`/`.https.` file, so that leak is ~one
      # isolate per cross-origin file (hundreds over the suite); disposing here
      # incrementally is what reset_windows! already does for aux windows.
      def dispose
        return if @disposed
        @disposed = true
        # Drop out of the live registry FIRST: everything below tears down the runtime this driver
        # would be asked to step if `each_live_on_thread` still yielded it.
        @@live_lock.synchronize {
          @@live.select!(&:weakref_alive?)
          @@live.reject! {|ref| (ref.__getobj__ rescue nil).equal?(self) }
        }
        # (…each step whatever the one before raised: each lets go of what no other does)
        tearing_down { reset_windows! }
        tearing_down { @browser.dispose }
        # …and the session's IndexedDB databases, caches and localStorage, its cookies and its HTTP authentication
        # entries, which outlive every window but not the session.
        tearing_down { Native.session_partition_clear(@session_partition) }
        tearing_down { Native.storage_clear(@local_storage) }
        tearing_down { Native.cookie_jar_clear(@cookie_jar) }
        tearing_down { Native.http_auth_clear(@auth_cache) }
      end
      # (…one step of a teardown, run whatever an earlier one raised: what it raised warned of, not raised — as
      # Browser#dispose's steps)
      private def tearing_down
        yield
      rescue StandardError => e
        warn "capybara-simulated: a session's teardown step failed: #{e.class}: #{e.message}"
      end

      # The browser closed — what Capybara's `Session#quit` asks of a driver that has one, and a suite's own
      # `page.driver.quit`: every window, worker and isolate of the session's, and its profile with them, as a real
      # driver's `quit` ends its browser's process. Capybara drops the driver it quit and builds the next; one a suite
      # keeps launches a browser anew as it is next asked for one (`browser`). Without it `Session#quit` dropped the
      # driver as it was: its isolate, heap and all, lived on beside the next one's until a collection happened to
      # reach it (an Avo helper quits between examples: five isolates at a time).
      alias quit dispose

      # Whether the session has a window besides the primary (Browser#background_windows) — the common session's none.
      # (…a Browser of its own: a window `window.open` made in this one's isolate is stepped with it)
      def several_windows? = !@hosts.empty? || @aux_windows.any? {|w| w[:window].is_a?(Browser) }

      # The session's windows' browsers — the primary's, then each auxiliary window's own, then the hosts of windows whose
      # own closed (`@hosts`) — the isolates whose event loops step every window (a window `window.open` made in one its
      # host's): none whose close ran, which waits only to be discarded (`reap_closed_windows`).
      def window_browsers = [@browser] + @aux_windows.filter_map {|w| w[:window] if w[:window].is_a?(Browser) && !w[:window].discard_due? } + @hosts
      # …the one whose event loop window `window` is stepped by: its own, or its host's.
      private def host_of(window) = window.is_a?(RealmWindow) ? window.host : window

      # Whether this driver's browser is closed. (A `reset!` between examples does NOT close it — that rebuilds the page
      # on a live runtime.)
      def disposed? = @disposed == true
      def go_back              = current_browser.go_back
      def go_forward           = current_browser.go_forward
      def current_url          = current_browser.current_url || ''
      def html                 = current_browser.html
      def title                = current_browser.title
      def status_code          = current_browser.status_code
      def response_headers     = current_browser.response_headers
      def header(name, value)  = current_browser.set_header(name, value)

      def find_xpath(query, **_) = nodes_of(current_browser.find_xpath(query))
      def find_css(query, **_)   = nodes_of(current_browser.find_css(query))

      # The nodes of a find's results — the driver's and a node's scoped one (`Node#find_css`), of `browser` — each looking
      # itself up for a few, made knowing whether it is alive for more, asked of `browser` for them all at once
      # (`Browser#alive_among`, `ALIVE_BATCH_MIN`).
      def nodes_of(handles, browser = current_browser)
        return handles.map { Node.new(self, _1, browser: browser) } if handles.size < Browser::ALIVE_BATCH_MIN

        alive = browser.alive_among(handles)
        i = -1
        handles.map { Node.new(self, _1, browser: browser, alive: alive[i += 1]) }
      end

      # Capybara `within_frame` / `switch_to_frame`. `frame` is the iframe
      # `Capybara::Node::Element` (its `.native` is our driver Node), or the
      # `:parent` / `:top` symbols. The block's finds + actions then route into
      # the frame's own V8 realm via the Browser's `@current_realm_id`.
      # (…`:top` and `:parent` of a closed browser's nothing to do: it has no frame entered, and Capybara's reset asks)
      def switch_to_frame(frame)
        return if @disposed && frame.is_a?(Symbol)

        target = frame.is_a?(Symbol) ? frame : frame.native.handle_id
        current_browser.switch_to_frame(target)
      end

      # Per-window Browser/VM. `open_aux_window` creates a fresh
      # Browser sharing the Driver's cookie + localStorage jars
      # (origin-shared in real browsers) and visits the target URL;
      # `switch_to_window` flips `@active_handle` so subsequent driver
      # ops route through `current_browser`. sessionStorage + DOM +
      # history + the JS VM stay per-window.
      PRIMARY_HANDLE = 'csim-window-0'
      # Whether `browser` hosts the session's primary window — the Capybara session's own, which every later command
      # addresses: no script closes it (Browser#script_close).
      def primary_window?(browser) = browser.equal?(@browser)
      def current_window_handle    = @active_handle || PRIMARY_HANDLE
      def window_handles
        relaunch_closed
        # (…a pop-up a navigation every window's documents left planned opens — `window_opened_by` polls here:
        # Browser#take_plans_left)
        window_browsers.each(&:take_plans_left)
        reap_closed_windows
        [PRIMARY_HANDLE] + @aux_windows.map {|w| w[:handle] }
      end

      # All window entries (primary + aux) as `{handle:, window:}`.
      # (…none whose close ran: no window of the session reaches it, its opener's `opener` of it none — Browser#close_steps)
      private def window_entries
        [{handle: PRIMARY_HANDLE, window: @browser}] + @aux_windows.reject {|w| w[:window].discard_due? }
      end
      # The Browser backing a handle, or nil if the window is closed/unknown.
      # (…a window `window.open` made in a Browser's isolate its RealmWindow)
      def window_browser(handle)
        window_entries.find {|w| w[:handle] == handle }&.fetch(:window)
      end

      # Same, but for the operations that ADDRESS a window rather than probe for one: a closed or
      # unknown handle is Capybara's `WindowError`, never a silent fall back to the current window.
      def window_browser!(handle)
        relaunch_closed
        window_browser(handle) or raise Capybara::WindowError, "Unknown window handle: #{handle}"
      end

      # Open a new top-level window. `target="_blank"` clicks, a name no window has, and `window.open` land here — the
      # engine has chosen no navigable of its browsing context group by that name already (navigables.rs `find_navigable`),
      # and says how the window is made (`made`, its `opener`, `name` and `sandbox`: navigables.rs `new_window`). With its opener
      # (a script's `window.open`, a hyperlink's or a form's whose noopener HTML "get an element's noopener" leaves unset —
      # `rel=opener`, a named target), a window of `source`'s browsing context group: a realm of its isolate
      # (`open_realm_window`), whatever its site — its opener reaching it through a WindowProxy gated by the
      # CrossOriginProperties as a frame's is, its storage partitioned by its own top-level site (realm_location.rs
      # `storage_key`). Without one, a browsing context group of its own: a Browser of its own, which no script of
      # another window reaches — sandboxed as the document that opened it is, where that one's sandbox propagates to the
      # windows it opens (HTML's popup sandboxing flag set, its every document's).
      # (…`realm` the realm of `source`'s whose document opened it, and `activated` whether that document's window had
      # transient activation as it chose the window, which the choice consumed: the source snapshot's of the window's
      # own navigation, and what gives the window the system focus — the driver's own window as a user's gesture's)
      # (…`by_script` whether web content made it — a script's `window.open`, a link's or a form's target — which a script
      # may close, not the driver's `open_new_window`: HTML "is created by web content", its traversable's)
      # (…`element_policy` the referrer policy the element that opened it sets — a link's `referrerpolicy`, `noreferrer`'s
      # `no-referrer` — '' for its document's own: the engine refers by that document under it, Browser#navigation_initiator)
      # (…`initiator` the realm of the document its navigation is by, `realm`'s, its opener's, but for a script of another's)
      def open_aux_window(url = nil, made:, source: nil, realm: nil, initiator: realm, activated: true, blob_snapshot: nil, post: nil, element_policy: '',
                          form_check: nil, by_script: true, planned: false)
        opener, name, sandbox = made.values_at('opener', 'name', 'sandbox')
        about_blank = url.to_s.empty? || Native.about_blank_url(url.to_s)
        # A window of its opener's browsing context group: a realm of the opener's isolate, its documents that isolate's —
        # its initial about:blank made with it (HTML "create a new auxiliary browsing context"), and the navigation it was
        # opened for, if any, its own: planned as a task of its event loop — a script's `open()` (`planned`, the script
        # that called it still on the stack) and a hyperlink followed alike (`open_realm_window`); a form's submission,
        # which opens it for none (Browser#open_form_window), planned there by the engine. None where the isolate made
        # no realm for it.
        if opener && source
          return open_realm_window(
            source,
            url.to_s,
            name:            name.to_s,
            opener_realm:   realm.to_i,
            initiator:      initiator.to_i,
            planned:        planned,
            element_policy: element_policy,
            activated:      activated
          )
        end
        @next_window_seq += 1
        handle = "csim-window-#{@next_window_seq}"
        aux = build_window_browser
        aux.window_handle = handle
        aux.window_name = name.to_s
        aux.traversable.by_web_content = by_script
        aux.traversable.popup_sandbox = sandbox.to_i
        @aux_windows << {handle: handle, window: aux}
        # (…another window of the session now, which may resolve the URLs the others made before it: their bytes entered in
        # the registry, for its workers' threads to read — Browser#partition_blob)
        window_browsers.each {|b| b.fill_blob_markers unless b.equal?(aux) }
        # Its initial about:blank, made with it (HTML "create a new top-level traversable"), firing no load — and the
        # navigation it was opened for, if any, planned: a task of the window's own that its event loop takes once this
        # one's script is done (Browser#take_window_tasks), its document parsed, its scripts run and its load fired there,
        # as any of its navigations' are (HTML "window open steps": "navigate" the new navigable) — a
        # `<form target=_blank method=post>`'s a POST carrying its form's document's origin, a blob: URL's the blob of the
        # click-time snapshot (a link's whose URL its page may revoke first) or of the source's store, the source's
        # document its initiator either way. (…an about:blank one's none: the initial document at its URL — HTML's "URL
        # and history update steps" in its place)
        aux.open_initial_document(about_blank && !url.to_s.empty? ? url.to_s : 'about:blank')
        # (…and the window manager's focus: the new window's where a user's gesture opened it, the other isolates' windows
        # losing it — else it stays where it was, the new window's documents without it; focus_update.rs `windowOpened`
        # decides it so for a window of the opener's isolate)
        if activated
          window_browsers.map {|b| host_of(b) }.uniq.each {|b| b.lose_system_focus unless b.equal?(aux) }
        else
          aux.lose_system_focus
        end
        unless about_blank
          aux.traversable.opening = true
          plan = {
            source:          source,
            initiator_realm: initiator,
            element_policy:  element_policy,
            form_check:      form_check,
            user_activated:  activated
          }
          if post
            post_window(aux, url, post, **plan)
          else
            blob = {bytes: blob_snapshot['bytes'], type: blob_snapshot['type'].to_s} if blob_snapshot.is_a?(Hash) && blob_snapshot['bytes']
            navigate_window(aux, url, blob: blob, **plan)
          end
        end
        handle
      end

      # A new window of `host`'s browsing context group, opened by the document of its realm `opener_realm`, in its
      # isolate: its initial about:blank of its creator's origin and base URL, named `name` — at `url` where that is
      # about:blank or none (Browser#initial_document_at), its initial about:blank still — or, opened for another, that
      # navigation, by the document of its realm `initiator`, its source snapshot's activation `activated`: planned for the
      # window, which its event loop takes as a task of its own
      # (Browser#consume_pending_window_nav) — HTML's window open steps and "follow the hyperlink" both "navigate" the
      # navigable they chose, the rest of which runs in parallel: what the opener queued before it comes first, a zero
      # timer its click handler set before the new document's script (Chrome 158 and Firefox 159: rvw `L01`, `L05`,
      # `K02`) — a `blob:` URL's of the blob its plan takes as it is made, the click's (blob_urls.rs `navigation_blob`), a
      # `javascript:` URL's run as the window's own task (location_navigation.rs `navigateFrom`) — under the referrer policy a
      # hyperlink set (`element_policy`), a script's `open()` its document's. Its handle returned, nil where the isolate
      # made no realm for it.
      private def open_realm_window(host, url, name:, opener_realm:, initiator:, planned:, element_policy:, activated:)
        realm = host.open_window_realm(name: name, opener_realm_id: opener_realm)
        return unless realm

        window = add_realm_window(host, realm)
        if url.empty? || Native.about_blank_url(url)
          host.initial_document_at(realm, url)
        else
          host.plan_window_realm_navigation(realm, url, initiator, activated == true, planned ? '' : element_policy.to_s)
        end
        window.window_handle
      end

      # A window `window.open` made in `host`'s isolate whose navigation response, at `url`, needs a browsing context group
      # switch (navigation_fetch.rs `CoopEnforcement`): the browsing context it was discarded — its document unloaded, the
      # opener's WindowProxy of it `closed`, its own `opener` none — and the window a new browsing context of a group of its
      # own, a Browser of its own: its handle the same, its name, its sandboxing and its session history kept — the entry
      # the navigation committed in it — the document it makes the response's (`response` its status and headers, `body`,
      # `made` the request's Referer, the blob a `blob:` URL's is made of). HTML "obtain a browsing context to use for a
      # navigation response".
      def move_window_to_new_group(host, realm, url, response, body, made)
        entry = @aux_windows.find {|w| w[:window].is_a?(RealmWindow) && w[:window].host.equal?(host) && w[:window].realm == realm } or return
        aux = build_window_browser
        aux.window_handle = entry[:handle]
        # (…its traversable the window's still — its session history, its name, its session storage, the sandboxing its
        # documents are made with: a switch replaces the browsing context, not the traversable — the Browser's from now on)
        traversable = host.hand_over_window_traversable(realm) || aux.traversable
        traversable.by_web_content = true
        host.close_window_realm(entry[:window].key)
        entry[:window] = aux
        window_browsers.each {|b| b.fill_blob_markers unless b.equal?(aux) }
        aux.adopt_navigation_response(url, response, body, made, traversable: traversable)
        nil
      end

      # A window `window.open` made in `host`'s isolate, its first document's realm `realm` — the key it is known by after
      # (RealmWindow) — a window of the session from now on, with a handle of its own. (…its opener the engine's to know:
      # navigables.rs `window_opener`)
      private def add_realm_window(host, realm)
        window = RealmWindow.new(host, realm)
        window.window_handle = "csim-window-#{@next_window_seq += 1}"
        @aux_windows << {handle: window.window_handle, window: window}
        @realm_windows[[host, realm]] = window.window_handle
        window
      end

      # `window.open` from the JS of `source`'s realm `realm`, which chose a new window (platform-globals.js
      # `openNewWindow`), `made` as the engine says (navigables.rs `windowOpen`) — at its `url`, the one the call parsed
      # ('' for none): the window a realm of its isolate — its number returned, which the script's `open()` hands out as
      # a WindowProxy of that realm, its navigation, if any, planned as a task of its own — or, without its opener, a
      # Browser of its own, nil returned: `window.open` returns null, its about:blank document a new opaque origin, not
      # the opener's. (…its navigation by the document of realm `initiator`, referred under `element_policy`: `noreferrer`'s,
      # or '')
      def open_script_window(source, made, realm:, initiator:, element_policy:)
        handle = open_aux_window(
          made['url'].to_s,
          made:           made,
          source:         source,
          realm:          realm,
          initiator:      initiator,
          activated:      made['activated'] == true,
          element_policy: element_policy,
          planned:        true
        )
        window = window_browser(handle)
        # (…a popup window or not, at the position its features asked for, its content area the size they did — the
        # default's for a dimension they left at 0)
        if window
          window.traversable.open_as(made['popup'], *made['position'])
          size = made['size']
          window.set_viewport(size[0] || window.viewport_width, size[1] || window.viewport_height) if size
        end
        window.realm if window.is_a?(RealmWindow)
      end

      # The Browser whose window's registry is number `window` — the window a blob URL's
      # maker is in — among the open and the primary.
      private def browser_of_blob_window(window)
        window_browsers.find {|b| b.blob_window == window }
      end
      # Whether a window of this session other than `browser`'s is open (Browser#blob_shared?).
      def other_windows?(browser)
        window_browsers.any? {|b| !b.equal?(browser) }
      end

      # Is this blob: URL in a different storage partition than `accessor`'s top-level
      # site? Unknown blobs (no entry) are treated as same-partition (no extra gating
      # beyond the existing same-origin behaviour).
      # (…`accessor` a window of this session, the document of whose realm `realm` asks: blob_registry.rs)
      def cross_partition_blob?(url, accessor, realm = 0)
        Native.blob_registry_cross_partition?(accessor.blob_window, url.to_s, accessor.blob_partition_site(realm))
      end

      # Resolve a blob: URL's bytes from whichever Browser created it (the bytes live
      # in the creator's isolate, not necessarily the navigator's). Used to load a blob
      # document into a TOP-LEVEL window (window.open / a window navigation): that new
      # context is the blob's own partition, so no partition gate applies here — the
      # cross-partition rule for windows is the engine's noopener severing (navigables.rs `new_window`). (A nested frame
      # resolves another window's URL only in its own partition: Browser#partition_blob.)
      # Falls back to the accessor's own store for an unpartitioned URL (worker / legacy
      # path).
      def blob_bytes_for(url, accessor)
        maker = Native.blob_registry_maker(accessor.blob_window, url.to_s)
        creator = (maker && browser_of_blob_window(maker)) || accessor
        creator.respond_to?(:read_blob_for_window) ? creator.read_blob_for_window(url) : nil
      end

      # A same-partition `URL.revokeObjectURL(url)` from `source` (Browser#blob_unregister, which let it through: the
      # partition the registry names for it, blob_registry.rs `partition`, the revoker's) of a URL another window's
      # context made: the blob dropped in THAT window's isolate too, so every window stops resolving it.
      def drop_blob_in_window(window, url, source)
        creator = browser_of_blob_window(window)
        creator.drop_local_blob(url.to_s) if creator && !creator.equal?(source)
      end

      # Load a blob: document into top-level window `target`. The bytes live in
      # whichever Browser created the blob, not the target's — `blob_bytes_for` fetches
      # them cross-isolate. Returns false when the blob is unavailable (revoked), so
      # the caller falls back. A click-time `snapshot` is the navigating context's own
      # blob captured before a deferred nav could revoke it.
      private def load_blob_into_window(target, url, source, snapshot: nil)
        data = if snapshot.is_a?(Hash) && snapshot['bytes']
          {bytes: snapshot['bytes'], type: snapshot['type'].to_s}
        else
          blob_bytes_for(url, source)
        end
        return false unless data
        target.boot_blob_document(url, data[:bytes], data[:type])
        true
      rescue StandardError
        false
      end

      # The navigation a window of a browsing context group of its own was opened for (`open_aux_window`), by the document
      # of `source`'s realm `initiator_realm`: HTML "navigate", whose source snapshot — the Referer, the initiator (that
      # document — a frame's, not its page's — whose site Sec-Fetch-Site and the SameSite cookie gate measure from, of none
      # where its origin is opaque, a sandboxed one's: Browser#navigation_initiator), the activation — is taken here, and
      # whose navigation the window begins as a task of its own event loop (Browser#take_window_tasks), never while the
      # script that opened it is on the stack. (…`user_activated` whether the opening document's window had transient
      # activation as it began)
      # A blob: URL's blob is resolved here too, in the source's blob URL store (`blob_bytes_for`), as HTML resolves a URL's
      # blob URL entry as it is parsed: one the source revokes after still loads; none, a revoked one's, is a network error.
      # (…`blob` the one a snapshot taken before already holds: a link's, as it was clicked)
      private def navigate_window(browser, url, source:, initiator_realm: 0, element_policy: '', form_check: nil, user_activated: false, blob: nil)
        return if url.nil? || url.to_s.empty?

        blob ||= blob_bytes_for(url, source) if url.to_s.start_with?('blob:')
        initiator = source.navigation_initiator(initiator_realm.to_i, element_policy, form_check: form_check)
        browser.traversable.plan_navigation(
          url.to_s,
          false,
          user_activated == true,
          initiator,
          blob&.fetch(:bytes),
          blob&.fetch(:type)
        )
      end

      # …a form's submission that opened it, with a POST resource (HTML "navigate", `documentResource` a POST resource: its
      # encoded body and content type, from the form's document's origin — the initiator's), planned likewise.
      private def post_window(browser, url, post, source:, initiator_realm:, element_policy:, form_check:, user_activated:)
        initiator = source.navigation_initiator(initiator_realm.to_i, element_policy, form_check: form_check)
        browser.traversable.plan_post(
          url.to_s,
          post[:body].to_s,
          post[:content_type].to_s,
          user_activated == true,
          initiator
        )
      end
      # A blob: document loaded into window `target` from the blob the navigation it was opened for resolved
      # (`navigate_window`) — false for none.
      def load_blob_document(target, url, bytes, type) = !bytes.nil? && load_blob_into_window(target, url, target, snapshot: {'bytes' => bytes, 'type' => type})

      # Capybara `Session#open_new_window(:tab)` entry point — opens at
      # `about:blank` (so `current_url`/title match a real new tab) and the
      # test then `switch_to_window` + `visit`s the real URL. We don't
      # distinguish `:tab` from `:window` (no window-chrome semantics here).
      def open_new_window(_kind = :tab)
        relaunch_closed
        open_aux_window('about:blank', made: {'opener' => false, 'name' => '', 'sandbox' => 0}, by_script: false)
      end
      # Every window has its own viewport, so these address the window the
      # handle names — not the active one. `Capybara::Window#resize_to` on a
      # background window must resize THAT window and leave the current one
      # (and Capybara's idea of which window is current) alone.
      def window_size(handle)
        b = window_browser!(handle)
        [b.viewport_width, b.viewport_height]
      end
      # Capybara `Window#close`: the window closed now, the driver's own act — its document unloaded first (HTML "close a
      # browsing context": the teardown events, pagehide+unload, this window and every nested frame, theirs first, fire
      # while the VM still works — a nested iframe's unload keepalive beacon depends on it). The primary is the session's,
      # every later command addresses it, and `reset!` resets it: refused, in the words Capybara's Selenium driver refuses
      # it in. A handle that names no window of the session is no window to close (Selenium: no such window).
      def close_window(h)
        raise ArgumentError, 'Not allowed to close the primary window' if h == PRIMARY_HANDLE

        w = @aux_windows.find {|win| win[:handle] == h } or raise no_such_window_error, "no window with handle #{h}"
        window = w[:window]
        # (…its page asked first, as a browser's tab closing asks it: none closed where the user declines — as the window
        # it is, its prompt answered by the block the close was asked in: `take_modal_handler`)
        return unless window.discard_due? || closing_as(window) { window.may_close? }

        window.close! unless window.discard_due?
        discard_window(w)
      end

      private def closing_as(window)
        was, @closing_as = @closing_as, [window.traversable_id, (active_browser || window).traversable_id]
        yield
      ensure
        @closing_as = was
      end

      # Discard the windows whose close ran (Browser#discard_due?) — as the driver is between calls, none of their own
      # on the stack (Browser#window_busy?) — and retire the hosts whose last window that was.
      # (…a window `window.open` made in a Browser's isolate whose script asked to close it closed first: `settle_close`)
      private def reap_closed_windows
        @aux_windows.each {|w| settle_close(w[:window]) }
        @aux_windows.select {|w| w[:window].discard_due? && !w[:window].window_busy? }.each do |w|
          discard_window(w)
        end
        retired, @hosts = @hosts.partition {|b| !hosts_windows?(b) }
        retired.each {|b| retire_browser(b) }
      end

      # Discard window `w`, taking it out of the session's windows: a window `window.open` made in a Browser's isolate let
      # go of there; a Browser's retired — or, its isolate the host of windows `window.open` made in it, kept as theirs
      # (`@hosts`): a pop-up outlives the window that opened it (Chrome and Firefox; WPT opener-closed.html), its opener
      # none then (navigables.rs `opener_now`).
      private def discard_window(w)
        @aux_windows.delete(w)
        b = w[:window]
        return b.discard! if b.is_a?(RealmWindow)
        if hosts_windows?(b)
          b.destroy_page
          return @hosts << b
        end

        retire_browser(b)
        settle_system_focus
      end
      # The system focus back in a window of the session, as a window manager gives it on, where the one that had it is gone,
      # or a Tab took it out of the page to the browser's controls: the active window's, or the page's.
      private def settle_system_focus
        activate_window(active_browser || @browser) unless window_browsers.any?(&:system_focus?)
      end
      # Whether windows `window.open` made in Browser `b`'s isolate are open.
      private def hosts_windows?(b) = @aux_windows.any? {|o| o[:window].is_a?(RealmWindow) && o[:window].host.equal?(b) }
      # A Browser no window of the session is of any more: disposed. (…its service workers none: the session's are the
      # primary window's Browser's, which no window's closing retires — Browser#sw_host)
      private def retire_browser(b)
        b.dispose rescue nil
      end

      # The Browser that hosts the session's service workers (Browser#sw_host) — the primary window's, which lasts as
      # long as the session.
      def sw_host = @browser
      # The Browser of window number `number` (Browser#window_number), nil once it is gone (`window_gone`).
      def browser_of_window(number) = @windows_by_number[number]
      def window_gone(number)
        @windows_by_number.delete(number)
        sw_window_activated if number == @active_window_number
      end
      # The window with the system focus as the active one (`WindowClient.focused`: sw_registry.rs `focused`) — the
      # primary's where the active one is gone.
      private def sw_window_activated
        @active_window_number = host_of(active_browser || @browser).window_number
        @active_window_number = 0 unless @windows_by_number.key?(@active_window_number)
        Native.sw_set_active_window(@sw_partition, @active_window_number)
      end

      def switch_to_window(h)
        relaunch_closed
        reap_closed_windows
        target = window_browser!(h)   # unknown / already-closed handle → WindowError
        @active_handle = (h == PRIMARY_HANDLE ? nil : h)
        activate_window(target)
        sw_window_activated
      end
      # The system focus the window switched to's, as WebDriver's "switch to window" activates it: its isolate's engine
      # gives it to it (its Windows focused, the one that had it blurred), and every other isolate's windows lose it — only
      # one window's documents have focus (`document.hasFocus()`).
      private def activate_window(target)
        here = host_of(target)
        window_browsers.map {|b| host_of(b) }.uniq.each {|b| b.lose_system_focus unless b.equal?(here) }
        target.take_system_focus
      end
      def resize_window_to(handle, w, h) = window_browser!(handle).set_viewport(w, h)
      # Forem's ahoy-tracking spec calls `driver.resize(w, h)` directly
      # rather than through `current_window.resize_to`.
      def resize(w, h) = current_browser.set_viewport(w, h)
      # Both restore the window to the display it lives on (`Browser#screen_size`), which is where
      # it started — so they undo a `resize_to` rather than doing nothing. Coarse: we model no
      # window chrome, so a maximized window and a fullscreen one end up the same size (a real
      # browser's fullscreen is taller by the chrome it hides).
      def maximize_window(handle)   = restore_window_size(handle)
      def fullscreen_window(handle) = restore_window_size(handle)
      private def restore_window_size(handle)
        b = window_browser!(handle)
        b.set_viewport(*b.screen_size)
      end

      def evaluate_script(script, *args)
        unwrap(current_browser.evaluate_script(script, args))
      end

      # Capybara's `execute_script` contract is "run it, discard the
      # return". Route through a no-return JS path so a script that
      # returns a non-marshallable value (jQuery `$('…').text('…')`
      # returns a chainable jQuery object that the engine's value
      # filter recurses into until it stack-overflows) doesn't blow
      # up on the way back.
      def execute_script(script, *args)
        current_browser.execute_script(script, args)
        nil
      end

      def evaluate_async_script(script, *args)
        unwrap(current_browser.evaluate_async_script(script, args))
      end

      # The keys WebDriver's references to a window and to a frame's have (WebDriver §7 "web window identifier", "web frame
      # identifier"), as Capybara's Selenium driver hands one back.
      WINDOW_REFERENCE = 'window-fcc6-11e5-b4f8-330a88ab9d7f'
      FRAME_REFERENCE  = 'frame-075b-4da1-b6ba-e579c2d3230a'

      # A script's answer (bridge.entry.js `jsonClone`) as Capybara hands it back, through hashes and arrays: an element's
      # handle a node, a window's reference its handle's, and a number JSON writes with no fraction an Integer, as far as 64
      # bits hold it (Chrome's and Firefox's drivers both; past them a Float).
      private def unwrap(value)
        case value
        when Float then value.abs < INTEGER_LIMIT && value == value.to_i ? value.to_i : value
        when Array then value.map {|v| unwrap(v) }
        when Hash
          if (handle = value['__elementHandle']) then Node.new(self, handle)
          elsif (key = value[WINDOW_REFERENCE]).is_a?(Integer)  then {WINDOW_REFERENCE => window_handle_of(key)}
          elsif (realm = value[FRAME_REFERENCE]).is_a?(Integer) then {FRAME_REFERENCE => realm.to_s}
          else value.transform_values {|v| unwrap(v) }
          end
        else value
        end
      end
      INTEGER_LIMIT = 2.0**63
      private_constant :INTEGER_LIMIT

      # The handle of the window known by `key` in the isolate of the current one: its page's own, 0, or a window
      # `window.open` made in it (RealmWindow#key), closed since or not (Chrome 159 and Firefox 162, 2026-12-28).
      private def window_handle_of(key)
        host = host_of(current_browser)
        key.zero? ? host.window_handle : @realm_windows[[host, key]]
      end

      def invalid_element_errors = [
        Capybara::Simulated::StaleElement,
        Capybara::Simulated::ClickIntercepted,
        Capybara::Simulated::ElementNotInteractable,
        Capybara::Simulated::InvalidSelector
      ]
      def no_such_window_error   = Capybara::WindowError

      # A real raster of the laid-out page (see ext/csim_native/src/paint.rs), not a serialization of it: the
      # painter reads the same boxes every geometry query reads, so a screenshot can only show
      # what the driver already believes. `full: true` paints the whole document rather than the
      # viewport.
      def save_screenshot(path, full: false, **_opts)
        data = current_browser.screenshot_png(full: full)
        raise Capybara::Simulated::ScreenshotFailed, 'screenshot: the page painted nothing' if data.nil?

        File.binwrite(path, data)
        path
      end

      def active_element
        handle = current_browser.active_element_handle
        handle ? Node.new(self, handle) : nil
      end

      # The session's emulated position (Capybara driver-level API; WebDriver BiDi "set emulated position data").
      #
      #   page.driver.set_geolocation(latitude: 35.6, longitude: 139.7)
      #   page.driver.set_geolocation(denied: true)  # PERMISSION_DENIED
      #   page.driver.set_geolocation                # clear -> POSITION_UNAVAILABLE
      def set_geolocation(latitude: nil, longitude: nil, accuracy: 10, denied: false, **rest)
        current_browser.set_geolocation(latitude: latitude, longitude: longitude, accuracy: accuracy, denied: denied, **rest)
      end

      def send_keys(*keys)
        # Selenium contract: top-level modifier symbols (`send_keys(
        # :shift, :enter)`) press the modifier *and hold it* over the
        # following key, releasing at the end of the call. Nested
        # arrays (`send_keys([:control, "/"])`) are chords — modifiers
        # combined with the final key in one press. Pass the whole
        # batch to `Browser#send_session_keys` in one call so the
        # JS-side handler can build a `combo` atom from the held
        # modifiers + the next key. Iterating per-key would split the
        # chord across calls and drop the modifier flags.
        current_browser.send_session_keys(keys)
        nil
      end

      def accept_modal(type, **options, &block) = run_modal(type, accept: true, **options, &block)
      def dismiss_modal(type, **options, &block) = run_modal(type, accept: false, **options, &block)

      private def run_modal(type, accept:, text: nil, with: nil, wait: nil)
        captured = nil
        # Dispatch by the *actual* modal type fired — `accept_alert
        # do ... end` should also accept a confirm() raised by the
        # block. Mirrors how selenium / cuprite route in real life.
        handler = ->(actual_type, msg, default_value) {
          captured = msg
          case actual_type.to_sym
          when :alert   then nil
          when :confirm, :beforeunload then accept
          when :prompt  then accept ? (with.nil? ? default_value.to_s : with.to_s) : nil
          end
        }
        entry = [current_browser.traversable_id, handler]
        @modal_handlers.push(entry)
        begin
          yield if block_given?
          # Waited for as a matcher waits for what it looks for, so a setTimeout-driven alert can land: the page living
          # through each sleep, for as long as it has work under way that could still raise one, up to the wait
          # (`modal_wait?`). A page with nothing left to run raises nothing however long it is watched, so `expect {
          # accept_alert }.to raise_error(Capybara::ModalNotFound)` on an idle page answers at once, where it sat out the
          # whole wait (Avo's app_spec, 5 s each) — after a click too, whose page the grace of a matcher's re-read does
          # not make raise one, where nothing the page does not show under way is left to. Asking spends the polls of an
          # idle page, as a matcher's own would.
          timeout = (wait || Capybara.default_max_wait_time).to_f
          deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + timeout
          sleep retry_interval while captured.nil? && Process.clock_gettime(Process::CLOCK_MONOTONIC) < deadline && modal_wait?
        ensure
          @modal_handlers.delete(entry)
        end
        if captured.nil?
          raise Capybara::ModalNotFound, "Unable to find modal dialog with #{text.inspect}"
        end
        if text && !modal_text_matches?(text, captured)
          raise Capybara::ModalNotFound,
            "Unable to find modal dialog with #{text.inspect} (got #{captured.inspect})"
        end
        captured
      end

      # The handler of the innermost block open for the window of top-level traversable `window` — taken: none where none
      # is (selenium's `switch_to.alert` finds the current window's dialog alone; another window's takes the default
      # policy). A window being closed by the driver is the current one as it closes (`closing_as`), as selenium's
      # `close_window` switches to the window it closes: its `beforeunload` prompt answered by the block that closes it.
      def take_modal_handler(window)
        window = @closing_as[1] if @closing_as && @closing_as[0] == window
        at = @modal_handlers.rindex {|(tag, _)| tag == window } or return nil
        @modal_handlers.delete_at(at)[1]
      end

      private def modal_text_matches?(matcher, message)
        matcher.is_a?(Regexp) ? matcher.match?(message) : message.include?(matcher.to_s)
      end
    end
  end
end
