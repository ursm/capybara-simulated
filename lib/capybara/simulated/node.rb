# frozen_string_literal: true

require 'capybara/node/base'
require_relative 'errors'
require_relative 'whitespace_normalizer'

module Capybara
  module Simulated
    class Node < Capybara::Driver::Node
      include WhitespaceNormalizer

      # (…`alive`: whether the handle's node is alive, where the caller asked already — a find's results, asked at once)
      # (…`browser`: the one it was found through — a scoped find's, its node's — the current one's for any other)
      def initialize(driver, handle, browser: driver.current_browser, alive: nil)
        super(driver, self)
        @handle_id    = handle
        # Pin the Browser at construction so nodes from one window
        # stay valid even after `switch_to_window` flips to another.
        @browser      = browser
        @initial_node = alive.nil? ? @browser.lookup_node(handle) : (handle if alive)
        @context_gen  = @browser.context_gen
        # The frame realm this handle belongs to (nil = main document). Handle
        # integers are per-realm, so a main-document node and a frame node can
        # share an id — `==` includes the realm to keep them distinct.
        @realm_id     = @browser.current_realm_id
      end

      attr_reader :handle_id, :context_gen, :realm_id

      # The text readers advance the virtual clock: `have_text` / `assert_text`
      # polls `.text` directly against an already-found, cached scope node, so
      # the find loop short-circuits without re-ticking and a page waiting on a
      # timer would never make progress. `tick_for_read` decides WHEN: a read
      # leaves the clock where it is and the next query pays the step, so
      # a walk over one query's results can't be stranded mid-way.
      def all_text
        browser.tick_for_read(handle_id)
        normalize_spacing(read_alive(:all_text_if_alive, :all_text))
      end

      def visible_text
        browser.tick_for_read(handle_id)
        normalize_visible_spacing(read_alive(:visible_text_if_alive, :visible_text))
      end

      def value
        browser.read_round_trip handle_id, :value
        check_stale
        browser.value(handle_id)
      end

      def visible?
        browser.read_round_trip handle_id, :visible
        check_stale
        browser.visible?(handle_id)
      end

      def tag_name
        check_realm
        browser.tag_name(handle_id)
      end

      # Convenience accessors mirroring real browser nodes — Discourse
      # tests reach for `.native.inner_html` (e.g. reviewables XSS
      # checks); without this method `.native` (= self) raised
      # NoMethodError.
      def inner_html
        check_stale
        browser.inner_html(handle_id)
      end

      def outer_html
        check_stale
        browser.outer_html(handle_id)
      end

      def [](name)
        # An attribute poll whose value is delivered only by a Worker /
        # EventSource / hijacked-fetch message (with no active timer) drains
        # that channel as it reads: `tick_real_time` pulls their outboxes, and
        # `async_io_pending?` is an O(1) gate (three empty? checks), so a
        # timer-driven runloop page pays no tick per attribute filter. A read
        # otherwise moves no time itself (`Browser#read_round_trip`): a helper
        # that polls one in a `sleep(0.01) until` loop (Avo's
        # `wait_for_body_class_missing`) sees the JS chain progress by its
        # sleeps and its finds.
        browser.tick_real_time if browser.async_io_pending?
        browser.read_round_trip handle_id, name.to_s
        check_stale
        browser.attr(handle_id, name.to_s)
      end

      def click(keys = [], **opts)
        check_stale
        browser.click(handle_id, keys, **opts)
      end

      def right_click(keys = [], **opts)
        check_stale
        browser.right_click(handle_id, keys, **opts)
      end

      def double_click(keys = [], **opts)
        check_stale
        browser.double_click(handle_id, keys, **opts)
      end

      def hover(**_opts)
        check_stale
        browser.hover(handle_id)
        self
      end

      # Capybara's driver `scroll_to` contract (from Element#scroll_to): a target element + align
      # symbol, a position symbol (`:top`/`:bottom`/`:center`), or an `[x, y]` coordinate pair.
      # `self` is the element it was called on — the document root for a session-level scroll (routed
      # via `find('/html')`), else an element. Drives a real scroll offset in the layout engine.
      def scroll_to(target = nil, arg = nil, coords = nil)
        check_stale
        if target
          browser.scroll_to(handle_id, target.handle_id, arg)
        elsif coords
          browser.scroll_to(handle_id, nil, nil, coords[0], coords[1])
        elsif arg
          browser.scroll_to(handle_id, nil, arg)
        end
        self
      end

      # Capybara's `Element#scroll_to(:current, offset: [dx, dy])` calls this after the position
      # handling above — a relative scroll from wherever the element is now.
      def scroll_by(dx, dy)
        check_stale
        browser.scroll_by(handle_id, dx, dy)
        self
      end

      # Capybara's standard rect API. No layout engine — but
      # The element's coarse border-box (viewport-relative), from the layout engine — backs the
      # spatial selectors (`:above`/`:below`/`:near`) and coordinate drag. Deterministic per layout
      # generation (memoised; only a DOM/style mutation changes it), so Discourse's
      # `wait_for_animation` — which polls `element.rect[:x]` twice and waits for it to stabilise —
      # still settles immediately when nothing is animating.
      def rect
        check_stale
        browser.rect(handle_id)
      end

      def send_keys(*keys)
        check_stale
        browser.send_keys(handle_id, keys)
        true
      end

      def trigger(event)
        check_stale
        browser.dispatch_event(handle_id, event.to_s)
        true
      end
      def drop(*args)
        check_stale
        browser.drop(handle_id, args)
        true
      end

      def drag_to(target_node, **opts)
        check_stale
        target_node.check_stale if target_node.respond_to?(:check_stale)
        target_handle = target_node.respond_to?(:handle_id) ? target_node.handle_id : target_node.native
        browser.drag_to(handle_id, target_handle, **opts)
        self
      end
      def set(value, **_)
        check_stale
        browser.set_value_with_events(handle_id, value)
      end

      def select_option
        check_stale
        browser.select_option(handle_id)
      end

      def unselect_option
        check_stale
        browser.unselect_option(handle_id)
      end

      def submit(*_)
        check_stale
        browser.submit_form(handle_id)
      end

      # (…in the document the node is of, through the browser it was found through — another window's block entered
      # since or not — the nodes it finds of it too; in the frame it is of, its handle no other realm's: `check_realm`)
      def find_xpath(query)
        check_realm
        driver.nodes_of(browser.find_xpath(query, handle_id), browser)
      end

      def find_css(query)
        check_realm
        driver.nodes_of(browser.find_css(query, handle_id), browser)
      end

      def shadow_root
        check_stale
        h = browser.shadow_root_handle(handle_id)
        h && self.class.new(driver, h, browser: browser)
      end
      # (…of the frame it is of — `check_realm` — and no more: a filter asks them of each result of a find, and a node's
      # own state, detached or not, is still there to read)
      def disabled?
        browser.read_round_trip handle_id, :disabled
        check_realm
        browser.disabled?(handle_id)
      end

      def selected?
        browser.read_round_trip handle_id, :selected
        check_realm
        browser.option_selected?(handle_id)
      end

      def checked?         = !!self['checked']
      def readonly?        = !!self['readonly']
      def obscured?(*)
        check_stale
        browser.obscured?(handle_id)
      end
      def synchronize(*)   = yield
      def style(names = [])
        check_stale
        browser.computed_style(handle_id, Array(names))
      end
      def path
        check_stale
        browser.node_path(handle_id)
      end

      # Both handle_id and context_gen are part of identity: after a
      # cross-page reload the new element can land on the same handle
      # id (JS-side counter resets per ctx) but a different generation.
      # Capybara's synchronize uses `old_base == @base` to decide
      # whether reload made progress, so id-only equality would mark
      # a successful reload as a no-op and raise the original error.
      def ==(other)
        other.is_a?(Node) &&
          other.handle_id == @handle_id &&
          other.context_gen == @context_gen &&
          other.realm_id == @realm_id
      end

      private

      def browser     = @browser
      def check_stale
        check_realm
        browser.check_stale(handle_id, @initial_node, @context_gen)
      end
      # Handle integers are per-realm. If the browser is no longer switched
      # to this node's frame (block exited, or a different frame entered),
      # routing its handle through `dom_call` would hit the wrong realm's
      # registry — so treat a cross-realm access as stale, matching how real
      # browsers invalidate frame element references after `switch_to_frame`.
      # An integer compare: all a find scoped to the node and a read of its own
      # state check of it — detached or not, its node still answers them.
      def check_realm
        return if @realm_id == browser.current_realm_id

        raise Capybara::Simulated::StaleElement,
          'element belongs to a different browsing context than the active frame'
      end

      # A read of the node: where `check_stale` would pass without a step of the clock — this frame's node, found alive in
      # this context — the check and the read in one host call (`if_alive`, nil of a node no longer alive), else the check
      # and then the read (`reader`).
      private def read_alive(if_alive, reader)
        if @initial_node && @realm_id == browser.current_realm_id && @context_gen == browser.context_gen
          value = browser.public_send(if_alive, handle_id)
          return value unless value.nil?
        end
        check_stale
        browser.public_send(reader, handle_id)
      end
    end
  end
end
