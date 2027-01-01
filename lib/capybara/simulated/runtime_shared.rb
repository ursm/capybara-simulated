# frozen_string_literal: true

require_relative 'env'

module Capybara
  module Simulated
    # What the main runtime and a worker's share: the JS asset paths, the error-swallowing wrapper of a host function
    # (HostFns, the table of them), the text re-tag of a Ruby→JS crossing, and the module script steps.
    module RuntimeShared
      BRIDGE_JS        = File.expand_path('js/bridge.bundle.js',                 __dir__).freeze
      VENDOR_BUNDLE_JS = File.expand_path('../../../vendor/js/vendor.bundle.js', __dir__).freeze

      # (UTF-8 by name: under `LANG=C` a read without it is US-ASCII, which V8 refuses)
      def self.bridge_src        = File.read(BRIDGE_JS, encoding: Encoding::UTF_8)
      def self.vendor_bundle_src = File.read(VENDOR_BUNDLE_JS, encoding: Encoding::UTF_8)

      # Combined source baked into the V8 Snapshot: the vendor bundle first (so bridge can take
      # `globalThis.__csimVendor.streams`, streams.js), then bridge proper. The host's procs are no part
      # of it: they land on each realm's host object as it is made (`Context#attach('@…')`), which the
      # bindings take then (engine.js `hostObject`).
      def self.snapshot_src
        vendor_bundle_src + ";\n" + bridge_src
      end

      # A host function's Ruby-side error, the host's, not the script's: warned of, nil its answer (HostFns.browser).
      def self.safe_call
        yield
      rescue StandardError => e
        warn "[capybara-simulated] host fn error: #{e.class}: #{e.message[0, 200]}"
        warn "  at #{e.backtrace&.first(4)&.join("\n  at ")}" if Simulated.env_flag?('CSIM_HOSTFN_TRACE')
        nil
      end

      # Re-tag a text string for the Ruby→JS crossing. Marshalling is
      # tag-driven: a BINARY-tagged String crosses as a Uint8Array, and a
      # UTF-8-tagged string with invalid bytes raises — but Rack bodies,
      # socket reads, and header values all arrive BINARY-tagged even when
      # they ARE text. Decoding response bytes into text is the document
      # layer's job (csim owns the charset knowledge; the contract is UTF-8),
      # so every text crossing funnels through here: re-tag as UTF-8, scrub
      # only actually-invalid bytes.
      def self.utf8_text(s)
        s = s.dup.force_encoding(Encoding::UTF_8) unless s.encoding == Encoding::UTF_8
        s.valid_encoding? ? s : s.scrub
      end

      # …of a script's bytes `s`, "UTF-8 decode"d (Encoding): its byte-order mark, if any, dropped.
      def self.utf8_decode(s) = utf8_text(s).delete_prefix("\uFEFF")

      class ModuleLinkFailed < StandardError; end
      # A module's parse error (HTML "module script"'s), or its graph's link error to rethrow, of V8's message for a failure
      # of the module at `url` (`SyntaxError: Unexpected token ';' at http://…/m.js:1`): `[name, message, filename, lineno]` —
      # its kind, its text, and the location the host appended to it (that URL, which may hold spaces — a `data:` one's —
      # and a line; none for a failure the host names no location of: a link's) — which the bridge reports at its global,
      # making the error anew (the value V8 threw is its once, and only as it is thrown).
      def self.module_error(text, url = nil)
        text = text.to_s
        at   = url && text.match(/ at #{Regexp.escape(url.to_s)}(?::(\d+))?\z/)
        text = text[0, at.begin(0)] if at
        name, message = text.split(': ', 2)
        name, message = 'SyntaxError', name.to_s unless message
        [name, message, at && url.to_s, at&.[](1)&.to_i]
      end
      # A module graph the engine's module map handed over (module_map.rs `moduleGraphResult`: `[root, base, [specifier,
      # record, …], …]`) taken into a realm's `table` — its records by number, the links of each module by its base URL —
      # and its root's record returned, with the block that links it: each module's requests resolved to the records the
      # map handed over for them, in the order V8 asks — its module requests' (`Module#requests`, which the map took) —
      # none where one is missing. Nil for no record.
      def self.module_links(table, result)
        root, *links = result
        links.each_slice(2) {|base, pairs| table[:links][base.to_s] = pairs.each_slice(2).to_a }
        m = table[:records][root.to_i] or return nil

        asked = Hash.new(0)
        resolve = proc do |specifier, referrer|
          requests = table[:links][referrer.to_s] || []
          at = asked[referrer]
          at = requests.index {|s, _| s == specifier } unless requests[at]&.first == specifier
          raise ModuleLinkFailed, "module not found: #{specifier}" unless at

          asked[referrer] = at + 1
          table[:records][requests[at][1].to_i] or raise ModuleLinkFailed, "module not found: #{specifier}"
        end
        [m, resolve]
      end
      # …its root's record, linked.
      def self.linked_module(table, result)
        m, resolve = module_links(table, result)
        m.instantiate(&resolve) if m&.status == :uninstantiated
        m
      end

      # A module script's record (HTML "create a … module script"), of what came in for a module of the module type `type`
      # (module_map.rs `ModuleType`) — `source`, UTF-8 decoded (HTML "fetch a single module
      # script"), under its base URL `base` — in `ctx`'s realm: a JavaScript one's source
      # compiled (by `compile`, the host's own path to the compile), its record carrying the referring script of the fetch
      # options `plan` and its base URL (module_map.rs `referring_number`) its `import()`s name; a JSON one's value — its source as the realm's own
      # %JSON.parse% makes it, a parse error a SyntaxError — a text one's text, a CSS one's constructed sheet
      # (bridge.entry.js `cssModuleSheet`) a synthetic module's default export. Raises RustyRacer::ParseError for none.
      def self.module_record_of(ctx, source, base, type, plan, &compile)
        source = utf8_decode(source.to_s)
        case type.to_i
        when 1 then ctx.synthetic_module(json: source, filename: base)
        when 2 then ctx.synthetic_module(call: ['@steps.cssModuleSheet', source, base], filename: base)
        when 3 then ctx.synthetic_module(source, filename: base)
        else compile.call(source, Native.referring_number(plan.to_i, base.to_s))
        end
      end
      # …and what the map takes of it (`H_MODULE_TAKE`'s answer): its requests `[specifier, type, …]`, each its `type`
      # import attribute — none of a synthetic one's (a module of type `type` other than JavaScript's). A JavaScript
      # module's are its source text's (ECMA-262 ModuleRequests), the same for every record made of it: those of a
      # `source` a memo keeps are asked of V8 once (`text_facts`) — the asset cache answers every page with the one
      # object, and a page of a few hundred modules asked each a crossing.
      def self.module_requests(m, source, type)
        return [] unless type.to_i.zero?
        return requests_of(m) unless (facts = text_facts(source))

        facts.fetch(:requests) { facts[:requests] = requests_of(m).freeze }
      end
      # (…one with an import attribute the host supports none of but `type` no module script: an early error, HTML
      # HostGetSupportedImportAttributes, in Chrome's words)
      def self.requests_of(m)
        m.requests.flat_map {|specifier, attributes|
          unsupported = attributes.keys.find {|key| key != 'type' }
          raise RustyRacer::ParseError, %(SyntaxError: Invalid attribute key "#{unsupported}".) if unsupported

          [specifier, attributes['type']]
        }
      end

      # Whether a response of `source` and Content-Type `content_type` may be the module script of module type `type`
      # its request of `integrity` metadata asked for (`Native.module_response`): its MIME type its type's, its bytes
      # matching the metadata — the digest of a megabyte bundle worked out once per `source` a memo keeps rather than
      # once a page, as its requests are.
      def self.module_response?(source, content_type, type, integrity)
        facts = text_facts(source) unless integrity.empty?
        return Native.module_response(source, content_type, type, integrity) unless facts

        key = [content_type, type, integrity]
        facts.fetch(key) { facts[key] = Native.module_response(source, content_type, type, integrity) }
      end
      # The fetch options `plan` a module's descendants are fetched with, its response of the referrer policy `policy` (none
      # for nil or '': HTML "fetch a single module script", "if referrerPolicy is not the empty string, set options's
      # referrer policy to referrerPolicy").
      def self.descendant_plan(plan, policy)
        policy.to_s.empty? ? plan.to_i : Native.subresource_plan_under(plan.to_i, policy)
      end

      # What is worked out of a module's source by its identity — its requests (`module_requests`), whether it answers a
      # request (`module_response?`) — where the source is one a memo keeps, which the memo froze (Browser#asset_kept):
      # those of the latest sources asked about, as many as TEXT_FACTS_KEPT and TEXT_FACTS_BYTES, the oldest let go of
      # first; nil for any other source, made for the one record (an inline module's, a service worker's answer). The
      # process's, which every driver's cache hands its objects to. (A WeakMap would hold the facts as weakly as their
      # source, and WeakKeyMap keys a String by its contents, hashing the megabytes this saves reading.)
      TEXT_FACTS_KEPT  = 1024
      TEXT_FACTS_BYTES = 32 << 20
      @text_facts       = {}.compare_by_identity
      @text_facts_bytes = 0
      @text_facts_lock  = Mutex.new
      def self.text_facts(source)
        return unless source.is_a?(String) && source.frozen?

        @text_facts_lock.synchronize do
          if (facts = @text_facts.delete(source))
            @text_facts[source] = facts
          else
            @text_facts[source] = facts = {}
            @text_facts_bytes += source.bytesize
            while @text_facts.size > TEXT_FACTS_KEPT || (@text_facts_bytes > TEXT_FACTS_BYTES && @text_facts.size > 1)
              @text_facts_bytes -= @text_facts.shift[0].bytesize
            end
          end
          facts
        end
      end

      # The type an `import()` is of — its `type` import attribute's, nil for none — or, where its attributes name a key no
      # module type is told by (HTML HostGetSupportedImportAttributes: `type` alone), false: the import rejected at once
      # with a TypeError (ECMA-262 EvaluateImportCall; WPT import-attributes/dynamic-import-with-attributes-argument).
      def self.import_type(import)
        attributes = import.attributes
        key = attributes.each_key.find {|k| k != 'type' } or return attributes['type']

        import.reject_with('@steps.moduleError', 'TypeError', "Import attribute \"#{key}\" is not supported")
        false
      end

      # How a realm's `import()` is settled with what its graph came to (bridge.entry.js `moduleImport`): fulfilled with its
      # root's namespace — linked (`module_links`) and evaluated by the engine, a link's error or the evaluation's its
      # rejection — or rejected with its error to rethrow, or, where a module could not be had, with a TypeError (HTML
      # HostLoadImportedModule), each of the realm's own making (`moduleError`).
      def self.settle_import(import, table, result)
        case result
        in [[name, message, *where]]
          import.reject_with('@steps.moduleError', name.to_s, message.to_s, where[2])
        in [_, *]
          m, resolve = module_links(table, result)
          if m
            import.resolve(m, &resolve)
          else
            import.reject_with('@steps.moduleError', 'TypeError', "Failed to fetch dynamically imported module: #{import.specifier}")
          end
        else
          import.reject_with('@steps.moduleError', 'TypeError', "Failed to fetch dynamically imported module: #{import.specifier}")
        end
      end
    end
  end
end
