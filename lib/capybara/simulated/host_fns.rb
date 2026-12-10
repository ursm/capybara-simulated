# frozen_string_literal: true

module Capybara
  module Simulated
    # The host functions: what the bindings of a realm call on its host object (`hostObject.<name>`, engine.js), by the
    # name they call each by, and what of the host each runs. One manifest for every isolate — a window's realms, its
    # frames' (`Ctx#attach_many` replays it into each), and a worker's, which takes the window's and its own beside them
    # (`worker`). An operation of many arguments is handed them as ONE RECORD, an object of named members, not by place:
    # what a member is, is said where it is read. spec/host_fns_spec.rb holds the manifest to the names the bindings call.
    #
    # Each body takes the Browser and the arguments as the bindings passed them, its result the caller's: the Browser's
    # answer, or nil for none — a Ruby value with no JS one (a Queue an `<<` returns) must not cross. A Ruby-side error in
    # a body is the host's, not the script's: `browser` wraps each in `safe_call`, nil its answer.
    module HostFns
      BROWSER = {
        'rackFetch'                    => ->(b, request, body) { b.realm_fetch_request(request, body) },
        # A worker's import from the network (`importScripts`): Browser#import_fetch.
        'importFetch'                  => ->(b, request) { b.import_fetch(request) },
        # …and a worker's clock moved on by `ms` as its script waits (a service worker's module graph coming in).
        'workerClockMovedBy'           => ->(_b, ms) { Thread.current[:csim_worker_record]&.[](:clock_moved_by)&.call(ms.to_f); nil },
        # An asset's text through the document's asset memo (Browser#planned_external_asset): a sheet's, an `@import`'s, a
        # CSS module script's.
        'externalAsset'                => lambda {|b, r|
          b.planned_external_asset(r['url'], r['document'], r['realm'], r['plan'], r['referrer'], since: r['since'], waits: r['waits'] != false)
        },
        'subresourceFetch'             => ->(b, url, realm, plan) { b.subresource_fetch(url, realm.to_i, plan) },
        'assetDocumentStarted'         => ->(b) { b.asset_document_started },
        # fetch(…, {keepalive}) — eager detached-thread dispatch + one-shot result poll.
        'keepaliveStart'               => ->(b, request, body) { b.keepalive_start(request, body) },
        'keepaliveTake'                => ->(b, id) { b.keepalive_take(id) },
        # A controlled document's subresource → its controller's fetch event, synchronously, its request the plan's (its
        # destination too). See sw_script_subresource_fetch.
        'swScriptFetch'                => lambda {|b, r|
          mode, credentials, _, _, destination = Native.subresource_plan_fields(r['plan'].to_i)
          b.sw_script_subresource_fetch(
            r['worker'],
            r['url'],
            r['clientId'],
            r['referrer'],
            destination,
            mode,
            credentials,
            binary:          r['binary'] == true,
            integrity:       r['integrity'] || '',
            referrer_policy: r['referrerPolicy'],
            client:          r['client']
          )
        },
        # A frame's navigation by its container (a `src` change, the host's of a URL no fetch here answers) commits: the
        # session-history entry it makes made now (snapshotting the OUTGOING document), so history.go(-1) can traverse back —
        # after the active one, or (`replace`) in its place: the navigation's history handling (frame_navigation.rs
        # `frameAttributesNavigate`). Must run while the outgoing realm is still alive.
        'recordFrameNav'               => ->(b, realm, url, srcdoc, replace) { b.commit_frame_entry(realm.to_i, url, srcdoc: srcdoc, replace: replace == true); nil },
        # …and the outgoing document unloaded (its realm alive still): the entry takes its form state as its pagehide /
        # unload handlers left it.
        'frameUnloaded'                => ->(b, realm) { b.frame_document_unloaded(realm.to_i); nil },
        'setTimersActive'              => ->(b, active) { b.timers_active = !!active; nil },
        'navigationTurnQueued'         => ->(b) { b.navigation_turn_queued = true; nil },
        'getDocumentCookie'            => ->(b, url, context) { b.document_cookie(url.to_s, context) },
        'setDocumentCookie'            => ->(b, cookie, url, context) { b.write_document_cookie(cookie.to_s, url.to_s, context); nil },
        # (…testdriver's `delete_all_cookies`: spec/wpt/resources/testdriver.js)
        'deleteAllCookies'             => ->(b) { b.delete_all_cookies; nil },
        'storagePartitions'            => ->(b) { b.storage_partitions },
        # A window `window.open` made in this isolate closing, or closed (window.js): its RealmWindow asks again.
        'windowRealmsChanged'          => ->(b) { b.window_realms_changed; nil },
        'modalDialog'                  => ->(b, type, message, default_value, realm) { b.handle_modal(type, message, default_value, realm) },
        'logConsole'                   => ->(b, severity, message) { b.log_console(severity, message); nil },
        'eventSourceOpen'              => ->(b, request) { b.event_source_open(request) },
        'eventSourceClose'             => ->(b, id) { b.event_source_close(id); nil },
        'wsOpen'                       => ->(b, request) { b.ws_open(request) },
        'wsSend'                       => ->(b, id, data, binary) { b.ws_send(id, data, binary); nil },
        'wsClose'                      => ->(b, id, code, reason) { b.ws_close(id, code, reason); nil },
        'rackFetchAsync'               => ->(b, request, body) { b.rack_fetch_async(request, body) },
        'rackFetchAsyncAbort'          => ->(b, id) { b.rack_fetch_async_abort(id); nil },
        # `window.open` choosing a new window (navigables.rs `windowOpen`), which the host makes: one of this window's
        # browsing context group a realm of this isolate (its number), one without its opener a browsing context group of
        # its own (nil). `opener` is the opener's realm id (for wiring window.opener), `made` the window as the engine says
        # it is made.
        'windowOpen'                   => ->(b, opener, made) { b.open_child_window(opener, made) },
        # A `target=_blank`/named link/area activation from a frame or window realm: a new auxiliary window opened (the
        # realm's VM isn't rebuilt — a fresh window is). `opener` = rel=opener (target=_blank defaults to noopener).
        'openAuxFromRealm'             => lambda {|b, r|
          b.open_aux_from_realm(r['url'], r['opener'], r['blob'], r['name'], r['referrerPolicy'], r['realm'], r['activated'])
          nil
        },
        # A form's submission into the new window its target chose (dom-nodes.js `submitIntoNewWindow`): its request, and
        # the realm of its document — the window's realm where it is one of this isolate, which the engine plans the
        # submission in; nil for a Browser of its own, which navigates itself. What it raises — a request that cannot be
        # made — is the driver command's, not the script's (Browser#for_command).
        'openFormWindow'               => ->(b, request, realm) { b.for_command { b.open_form_window(request, realm) } },
        # A BroadcastChannel post of this window's, relayed to its workers — isolates on threads of their own; its other
        # destinations are the engine's (broadcast_channels.rs `bcPost`).
        'broadcast'                    => ->(b, name, data, key) { b.broadcast_to_workers(name, data, key) == true },
        # The session's partition of the storage registries — IndexedDB's, which every realm and worker of it is an agent
        # of, and Cache Storage's (idb_databases.rs, cache_storage.rs).
        'sessionPartition'             => ->(b) { b.session_partition },
        # …and the space the window's environment ids are minted in (Browser#client_space).
        'clientSpace'                  => ->(b) { b.client_space },
        # (…this window's page set closing by its script, its close a task of its own)
        'windowClose'                  => ->(b) { b.script_close; nil },
        # A worker made (workers.js `spawnWorker`): its script URL, whether it is a shared one, the origin key of the context
        # making it, the CREATING realm (the worker dies when it is discarded; -(a worker's handle) for a nested one), that
        # context's CURRENT controller handle, which a DEDICATED worker inherits rather than scope-matching its own — often
        # opaque (blob:/data:) — script URL (0 when the creator is uncontrolled), and the rest Browser#worker_spawn's.
        'workerSpawn'                  => lambda {|b, r|
          b.worker_spawn(
            r['url'],
            shared:            r['shared'] == true,
            creator_key:       r['creatorKey'],
            realm_id:          r['realm'].to_i,
            controller_handle: r['controller'].to_i,
            script_type:       r['type'],
            name:              r['name'].to_s,
            cluster_key:       r['cluster'],
            isolated:          r['isolated'] == true,
            at:                r['at'],
            epoch_at:          r['epochAt'],
            shift:             r['shift'],
            travel:            r['travel'],
            credentials:       r['credentials'],
            secure:            r['secure'] == true
          )
        },
        # A register(), update() or unregister(), scheduled as a job at its scope (see sw_schedule_job), and the job run, the
        # task queued for it — and the registration's updateViaCache mode, REGISTRATION-wide state (a frame's registration
        # object must see the mode the top window set). (…each of the storage key whose top-level site `site` is, the
        # caller's: sw_registry.rs)
        'swScheduleJob'                => lambda {|b, r|
          b.sw_schedule_job(r['kind'], r['scriptURL'], r['scope'], r['updateViaCache'], r['type'], r['registration'], r['base'], r['origin'], r['realm'], r['creatorKey'], r['site'])
        },
        'swRunJob'                     => ->(b, job) { b.sw_run_job(job); nil },
        'swScopeUpdateViaCache'        => ->(b, scope, site) { b.sw_scope_update_via_cache(scope, site.to_s) },
        'swNoteImport'                 => ->(b, handle, url, body) { b.sw_note_import(handle.to_i, url, body) },
        'workerPostToWorker'           => ->(b, handle, data) { b.worker_post_to_worker(handle, data); nil },
        # ServiceWorker.postMessage from a client, or a service worker → the SW's `message` event (source = the sender).
        'serviceWorkerPostMessage'     => ->(b, handle, data, client, url, sender) { b.service_worker_post_message(handle, data, client, url, sender.to_i); nil },
        # Cross-isolate MessagePort channels (a window or frame realm's side): the ends its ports take and give up, and
        # what they post.
        'clientPortEndHere'            => ->(b, end_id, realm) { b.port_end_here(end_id, [:realm, realm.to_i]); nil },
        'clientPortEndGone'            => ->(b, end_id, held, realm) { b.port_end_gone(end_id, held, [:realm, realm.to_i]); nil },
        'clientPortEndClosed'          => ->(b, end_id) { b.port_end_closed(end_id); nil },
        'clientPortRedeliver'          => ->(b, end_id, data) { b.port_redeliver(end_id, data); nil },
        'clientPortPost'               => ->(b, end_id, data) { b.port_post(end_id, data) == true },
        # The focus chain moved into this realm's browsing context (a focus() commit, or an <iframe> focused in its
        # container, which hands focus to the nested context).
        'focusChanged'                 => ->(b) { b.focus_changed; nil },
        # This realm is a service-worker client: reported by the realm as its document is created (`controller` the worker
        # that controls it, 0 none) and again as it loads (nil: kept), as only it knows its own URL and frame type. The
        # registry's partition, which it reads its controller in (sw_registry.rs `swController`).
        'noteClient'                   => lambda {|b, r|
          b.sw_note_client(r['realm'], r['url'], r['frameType'], r['controller'], r['origin'], site: r['site'].to_s)
        },
        # A controlled worker's importScripts, through its SW's fetch event (synchronous on the calling worker's thread —
        # sw_import_script_fetch).
        'swImportFetch'                => ->(b, handle, url, client) { b.sw_import_script_fetch(handle, url, client) },
        # A controlled client's fetch → the controlling SW's `fetch` event. Returns false if the SW is gone (client falls
        # back to the network).
        'serviceWorkerControllerFetch' => ->(b, handle, request, fetch_id, realm) { b.service_worker_controller_fetch(handle, request, fetch_id, realm) },
        # …a synchronous request's (a sync XHR, `timeout` its own), its answer awaited in place: the wire JSON, or nil for
        # the network.
        'serviceWorkerSyncFetch'       => ->(b, handle, request, realm, timeout) { b.service_worker_sync_fetch(handle, request, realm, timeout.to_i) },
        # A controlled client cancelled a streaming respondWith body → cancel the SW's source stream (routed to the worker
        # that owns this [realm, fetch] stream). See sw_stream_cancel.
        'swStreamCancel'               => ->(b, realm, fetch_id) { b.sw_stream_cancel(realm, fetch_id); nil },
        # A registration's versions `[installing, waiting, active]` (each a worker's handle or null) — what every realm's
        # registration objects read — and a worker's `[script URL, type, state, registration]`.
        'swVersions'                   => ->(b, registration) { b.sw_versions(registration) },
        'swWorker'                     => ->(b, handle) { b.sw_worker(handle) },
        # A version's next lifecycle step, the task the host queued for it (see sw_step).
        'swStep'                       => ->(b, step) { b.sw_step(step); nil },
        'swJobEvaluated'               => ->(b, handle, ok, message) { b.sw_job_evaluated(handle, ok, message); nil },
        # The registration map as a client of an origin reads it — `[id, scope]` each, in registration order — the
        # registration a URL matches, and the one at a scope (see sw_registrations_of).
        'swRegistrations'              => ->(b, origin, site) { b.sw_registrations_of(origin, site.to_s) },
        'swMatchRegistration'          => ->(b, origin, url, site) { b.sw_match_registration(origin, url, site.to_s) },
        'swRegisteredAt'               => ->(b, scope, site) { b.sw_registered_at(scope, site.to_s) },
        # Navigation Preload state (NavigationPreloadManager), keyed by the registration's scope — reached identically from
        # the client's registration and the worker's own. Get returns {enabled, headerValue}; set leaves a nil field as-is.
        'swNavPreloadState'            => ->(b, scope, site) { b.nav_preload_state(scope, site.to_s) },
        'swNavPreloadSet'              => ->(b, scope, enabled, header, site) { b.nav_preload_set(scope, enabled, header, site.to_s); nil },
        # A frame's navigation (iframe/document load) → its controlling SW's `fetch` event, awaited synchronously — the
        # engine's request of it (frame_response.rs `navigate`), made inside the frame's build, which can't block for a
        # worker still activating (`defer_ok`). Returns the response wire hash, or nil to load from the network. (…its
        # server's time counted, not ticked, where the build can wait for it — `serverTimed`: Browser#server_timed)
        'frameNavigationFetch'         => lambda {|b, r|
          fetch = lambda {
            b.frame_navigation_fetch(
              r['url'],
              r['referrer'],
              is_reload:        r['reload'] == true,
              secure_ancestors: r['secureAncestors'] == true,
              defer_ok:         true,
              dest:             r['dest'],
              container_realm:  r['containerRealm'],
              referrer_policy:  r['referrerPolicy'],
              initiator_realm:  r['initiatorRealm'],
              sandbox:          [r['sandbox']],
              user_activated:   r['activated'] == true,
              replaces_realm:   r['replacesRealm']
            )
          }
          r['serverTimed'] == true ? b.server_timed(&fetch) : fetch.call
        },
        'workerTerminate'              => ->(b, handle) { b.worker_terminate(handle); nil },
        # The font FILES native text metrics read (font.rs) that the host brings: an `@font-face` url's, fetched
        # (WOFF-decoded, cached) with the fetch's facts for its Resource Timing entry; a FontFace's own bytes — nil where
        # there is none. (A family's system face, and the one installed under a `local()` name, are the engine's:
        # system_fonts.rs.)
        'webFontFetch'                 => ->(b, url, realm, referrer, policy) { b.web_font_fetch(url, realm.to_i, referrer, policy) },
        'fontFetchStart'               => ->(b, url, realm, referrer, policy, id) { b.font_fetch_start(url, realm.to_i, referrer, policy, id) },
        'fontFileKnown'                => ->(b, url, realm, referrer, policy) { b.font_file_known(url, realm.to_i, referrer, policy)&.first },
        'resourceTimingFetch'          => ->(b, url, realm, plan, referrer) { b.resource_timing_fetch(url, realm.to_i, plan, referrer) },
        'takeModuleRt'                 => ->(b) { b.take_module_rt },
        'takeWorkerRt'                 => ->(b) { b.take_worker_rt },
        'fontFileFromBytes'            => ->(b, bytes) { b.font_file_from_bytes(bytes) },
        'imageFetch'                   => ->(b, url, realm, plan) { b.image_fetch(url, plan, realm: realm) },
        'imageFetchStart'              => ->(b, url, realm, plan, began) { b.image_fetch_start(url, plan, realm, began) },
        # A classic script's fetch as it begins (Browser#script_fetch_start): its slot `id`, and whether its server's time is
        # the page's (`excuse`, a parser-blocking script's).
        'scriptFetchStart'             => lambda {|b, r|
          b.script_fetch_start(r['url'], r['realm'], r['plan'], r['document'], r['referrer'], r['began'].to_f, r['id'], excuse: r['excuse'] == true)
        },
        'scriptFetchTake'              => ->(b, id) { b.script_fetch_take(id) },
        # …a module script's (Browser#module_fetch_start).
        'moduleFetchStart'             => lambda {|b, r|
          b.module_fetch_start(r['url'], r['realm'], r['plan'], r['document'], r['referrer'], r['integrity'], r['type'], r['began'].to_f, r['id'], r['started'].to_f, r['worker'])
        },
        'scriptFetchForget'            => ->(b, id) { b.script_fetch_forget(id) },
        'scriptFetchesForgetRealm'     => ->(b, realm) { b.script_fetches_forget_realm(realm) },
        'spinServeWorkers'             => ->(b, ms) { b.spin_serve_workers(ms); nil },
        # …and the server's time a parser-blocking script's fetch took past its date, the event loop run on for it.
        'serverSlept'                  => ->(b, ms) { b.server_slept_ms(ms.to_f); nil },
        'blobWindow'                   => ->(b) { b.blob_window },
        'blobUnregister'               => ->(b, url, realm) { b.blob_unregister(url, realm); nil },
        'partitionBlob'                => ->(b, url, key) { b.partition_blob(url, key) },
        'blobShared'                   => ->(b) { b.blob_shared? },
        # Any non-timer async channel (worker / SSE / hijacked fetch / window message / websocket) still in flight — the WPT
        # runner's drain consults this so it doesn't bail before an async message (e.g. a freshly-spawned worker's first
        # postMessage) has had a chance to land.
        'asyncIoPending'               => ->(b) { b.async_io_pending? },
        'transferStash'                => ->(b, buffers) { b.transfer_buffer_stash(buffers) },
        'transferFetch'                => ->(b, id) { b.transfer_buffer_fetch(id) },
        'mediaBytes'                   => ->(b, url, realm, plan) { b.media_bytes(url, plan, realm: realm) }
      }.freeze

      # The table's host functions as a realm's host object takes them (`Ctx#attach_many`), each bound to `browser`, a
      # Ruby-side error its own (`RuntimeShared.safe_call`) — but `except`, which the isolate has none of. A trailing
      # argument the bindings leave out is nil, one past the body's dropped, as a JS function takes its arguments.
      def self.browser(browser, except: [])
        BROWSER.each_with_object({}) {|(name, body), fns|
          next if except.include?(name)

          arity = body.arity - 1
          fns["@#{name}"] = ->(*a) { RuntimeShared.safe_call { body.call(browser, *Array.new(arity) {|i| a[i] }) } }
        }
      end

    end
  end
end
