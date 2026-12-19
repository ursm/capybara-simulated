# frozen_string_literal: true

require 'json'

require_relative 'sourcemap'

module Capybara
  module Simulated
    # Annotates a V8 stack-trace string with original-source positions
    # from the source map each frame's script names, as the text is read; caches
    # loaded Sourcemap objects process-wide (built bundles are
    # fingerprinted; identical URL → identical map).
    #
    # Frames of a script that named no map (snapshot stubs, eval'd app inline
    # scripts, any URL that is no script the page ran) pass through unchanged,
    # as do a script's whose map is inline (a data: URL): reading one would cost
    # every run of it a scan of the map's whole length.
    class StackResolver
      # Matches `(URL:LINE:COL)` inside V8 stack frames. URLs can contain
      # `:` (e.g. `:port`), so the URL class includes `:` and the engine
      # backtracks to find the trailing `:digits:digits)`. `file:` and
      # `csim-eval:` schemes are matched too because both appear in
      # snapshot-warmup frames where the host wraps eval'd content.
      FRAME_RE = /\((?<url>(?:https?:\/\/|file:\/\/|csim-eval:)[^\s()]+):(?<line>\d+):(?<col>\d+)\)/

      @@maps = {}
      @@lock = Mutex.new

      # The URL a script's text names in a `sourceMappingURL` comment (`//# …`, or the older `//@ …`) closing it — with
      # nothing but white space after, within its last 512 characters — or nil; never an inline data: one, whose whole
      # length a read would cost (the bridge's twin: `sourceMappingURLOf`).
      def self.mapping_url(text)
        tail = text.to_s
        tail = tail[-512..] if tail.length > 512
        url  = tail[%r{//[#@]\s*sourceMappingURL=(\S+)\s*\z}, 1]
        url unless url.nil? || url.start_with?('data:')
      end

      # Drop the fetched source maps (part of `Driver#clear_http_cache`).
      def self.clear
        @@lock.synchronize { @@maps.clear }
      end

      def initialize(browser)
        @browser = browser
      end

      # `text` with the map each of its frames' scripts named as it ran noted now, while the document that ran them is the
      # page's, and resolved once something reads it (`Annotated#to_s`) — or `text` itself, when none of them named one. A
      # trace holds every console warning of an example and is written only where `CSIM_TRACE_DIR` asks for it
      # (`TracePersistence`): elsewhere it is dropped at the next reset unread, and the maps of its warnings are never
      # fetched nor decoded — an app's run to megabytes (Discourse's), and resolving them on every warning cost its suite
      # seconds for text nobody read. One that is written is read before its session's teardown (`Trace#resolve!`).
      def annotation(text)
        return text unless text.is_a?(String) && !text.empty?

        maps = {}
        text.scan(FRAME_RE) do
          url = ::Regexp.last_match[:url]
          maps[url] = map_url_of(url) unless maps.key?(url)
        end
        maps.compact!
        maps.empty? ? text : Annotated.new(text, maps, @browser)
      end

      # The map at `map_url`, fetched by `browser` and kept for the process by its URL — or nil, for one that isn't there or
      # isn't a map.
      def self.map(map_url, browser)
        return @@maps[map_url] if @@maps.key?(map_url)
        @@lock.synchronize {
          return @@maps[map_url] if @@maps.key?(map_url)
          @@maps[map_url] = build_map(map_url, browser)
        }
      end

      # A text whose frames are annotated as it is read, from the maps their scripts named (`annotation`): each with
      # `→ source:line:col` where its map resolves it, the text as it is where nothing does — or where the map could not be
      # had at all, as a diagnostic that fails is no reason to lose the trace that carries it.
      class Annotated
        def initialize(text, maps, browser)
          @text    = text
          @maps    = maps
          @browser = browser
        end

        def to_s
          @to_s ||= @text.gsub(FRAME_RE) {
            m   = ::Regexp.last_match
            map = (map_url = @maps[m[:url]]) && StackResolver.map(map_url, @browser)
            pos = map&.resolve(m[:line].to_i, m[:col].to_i)
            pos ? "#{m[0]} → #{pos.source}:#{pos.line}:#{pos.column}" : m[0]
          }
        rescue StandardError
          @to_s = @text
        end
      end

      private

      # The URL of the map a frame's script named in its `sourceMappingURL` comment as it ran (`Browser#source_map_of`),
      # resolved against the script's — or nil for a script that named none. Nothing else is ever requested, as a browser
      # guesses no `<url>.map`: a frame's URL may be its DOCUMENT's (an inline script's), which a request would run the
      # app's action for again.
      def map_url_of(url)
        directive = @browser.source_map_of(url)
        return nil unless directive

        map_url = @browser.resolve_against(directive, url)
        # (…none of a host the session sends nothing to: a map another session fetched is the network's)
        map_url unless @browser.network_refused?(map_url)
      end

      private_class_method def self.build_map(map_url, browser)
        body = browser.rack_fetch_body(map_url)
        return nil unless body
        Sourcemap.new(JSON.parse(body))
      rescue StandardError
        nil
      end
    end
  end
end
