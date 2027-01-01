// Dev-time vendoring: pull a pinned subset of web-platform-tests into
// spec/wpt/ so the behavioural-conformance gate (spec/wpt_gate/) runs
// offline, with no Node toolchain — the same "fetch at dev time, commit the
// artifact" model as gen_idl_surface.mjs and the JS bundles.
//
//   node script/vendor_wpt.mjs            # vendor at the pinned commit
//   node script/vendor_wpt.mjs <tree>...  # …only these trees (each listed below)
//   WPT_REF=<sha|branch> node script/vendor_wpt.mjs   # override the pin
//   WPT_CLONE=<dir> node script/vendor_wpt.mjs        # the bare clone it reads (tmp/wpt.git)
//
// The files come out of a bare clone, which it makes, fetching the one commit into it (about 130 MB), when it is not there.
//
// What it vendors, all at one pinned commit:
//   - resources/testharness.js          (upstream harness, unmodified)
//   - <test trees>/**                   (every blob: tests + their support
//                                        files, so local includes resolve)
//   - common/**                         (support-only: `/common/*.js` helpers
//                                        like sab.js / subset-tests.js that
//                                        `.any.js` tests pull in by absolute
//                                        path; served but NOT scanned for tests
//                                        — the runner's own TREES list controls
//                                        which trees become test files)
//
// It deliberately does NOT vendor resources/testharnessreport.js — ours lives
// at spec/wpt/resources/testharnessreport.js (committed, hand-written: it
// disables DOM output and captures results into a global the Ruby runner
// reads). The pinned SHA is written to spec/wpt/WPT_VERSION.
//
// `.any.js` / `.window.js` / `.worker.js` tests need a server-generated HTML wrapper; the
// runner synthesizes it itself (WptRunner#any_js_wrapper), so they are real tests here.

import { execFileSync } from 'node:child_process';
import { mkdir, writeFile, rm, readdir, rmdir } from 'node:fs/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { dirname, join, relative } from 'node:path';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const OUT = join(ROOT, 'spec', 'wpt');
const REPO = 'https://github.com/web-platform-tests/wpt.git';
const CLONE = process.env.WPT_CLONE || join(ROOT, 'tmp', 'wpt.git');

// Pin. Bump deliberately; regenerate the expected-failures allowlist after
// (`bundle exec ruby script/regen_wpt_expected_failures.rb`).
const PINNED = '542a238f92a317d1c6bb0e4a172f8d75904b3435';   // web-platform-tests/wpt @ 2026-12-29
const REF = process.env.WPT_REF || PINNED;

// Written after cleanTree — see the call site. Each is a fixture a vendored in-scope test imports
// by a fixed name that WPT does not carry in its tree, so it can't be taken from there and, having a fixed name, can't be
// preserved with the `csim-` prefix.
//   - resource-timing/resources/child.js: parent_script.js does `import './child.js'`, exercising
//     module-import Resource Timing (initiator-type/script.html "script imported from another script").
//   - resource-timing/initiator-type/resources/empty.js: workers.html loads it as a classic AND a
//     module worker (`resources/empty.js?worker` / `?moduleWorker`), so it must parse as both — a
//     comment-only body does, an `export {}` would not (classic scripts can't export).
const LOCAL_FIXTURES = {
  'resource-timing/resources/child.js':
    '// Imported by parent_script.js to exercise module-import Resource Timing.\nexport {};\n',
  'resource-timing/initiator-type/resources/empty.js':
    '/* Nothing here */\n'
};

// The driver's own files among the vendored ones, beside the `csim-` ones: the harness's reporter, and testdriver.js as this
// driver answers it.
const LOCAL_FILES = [
  'resources/testdriver-actions.js',
  'resources/testdriver-vendor.js',
  'resources/testdriver.js',
  'resources/testharnessreport.js'
];

// Directories to vendor whole and scan for tests. Top-level trees plus a few
// narrow html/ SUBTREES (the full html/ tree is thousands of mostly
// layout-dependent files; we cherry-pick the layout-light slices: the
// event-loop oracle — timers + microtask-queuing — and the forms semantics
// surface that real app suites hammer). `resources` is fetched selectively
// (just the harness) below — the rest of resources/ is large and unneeded.
// (…THE list of the trees the gate scans: written to spec/wpt/WPT_VERSION below, which spec/support/wpt_runner.rb
// reads its own from — `VENDORED_TREES` — so a tree added here is run with no second list to keep.)
const TREES = [
  'dom', 'domparsing', 'url', 'encoding', 'shadow-dom',
  'domxpath',                          // document.evaluate / XPathResult / XPathExpression — the XPath 1.0
                                       // engine Capybara's finders run on
  'css/css-shadow',                    // SELECTED files only (`SELECTED_FILES`): `part/`, `::part()` +
                                       // `exportparts` — the one way an outer tree's rule reaches
                                       // INTO a shadow tree, vendored with the implementation: the
                                       // feature was entirely unmatched until then, and nothing in
                                       // the gate said so (one shadow-dom test used it
                                       // incidentally, and passed by accident) — and the
                                       // `:host:has()` / `:host(:has())` tests, vendored with the
                                       // first's matching (none matched, and the gate had none).
  'hr-time',                           // DOMHighResTimeStamp: performance.now() resolution +
  'resource-timing',                   // PerformanceResourceTiming — one entry per fetched resource (fetch /
                                       // XHR / <link> / <script> / <img> …), sizes, initiatorType, the buffer
                                       // monotonicity + timeOrigin — the gate for the sub-ms clock
  'navigation-timing',                 // PerformanceNavigationTiming and Level 1's `performance.timing` /
                                       // `performance.navigation`: a document's own navigation, its load's steps
  'navigation-api',                    // HTML's Navigation API: `window.navigation`, its entries, the `navigate` event
                                       // and what `intercept()` makes of the navigations it is of
  'svg',                               // SELECTED files only (`SELECTED_FILES`): the SVG DOM's interfaces, and its
                                       // values — SVGPointList, SVGTransformList, SVGLength, SVGAngle … — live with
                                       // the attributes they reflect; and SVG's animation elements
  'css/css-font-loading',              // FontFace / FontFaceSet: CSS-connected faces, load(), ready, events
  'css/css-fonts',                     // SELECTED files only (`SELECTED_FILES`): the font matching algorithm
                                       // (CSS Fonts 4 §5.2) — which of a family's faces a weight, a slant and a
                                       // stretch take, by `@font-face` ranges and in what order — and the range
                                       // descriptors it reads. Reftests and testharness tests both.
  'FileAPI',                           // Blob / File / FileReader / createObjectURL — data API, no layout
  'html/dom',                          // IDL attribute REFLECTION (content attr <-> IDL prop) — the IDL
                                       // coverage gate only checks member EXISTENCE; this checks behaviour
  'html/webappapis/timers',            // setTimeout/setInterval/clearTimeout/clamp/ordering
  'html/webappapis/microtask-queuing', // queueMicrotask + microtask-checkpoint ordering
  'html/webappapis/dynamic-markup-insertion', // document.open / write / writeln / close and the script-created
                                       // parser they drive, innerHTML / outerHTML and the *HTMLUnsafe methods —
                                       // the input stream a page writes into
  'sanitizer-api',                     // setHTML / parseHTML, the `sanitizer` of the *HTMLUnsafe methods, and Sanitizer:
                                       // what a configuration keeps of a markup as it is parsed
  'html/webappapis/scripting/events',  // the HTML "event handler" algorithm — IDL/inline on-handler
                                       // reflection, compile-on-first-use + lexical scopes, listener
                                       // registration order, OnErrorEventHandler; validates the
                                       // registered-listener on-handler model (events.js setHandlerSlot)
  'html/semantics/interactive-elements', // <dialog> (show / showModal / close / requestClose / closedby /
                                       // returnValue / cancel), <details> (toggle, exclusive accordions),
                                       // <summary> activation and the command / commandfor invokers — DOM
                                       // and event surface the app suites' modals and disclosures ride on
  'html/semantics/popovers',           // the popover API: show / hide / toggle, the auto and hint lists, light
                                       // dismiss, popovertarget invokers, beforetoggle / toggle and their coalescing,
                                       // the popover focusing steps and focus restoration (positioning and rendering
                                       // subtests need layout the gate holds them to like any other)
  'close-watcher',                     // CloseWatcher and the close watcher manager its groups, user activation and
                                       // close requests share with dialogs and popovers
  'css/selectors',                     // SELECTED files only (`SELECTED_FILES`): :focus-visible and :focus-within, the
                                       // focus pseudo-classes HTML's focus model decides, and their support files; and the
                                       // `:has()` invalidation tests, what the style engine's relative selector
                                       // invalidation is held to
  'html/interaction/focus',            // HTML §6.6 focus: the focusing / unfocusing / focus update steps across
                                       // shadow trees and navigables, focusable areas, sequential navigation,
                                       // tabindex, autofocus, the focus fixup, hasFocus / activeElement
  'html/semantics/forms',              // form submission / constraint validation / FormData / input /
                                       // select / textarea / labels — the form-driven surface every app
                                       // suite exercises (layout-dependent widget-rendering subtests are
                                       // earned out-of-scope in wpt_out_of_scope.yml)
  'custom-elements',                   // customElements.define / upgrade / reactions (connected /
                                       // disconnected / adopted / attributeChanged) / form-associated CE +
                                       // ElementInternals — the custom-element lifecycle Turbo
                                       // (`<turbo-frame>` / `<turbo-stream>`) and every Web Component app
                                       // (Lit / Shoelace) ride on; the driver already models CE (sync
                                       // upgrade, attributeChangedCallback, reactions), so this validates
                                       // and hardens the contract FrameRedirector depends on. DOM/JS
                                       // surface, no layout.
  'xhr',                               // XMLHttpRequest — responseType / FormData upload / progress events /
                                       // timeout / abort / responseURL / headers — the request surface
                                       // Turbo / Rails-UJS / jQuery hammer; data API, no layout
  'fetch/api',                         // fetch() Request/Response/Headers/Body — the same request stack as
                                       // xhr (rack_fetch / CORS / body serialization / URL / redirects), so
                                       // the foundations hardened for xhr should pay off here for free
  'fetch/data-urls',                   // data: URL parsing (on the URL parser)
  'urlpattern',                        // URLPattern — its parser, canonicalization and matching; the patterns a
                                       // service worker's static router (`InstallEvent.addRoutes`) matches
                                       // requests by, so the objective bar for the engine behind both
  'fetch/h1-parsing',                  // HTTP/1 response-line / header parsing edge cases
  'fetch/content-length',              // a response's Content-Length: repeated values, a mismatch as a network error
  'html/semantics/document-metadata/the-meta-element', // <meta>: its pragmas — http-equiv=refresh (the shared declarative
                                       // refresh steps, declarative_refresh.rs), content-language, default-style — and names
  'fetch/metadata',                    // Fetch Metadata request headers (Sec-Fetch-Site / -Mode / -Dest / -User) of every
                                       // request kind — navigations, frames, forms, subresources, redirects, sandboxed and
                                       // opaque initiators — the request metadata browser.rb's navigation paths and
                                       // `rack_fetch` compute
  'html/semantics/scripting-1/the-script-element/module',            // module scripts (HTML §8.1.4): the module
  'html/semantics/scripting-1/the-script-element/import-attributes', // map, graph fetching, import() and its
  'html/semantics/scripting-1/the-script-element/json-module',       // import attributes, import.meta, and the
  'html/semantics/scripting-1/the-script-element/css-module',        // JSON / CSS / text module scripts — the
  'html/semantics/scripting-1/the-script-element/text-module',       // engine's module map (module_map.rs) and
  'html/semantics/scripting-1/the-template-element/template-for', // `<template for>`: what a stream's later templates put
                                       // in place of its processing instructions' markers (html/dom/partial-updates
                                       // held these while the feature was a proposal)
  'html/semantics/selectors/pseudo-classes', // SELECTED files only (`SELECTED_FILES`): the `switch` checkbox's, which
                                       // html/rendering/widgets held before
  'import-maps',                                                     // its import maps (import_map.rs)
  'cookies',                           // the cookie store (cookie_jar.rs): attributes, domain / path / prefix rules,
                                       // ordering, document.cookie, SameSite
  'html/webappapis/atob',              // base64 btoa/atob (binary-string round-trip)
  'html/webappapis/structured-clone',  // structuredClone — deep-clone of platform objects, no layout
  'webmessaging',                      // postMessage / MessageChannel / MessagePort / BroadcastChannel /
                                       // MessageEvent + cross-context structured-clone & transfer — the
                                       // channel every SPA (Mastodon, React/Vue) and iframe integration
                                       // hammers. Same-origin surface is in scope (we model MessageChannel
                                       // + Worker + structured-clone); cross-origin / multi-global subtests
                                       // that need the multi-origin subsystem earn out per rule 1.
  'input-events',                      // beforeinput / input InputEvent contract (inputType / data /
                                       // getTargetRanges) — the editing surface every rich-text editor
                                       // (Trix / ActionText / ProseMirror) depends on. The value-editing /
                                       // spinner-step / paste / execCommand input-event slices are all in
                                       // scope (DOM + Selection, no layout); only coordinate spinner / drag
                                       // hit-testing (needs a layout engine) earns out per rule 1
  'css/cssom',                         // CSSOM object model — CSSStyleDeclaration / CSSRule / insertRule /
                                       // cssRules / style serialization, backed by our css-tree cascade
                                       // engine; the pure-API slice of CSS (css/cssom-view is the
                                       // layout-dependent one and is deliberately NOT vendored)
  'html/canvas/element',               // 2D canvas context — the in-process software rasterizer (paths /
                                       // gradients / text / shadow / compositing / Path2D / AA)
                                       // measured against the harness tests. Pixel-exact-Chrome-AA / filter
                                       // / reftest cases earn out; the API + close-enough-pixel slice is in
                                       // scope. (offscreen/ mirrors this via OffscreenCanvas — added later.)
  'service-workers/service-worker',    // registration / lifecycle / messaging / fetch interception against
                                       // the real SW runtime; ships the FULL upstream test-helpers.sub.js
                                       // (service_worker_test & friends) plus committed local csim-* fixtures
  'service-workers/cache-storage',     // Cache Storage API (caches/Cache) — the origin-partitioned,
                                       // Ruby-backed store (cache-storage.js), visible from window + SW
                                       // isolates; the pure-API slice. cache-abort (unbounded streaming
                                       // fetch) is skip-listed; cache-storage-buckets earns out (Storage
                                       // Buckets subsystem)
  'html/browsers/windows',              // the windows a page opens and names (HTML §7.2-7.3): auxiliary
                                       // browsing contexts and their opener, browsing-context names and the rules
                                       // for choosing a navigable, noreferrer / noopener — R13's bar, with:
  'html/browsers/the-window-object',   // window.open / close / closed, named access on the Window
  'html/browsers/the-windowproxy-exotic-object', // the WindowProxy's [[Get]] / [[DefineOwnProperty]] / identity
  'html/browsers/history/the-location-interface', // Location: its members, assign / replace / reload, cross-origin
  'html/browsers/history/the-history-interface',  // History: length / state / go / pushState across documents
  'html/browsers/origin/cross-origin-objects',    // CrossOriginProperties: what another origin's Window and
                                       // Location expose, and the SecurityError for the rest
  'html/cross-origin-opener-policy',   // COOP: browsing context group switches, the policy a document of no headers
                                       // inherits, cross-origin isolation (coop.rs). Its reporting/ subtree is the
                                       // Reporting API's, not built yet: `EXCLUDED_PREFIXES`.
  'html/browsers/browsing-the-web/scroll-to-fragid', // HTML "scroll to the fragment": which element a fragment names, where it is
                                       // scrolled to in each writing mode, the focus it takes and `:target`
  'html/browsers/browsing-the-web/history-traversal', // what a traversal restores and fires: `popstate`, the scroll position
                                       // (persisted-user-state-restoration/), `hashchange`, `window.name`, an entry's document state
  'html/editing/the-hidden-attribute', // `hidden`, and `hidden=until-found` revealed by a fragment navigation (`beforematch`)
  'html/browsers/browsing-the-web/navigating-across-documents', // navigation: the initial about:blank, replace,
                                       // javascript: URLs, the source / target of a navigation
  'eventsource',                       // EventSource (HTML §9.2) — the server-sent events Mastodon and Turbo-ish
                                       // streaming apps hold open: the stream format, the connection's request
                                       // (CORS, credentials, Last-Event-ID), reconnection, and close(). The `.py`
                                       // handlers run through wpt_py_handler.py, every stream answered in
                                       // process by the runner's app.
  'websockets',                        // WebSocket client (RFC6455) — the same runtime Action Cable /
                                       // Turbo Streams ride on, validated against the spec's own send /
                                       // receive / close / close-code / protocol / binary tests. The runner
                                       // stands up an in-process RFC6455 server (wss:// routing + native
                                       // echo / pywebsocket-`_wsh.py` handlers); both the legacy `.htm`
                                       // slice and the modern `.any.js` are in scope.
                                       // WebSocketStream (stream/) is .tentative → out.
  'webstorage',                        // localStorage / sessionStorage — the Ruby-backed, origin-shared
                                       // Web Storage areas + the cross-window `storage` event (fired at the
                                       // OTHER same-origin documents on a change). Both the storage-event
                                       // `.html` tests and the `.window.js` API tests are in
                                       // scope. Storage partitioning earns out per rule 1.
  'WebCryptoAPI',                      // SubtleCrypto — digest / sign / verify / encrypt / decrypt / importKey /
                                       // exportKey / deriveBits / deriveKey / generateKey / wrapKey / unwrapKey,
                                       // the engine's (webcrypto.rs, on RustCrypto's primitives).
                                       // The crypto every auth stack (jose / OIDC / oidc-client-ts), Web Push
                                       // (Mastodon: ECDH + HKDF + AES-GCM), and Signal/E2E library rides on. All
                                       // `.https.any.js` — run via the synthesized window wrapper. Data
                                       // API, no layout. `.tentative` algorithms (Argon2 / cSHAKE / SHA-3 / Ed448
                                       // curve448 / AES-OCB / ML-KEM) auto-route out; getPublicKey / encap_decap /
                                       // supports are .tentative too.
  'css/css-logical',                   // The FLOW-RELATIVE properties — `margin-inline-start`,
                                       // `inset-block`, `border-end-end-radius`, the `*-block` /
                                       // `*-inline` shorthands — and which PHYSICAL edge each maps
                                       // to under a given `direction` / `writing-mode`. The driver
                                       // resolves that mapping for every box (cascade.js
                                       // `flowSides`), and nothing in the gate measured it: the
                                       // twenty Chrome-verified divergences the `direction`
                                       // increment fixed were all invisible here. Small tree, and
                                       // the objective bar for the RTL layout work.
  'html/rendering',                    // THE UA stylesheet, normatively: what a browser's own
                                       // default sheet must compute for every element, how a
                                       // REPLACED element is sized, and what a form WIDGET looks
                                       // like. Three quarters of it is reftests, which is why it
                                       // was not worth vendoring until the gate could run one; the
                                       // driver's own `uaDefault` / `DEFAULT_DISPLAY` / control
                                       // chrome tables were written against Chrome measurements
                                       // taken by hand, and this is the objective bar for them.
  'html/semantics/embedded-content/the-object-element', // <object> and <embed>: what their resource's type makes of
  'html/semantics/embedded-content/the-embed-element',  // them (a document of their own, an image, fallback content),
                                       // and the events that says so by.
  'html/semantics/embedded-content/the-iframe-element', // SELECTED files only (`SELECTED_FILES`): lazy loading —
  'html/semantics/embedded-content/the-img-element',    // what of a page's frames and images waits to near the viewport,
                                       // and what makes it begin before.
  'html/semantics/embedded-content/media-elements/track',      // a media element's text tracks: a <track>'s loading, its
  'html/semantics/embedded-content/media-elements/interfaces', // file's cues, which of them are current as the media
                                       // plays and seeks, their events, and the interfaces of it all.
  'webvtt/api',                        // …and WebVTT's own: VTTCue and VTTRegion, …
  'webvtt/parsing',                    // …and its parser, of a file and of a cue's text.
  'css/css-flexbox',                   // CSS Flexbox — the objective bar for the flex layout the driver
                                       // resolves on both axes (§9.7 bases / grow / shrink / the automatic
                                       // minimum / gaps / auto margins / justify / align). Vendored
                                       // HARNESS-ONLY (see below): the tree is ~2000 files and three
                                       // quarters of them are reftests, which compare rendered pixels and
                                       // are not something this driver can ever answer.
  'css/css-conditional/container-queries', // `@container` size and style queries, the container-relative units and the
                                       // update a query runs on (layout, then style again): what component CSS is
                                       // written with in place of media queries.
  'css/css-animations',                // `@keyframes` + `animation-*` — the timing model, the keyframe
  'css/css-transitions',               // cascade, the events, and the transition's own start / reverse /
                                       // cancel rules. The style engine runs both, on the driver's virtual
                                       // clock (`js/src/web-animations-engine.js`), and
                                       // until these were vendored the only thing measuring that was the
                                       // css-flexbox interpolation harness — which seeks with a negative
                                       // delay and so exercises exactly one point of the timing model.
  'web-animations',                    // The API the same model is reached through from script:
                                       // `element.animate` / `Animation` / `KeyframeEffect` /
                                       // `getAnimations`, plus the timing algorithms all three specs share.
                                       // Every motion library (motion-one, GSAP's WAAPI path, Turbo's view
                                       // transitions) drives animation through this rather than through CSS.
  'scroll-animations',                 // Scroll-driven animations: `animation-timeline`, `scroll()` and `view()`, the named
                                       // timelines and `timeline-scope`, `animation-range`, `ScrollTimeline` and
                                       // `ViewTimeline` — the content a page reveals, the header it shrinks and the
                                       // progress bar it fills as it is scrolled.
  'css/filter-effects',                // `filter` / `backdrop-filter`: the functions, the `<filter>` primitives, the
                                       // Backdrop Root, what they contain — reftests of the painter, mostly.
  'css/compositing',                   // `mix-blend-mode` / `background-blend-mode` / `isolation`.
  'css/css-masking',                   // `clip-path` and `mask`: painted, computed, hit-tested, interpolated.
  'css/css-shapes',                    // `shape-outside`, `shape-margin` and `shape-image-threshold`: the lines beside a float
                                       // of a shape, a box's or an image's, and the basic shapes' parsing and interpolation.
  'css/motion',                        // Motion Path 1: `offset-*` computed and interpolated, and the transform they make.
  'css/css-transforms',                // `transform` / `transform-origin` / `transform-box` /
                                       // `perspective` / `rotate` / `scale` / `translate`. The driver
                                       // reports a composed MATRIX for `transform` and resolves an origin
                                       // to used px, and NOTHING was measuring either: the whole gate
                                       // signal behind the origin work was two allowlist lines, and six
                                       // real bugs in it had to be found by review instead. Its geometry
                                       // half is reftests, which this gate renders (see the reftest
                                       // painter), so a transform that lands in the wrong place is visible
                                       // rather than merely un-asserted.
  'css/css-typed-om',                  // the Typed OM: the numeric values and their arithmetic, the
                                       // transform components, `parse()`, and the maps over each property
  'css/css-properties-values-api',     // Custom property registration: `CSS.registerProperty()` and `@property`,
                                       // and what a registered one computes, inherits and animates to
  'clipboard-apis',                    // The Clipboard API: the asynchronous clipboard, the cut / copy / paste
                                       // events and actions (clipboard.js, editing_commands.rs `commandGesture`).
  'html/editing/dnd',                  // HTML's drag and drop: the DataTransfer interfaces, the `draggable`
                                       // attribute, and the processing model a pointer's drag runs
                                       // (drag_and_drop.rs) — most of the directory is manual tests, which no
                                       // gate runs; what testdriver's actions can drag is what counts here.
  'editing/plaintext-only',            // contenteditable=plaintext-only, execCommand's text commands in it.
  'editing/whitespaces',               // White space an edit brings together (editing.rs `rebalance_space`).
  'editing/other',                     // The editing commands' shapes outside the data-driven tables: an editor's
                                       // own events, the empty inline left behind, a command in a text control.
  'editing/run',                       // The Editing draft's data-driven tables, command by command — the bar the
                                       // engine's commands (editing_commands.rs) are held to, however plain their
                                       // shape still is: most of its failures are the styling algorithm's backlog.
  'selection',                         // The Selection API — getSelection / addRange / collapse / extend /
                                       // setBaseAndExtent / containsNode / deleteFromDocument / the
                                       // selectionchange events: the cursor every rich-text editor
                                       // (ProseMirror / Tiptap / Trix) drives and reads back. Its caret /
                                       // drag / `modify` slices need line layout and hit-testing.
  'IndexedDB',                         // IndexedDB — databases, object stores, indexes, key ranges, cursors and
                                       // the transaction lifetime rules, on the in-process store idb.js keeps:
                                       // the client-side database an offline-capable app keeps. Data API, no
                                       // layout.
  'requestidlecallback',               // requestIdleCallback — idle periods the event loop starts when it has
                                       // nothing due (their deadline the next timer's, the next frame's, 50 ms
                                       // at most), and a callback's timeout: what a scheduler (React's, an
                                       // analytics batcher) defers its work to. No layout.
  'streams',                           // WHATWG Streams — ReadableStream / WritableStream / TransformStream, their
                                       // readers, writers, controllers, pipes, tees and queuing strategies: the
                                       // web-streams-polyfill the bindings wrap (streams.js), the body of every
                                       // fetch Response and Blob.stream(). Pure promise + microtask machinery, no
                                       // layout; `.any.js` throughout, run via the synthesized wrapper.
  'web-locks',                         // Web Locks — navigator.locks: named shared / exclusive locks every realm
                                       // and worker of an origin contends for, held across their event loops
                                       // (the engine's lock managers, web_locks.rs) — the coordination tabs of
                                       // one app (a sync engine, a leader election) rely on. No layout.
  'compression',                       // CompressionStream / DecompressionStream: the formats, corrupt, cut short and
                                       // trailing input, the chunks they take (compression_streams.rs). `.any.js`
                                       // throughout, no layout.
  'storage',                           // The Storage Standard's StorageManager: `navigator.storage.estimate()`,
                                       // `persist()` and `persisted()`, in windows and workers. No layout.
  'css/css-view-transitions',          // HARNESS-ONLY (below): `document.startViewTransition()` and the cross-document
                                       // transitions — the promises and their order, the pseudo-elements and their styles,
                                       // the types, what is captured, which Turbo and app code start where they exist.
  'css/css-ruby',                      // HARNESS-ONLY (below): ruby's properties, the line a ruby makes, where its
                                       // annotations go and how far they hang over the text beside them.
  'css/geometry',                      // DOMMatrix / DOMPoint / DOMRect / DOMQuad — the geometry interfaces
                                       // canvas transforms, Path2D.addPath and app code build on, and the
                                       // CSS transform list `new DOMMatrix(string)` parses.
  'css/css-scroll-anchoring',          // Scroll anchoring: the node a scroller keeps in view as layout above it
                                       // changes, `overflow-anchor`, the suppression triggers (scroll_anchoring.rs)
                                       // — what keeps a lazy frame growing above the fold from pushing the
                                       // content a test just scrolled to out of the viewport.
  'css/css-contain/content-visibility', // `content-visibility`: what a box that skips its contents measures, paints, hits and
                                       // answers, and when an `auto` one skips them.
  'css/css-sizing/contain-intrinsic-size', // `contain-intrinsic-size`: the size a box of size containment is given for its
                                       // contents', and the one it remembers of them (`auto`).
  'css/css-sizing/aspect-ratio',       // `aspect-ratio`: a box's preferred aspect ratio, a replaced element's
                                       // natural one overridden or kept (`auto`) — the box layout sizes an
                                       // `aspect-video` / `aspect-square` card from it. Reftests and
                                       // testharness tests both: the painter renders either.
  'wasm/serialization',                // a WebAssembly.Module / Memory through the structured clone: shared in
                                       // its agent cluster, a `messageerror` in another, refused for storage
                                       // (clone.rs `ModuleRule`) — what a worker pool (emscripten pthreads)
                                       // posts its module by. No layout.
  'wasm/webapi',                       // compileStreaming / instantiateStreaming: the response they take and its body
                                       // (wasm.rs). No layout.
  'css/css-grid',                      // HARNESS-ONLY (below): grid track sizing and placement, the grid items'
                                       // alignment and the grid's own computed values — the grid layout layout.rs
                                       // runs, measured against the tests that assert its numbers.
  'css/css-multicol',                  // Multi-column layout: the used column count and width, content broken across the
                                       // columns and balanced in them, `column-span`, `column-rule`, and a box's
                                       // fragments — the card walls and long lists `columns: 3` lays out. Mostly
                                       // reftests, which the painter renders.
  'css/css-break',                     // Fragmentation, of which multi-column layout's columns are the only fragmentainers here:
                                       // where a box, a table, a flex or a grid container breaks over them, what it leaves
                                       // there, and `box-decoration-break`.
  'css/css-anchor-position',           // Anchor positioning: `anchor()`, `anchor-size()`, `position-area`, the fallbacks a box
                                       // tries where it overflows and the anchor's scrolling and hiding it follows — where a
                                       // popover, a menu or a tooltip lands. Mostly reftests, which the painter renders.
  'css/css-pseudo',                    // SELECTED files only (`SELECTED_FILES`): `::first-line` and `::first-letter` — which
                                       // characters and which boxes they take, what they inherit and a script changing
                                       // the text under them. Mostly reftests, which the painter renders.
  'css/css-highlight-api',             // The CSS Custom Highlight API: `Highlight`, `CSS.highlights` and what `::highlight()` paints —
                                       // mostly reftests, which the painter renders.
  'css/css-box',                       // HARNESS-ONLY: margin / padding / `margin-trim`, their parsing, computed
                                       // values and used geometry.
  'css/CSS2',                          // HARNESS-ONLY: the CSS 2.1 suite's testharness slice — block formatting,
                                       // floats, positioning, tables, the box model's numbers (the suite itself is
                                       // eleven thousand reftests, a corpus to vendor deliberately, measured).
  'intersection-observer',             // IntersectionObserver: its thresholds, root margins and the intersection
                                       // rect the walk's geometry gives it, and when its notifications are queued.
  'resize-observer',                   // ResizeObserver: content / border / device-pixel boxes, the observation
                                       // depth loop and its error, the boxes the layout measures.
  'html/browsers/sandboxing',          // the `sandbox` attribute's flags on frames and the documents they make
                                       // (sandbox_flags), popups out of a sandbox and what they inherit.
  'preload',                           // `<link rel=preload>` / `modulepreload` / `prefetch`: the preload map, its
                                       // `as` destinations and matching, `onload` / `onerror` and Link headers.
  'fetch/http-cache',                  // the HTTP cache (RFC 9111): freshness, validation, Vary, invalidation —
                                       // what the driver's cache keeps and reuses across a session's loads.
  'trusted-types',                     // Trusted Types: policies, the default policy, the sinks' enforcement and its violations.
  'content-security-policy',           // CSP: the fetch, document and navigation directives, script and style, their
                                       // violation events and the delivery of their reports.
  'reporting',                         // the Reporting API: `Reporting-Endpoints`, ReportingObserver, and the report
                                       // collector (resources/report.py) the CSP and Fetch Metadata tests read theirs of.
  'paint-timing',                      // Paint Timing: the `first-paint` and `first-contentful-paint` entries, what is content.
  'x-frame-options',                   // X-Frame-Options (HTML §7.7): which documents may frame a response.
];

// Single test FILES the gate runs out of a directory not vendored whole — the rest of the directory is a
// tree of its own above (editing/run, editing/other, …) or not wanted. Each is vendored as it is and scanned
// as a test exactly as a tree's file is: the list goes to spec/wpt/WPT_VERSION beside the trees (a markup page, outside
// every tree — WptRunner checks both).
//   - editing/event.html: the `beforeinput` / `input` events execCommand fires, and which element they fire at.
//   - contenteditable/anchor-*.html: a link in an editing host, which html/semantics/forms held before.
const TEST_FILES = [
  'editing/event.html',
  'contenteditable/anchor-active-contenteditable.html',
  'contenteditable/anchor-contenteditable-navigate.html'
];

// Trees vendored HARNESS-ONLY: everything under `support/` plus the `.html` tests that actually
// include the harness. `css/css-flexbox` is 2000 files of which ~330 are testharness tests; the
// rest are reftests, and vendoring them would commit ~1600 more files. The runner CAN now run a
// reftest (it renders both sides through the painter and compares the images — see
// WptRunner#run_reftest), so this is a scope decision about corpus size and gate time, not an
// impossibility: flexbox's reftest slice is a backlog item to vendor deliberately, measured. When
// it is, sweep it per-file under a hard timeout the way the `.any.js` trees were swept: a reftest
// renders through `render_page`, which has none of the harness drain's step caps or force-timeout
// ladder, so a document that spins inside one event-loop frame hangs the gate. A tree listed here
// is still a normal entry in TREES: it is scanned for tests exactly like any other.
const HARNESS_ONLY_TREES = ['css/css-flexbox', 'css/css-grid', 'css/css-box', 'css/css-view-transitions', 'css/css-ruby', 'css/CSS2'];
// …of which these keep no `support/` either: css/CSS2's 1490 support files (6 MB of images and fonts in
// thirty directories) serve its reftests alone — its harness tests include nothing but /css/support/* — and so do
// css/css-ruby's.
const HARNESS_ONLY_WITHOUT_SUPPORT = ['css/CSS2', 'css/css-ruby'];

// Support-only trees: vendored whole so absolute-path includes (`/common/…`)
// resolve at serve time, but the runner does NOT scan them for test files.
// `html/canvas/resources` holds canvas-tests.js — the `_addTest` / `_assertPixel`
// harness every generated canvas test pulls in by absolute path. `images` holds
// the shared PNG/SVG fixtures (`/images/green.png`, …) that canvas drawImage /
// createPattern / <img>-decode tests fetch by absolute path.
// `cookies/resources` backs the SameSite service-worker tests (same-site-cookies.https
// pulls cookie-helper.sub.js + the set/drop/postToParent .py endpoints by absolute path);
// the tree is self-contained (helpers.py + the endpoint handlers). `cookies/samesite/
// resources` rides along: cookie-helper's resetSameSiteCookies drives its puppet.html.
// `interfaces` is the IDL every idlharness test fetches (`idl_test(['dom'], ['html'], …)` reads
// `/interfaces/dom.idl` and its dependencies): the interface objects, prototypes, members, descriptors and brand
// checks the IDL says, held against the page's — what the bindings generated from the same IDL must answer.
const SUPPORT_TREES = [
  'common',
  'editing/include',                   // editing/run's harness and the draft's own reference implementation…
  'editing/data',                      // …and its tables.
  'html/browsers/browsing-the-web/resources', // navigating-across-documents' `../resources/helpers.js`
  // The windows other suites open, navigate and drive from outside: history-traversal's document-state, the history
  // interface's, the back/forward cache files of IndexedDB, web-locks and websockets.
  'html/browsers/browsing-the-web/remote-context-helper/resources',
  'html/browsers/browsing-the-web/back-forward-cache/resources',
  'html/canvas/resources',
  'images',
  'fonts',
  'cookies/resources',
  'cookies/samesite/resources',
  'interfaces',
  'wasm/jsapi'                         // wasm/webapi's module builder and its instance assertions
];
// Individual support files (outside the vendored trees) that tests include via
// `<script src>`. Kept across re-vendoring so local includes resolve.
// `html/resources/common.js` provides newHTMLDocument / newRenderedHTMLDocument
// / HTML5_ELEMENTS / HTML5_SHADOW_DISALLOWED_ELEMENTS used pervasively by the
// shadow-dom/untriaged suite and gethtml/attachShadow tests.
// `pointerevents/pointerevent_support.js` provides getEvent() and pointer
// helpers that html/semantics/forms/the-label-element click-forwarding tests
// pull in via an absolute `<script src>`; it is self-contained (no further
// includes) and not scanned as a test (pointerevents is not in TREES).
// The two `…/resources/common.js` executor helpers define the cross-context
// orchestration primitives (importScript / newPopup / newIframe) that the
// FileAPI/BlobURL/cross-partition* tests pull in by absolute path on top of
// the vendored common/dispatcher framework; neither tree is in TREES.
const SUPPORT_FILES = [
  'storage/buckets/resources/util.js', // the bucket tests' helper (left out below), which storage/estimate-indexeddb loads
  'wasm/incrementer.wasm',            // the module wasm/webapi fetches
  'html/resources/common.js',
  'html/semantics/interfaces.js',     // the element interfaces by name: html/editing/dnd's `draggable` reflection
  // The module script trees' handler in their parent directory (whose classic script tests we don't vendor): a module
  // served with a given Content-Type.
  'html/semantics/scripting-1/the-script-element/serve-with-content-type.py',
  'html/semantics/scripting-1/the-script-element/external-script-utf8.js',      // module/charset-0*: served through
  'html/semantics/scripting-1/the-script-element/external-script-windows1250.js', // serve-with-content-type.py
  // dom/nodes/insertion-removing-steps' meta-referrer test reads the Referer its fetches carried through this echo
  // handler, from a tree we don't vendor (its other tests are of base URLs).
  'html/infrastructure/urls/terminology-0/resources/echo-referrer-text.py',
  'loading/resources/dummy.js',        // what html/dom/render-blocking's written scripts keep the parser waiting for
  'pointerevents/pointerevent_support.js',
  'html/cross-origin-embedder-policy/credentialless/resources/common.js',
  'html/cross-origin-embedder-policy/resources/script-factory.js',
  'html/anonymous-iframe/resources/common.js',
  // The CSS value-test helpers: `test_valid_value` / `test_computed_value` /
  // `test_shorthand_value` / `test_interpolation` / `assert_inherited`. The css-flexbox
  // parsing/ + animation/ + balance/ slices are written entirely in terms of them (41 files,
  // every one of which generated NOTHING without them), and they are pure CSS-value tests —
  // the cascade engine's own surface, no layout involved. Self-contained on top of testharness.
  'css/support/parsing-testcommon.js',
  'css/support/computed-testcommon.js',
  'css/support/shorthand-testcommon.js',
  'css/support/interpolation-testcommon.js',
  'css/support/inheritance-testcommon.js',
  // …and the numeric-comparison helper, without which `transform-with-sign-function.html` loads,
  // completes, and reports ZERO subtests — a file that counts as green while asserting nothing,
  // which is the one failure mode this gate cannot see by itself.
  'css/support/numeric-testcommon.js',
  // The layout oracle every CSS layout suite is written against: `checkLayout()` turns an
  // element's `data-expected-width` / `-height` / `data-offset-x` / `-y` annotations into
  // testharness subtests. 220 of the 368 vendored css-flexbox tests include it by absolute path —
  // without it they load, silently generate NO subtests, and "complete" green, which is worse
  // than failing. It is self-contained on top of testharness.
  'resources/check-layout-th.js',
  // idlharness: without it every `idlharness.*` test loads, generates NO subtests, and completes green — the IDL
  // surface, the one thing those files test, measured by nothing. Its parser is ALIASED_FILES' WebIDLParser.js.
  'resources/idlharness.js',
  // …and the helpers tests load by absolute path from a tree we don't vendor, or not whole: without its own a test throws
  // as it starts, or reports no subtest at all.
  'compat/green-ref.html',
  'cookiestore/resources/cookie_helper.py',
  'cors/support.js',
  'css/css-easing/testcommon.js',
  'css/css-fonts/resources/vs/MPLUS1-Regular_without-cmap14-subset.ttf',
  'css/css-fonts/resources/vs/NotoColorEmoji-Regular_subset.ttf',
  'css/css-fonts/resources/vs/NotoEmoji-Regular_subset.ttf',
  'css/css-fonts/resources/vs/NotoEmoji-Regular_without-cmap14-subset.ttf',
  'css/css-fonts/resources/vs/NotoSansJP-Regular_with-cmap14-subset.ttf',
  'css/css-fonts/resources/vs/NotoSansMath-Regular_without-cmap14-subset.ttf',
  'css/css-fonts/resources/vs/STIXTwoMath-Regular_with-cmap14-subset.ttf',
  'css/css-fonts/support/css/variation-sequences.css',
  'css/css-images/image-orientation/support/exif-orientation-3-lr-pre-rotated.jpg',
  'css/css-images/image-orientation/support/exif-orientation-3-lr.jpg',
  'css/css-images/image-orientation/support/exif-orientation-7-rl.jpg',
  'css/css-images/image-orientation/support/exif-orientation-8-llo.jpg',
  'css/css-pseudo/support/highlights.css',
  'css/css-scroll-snap/support/common.js',
  'css/cssom-view/support/scroll-behavior.js',
  'css/support/color-testcommon.js',
  'element-timing/resources/multiple-redirects.py',
  'element-timing/resources/progressive-image.py',
  'element-timing/resources/square100.png',
  'fetch/compression-dictionary/resources/compressed-data.py',
  'fetch/compression-dictionary/resources/compression-dictionary-util.sub.js',
  'fetch/compression-dictionary/resources/register-dictionary.py',
  'fetch/connection-pool/resources/network-partition-key.py',
  'fetch/content-type/resources/content-type.py',
  'fullscreen/trusted-click.js',
  'html/semantics/document-metadata/the-link-element/stylesheet.py',
  'html/semantics/embedded-content/the-img-element/resources/image-and-stash.py',
  'html/semantics/interestfor/resources/invoker-utils.js',
  'html/semantics/resources/controlled-response.py',
  'html/semantics/resources/resource-test-helpers.js',
  'html/semantics/scripting-1/the-script-element/module-fetch-tester.py',
  'html/semantics/scripting-1/the-script-element/resources/bom-utf-16be.js',
  'html/semantics/scripting-1/the-script-element/resources/bom-utf-16le.js',
  'html/semantics/scripting-1/the-script-element/resources/bom-utf-8.js',
  'html/semantics/scripting-1/the-script-element/resources/load-error-events-helpers.js',
  'html/semantics/scripting-1/the-script-element/resources/load-error-events.py',
  'html/semantics/scripting-1/the-script-element/serve-custom-response.py',
  'html/syntax/parsing/resources/common.js',
  'html/syntax/parsing/resources/template.js',
  'html/user-activation/resources/utils.js',
  'mathml/support/mathml-fragments.js',
  'mimesniff/mime-types/resources/mime-types-minimized.json',
  'mimesniff/mime-types/resources/mime-types.json',
  'page-visibility/resources/window_state_context.js',
  'permissions-policy/resources/permissions-policy-clipboard-read.html',
  'permissions-policy/resources/permissions-policy-clipboard-write.html',
  'permissions-policy/resources/permissions-policy.js',
  'resources/SVGAnimationTestCase-testharness.js',
  'resources/accesskey.js',
  'resources/out-of-scope-test.js',
  'resources/sriharness.js',
  'speculation-rules/prerender/resources/utils.js',
  'speculation-rules/resources/utils.js',
  'subresource-integrity/crossorigin-anon-style.css',
  'subresource-integrity/crossorigin-creds-style.css',
  'subresource-integrity/crossorigin-ineligible-style.css',
  'subresource-integrity/image.png',
  'subresource-integrity/script.js',
  'subresource-integrity/sri-test-helpers.sub.js',
  'subresource-integrity/style.css',
  'svg/linking/scripted/testcommon.js',
  'svg/resources/svg-tags.js',
  'svg/resources/svg-transform-equals.js',
  'visual-viewport/viewport_support.js',
  'wasm/resources/load_wasm.js',
  'workers/modules/resources/static-import-remote-origin-script-worker.sub.js',
  'workers/resources/import-remote-origin-empty-worker-script.sub.js',
  'worklets/resources/import-remote-origin-empty-worklet-script.sub.js',
  'resources/blank.html',               // what the <object> / <embed> tests navigate theirs to; …
  'html/semantics/embedded-content/resources/common.js',        // the lazy loading tests' promises
  'html/semantics/embedded-content/resources/should-load.html', // …and what they load, or are not to
  'html/semantics/embedded-content/resources/should-not-load.html',
  'html/semantics/embedded-content/resources/not-embeddable.html',
  'html/semantics/embedded-content/resources/not-embeddable.html.headers',
  // service-workers fetch-request-redirect / fetch-canvas-tainting-video load
  // getAudioURI()/getVideoURI()'s /media/sound_5.* and fetch-access-control.py's
  // /media/movie_5.* — vendor the four small files, not the whole media tree.
  'media/sound_5.mp3',
  'media/sound_5.oga',
  'media/movie_5.mp4',
  'media/movie_5.webm',
  // The shared CSS references that vendored REFTESTS point at by absolute path.
  // The css/ reference library is otherwise not vendored, and a reftest whose
  // reference is missing can only be reported as a failure — see
  // WptRunner#run_reftest.
  'css/reference/blank.html',
  'css/reference/green.html',
  'css/reference/nothing.html',
  'css/reference/ref-filled-green-100px-square-only.html',
  'css/reference/ref-filled-green-100px-square.xht',
  'css/reference/ref-filled-green-200px-square.html',
  'css/reference/ref-filled-greenish-100px-square.html',
  'css/reference/pass_if_square_96px_black.html',
  'css/reference/pass_if_pass_below.html',
  'css/reference/pass_if_letter_uppercase.html',
  'svg/struct/reftests/reference/green-100x100.html', // svg/coordinate-systems/viewBox-baseVal-change-invalid.html's …
  'svg/embedded/reference/green-rect-100x100.svg',    // … and svg/animations/'s
  'css/support/60x60-green.png',
  'css/support/cat.png',
  // The class libraries css/css-grid's harness tests are written in: `grid.css` (`.grid` is `display: grid`, the
  // `firstRowFirstColumn` / `sizedToGridArea` placements, `directionRTL`), `alignment.css` (`alignSelfCenter`,
  // `justifyContentEnd`, …) and the keyword-size classes. Without them 165 grid tests lay out a stack of BLOCKS and
  // fail against the grid's figures, which reads as a grid gap when it is a manifest gap — and a few PASS by accident.
  // The two images are ones its `<img>` items load.
  'css/support/grid.css',
  'css/support/alignment.css',
  'css/support/width-keyword-classes.css',
  'css/support/height-keyword-classes.css',
  'css/support/1x1-lime.png',
  'css/support/blue-100.png',
  // What css/cssom's StyleSheet-properties links and html/rendering's image sizing loads.
  'css/support/1x1-green.png',
  'css/support/a-green.css',
  'css/support/b-green.css',
  'css/support/c-red.css',
  // html/rendering pulls these two by absolute path: an image one of its replaced-element
  // reftests renders, and the cross-document stash the details/text-fragment test posts through.
  'css/css-sizing/aspect-ratio/support/100x100-green.png',
  'scroll-to-text-fragment/stash.js',
  // html/rendering's video sizing tests build these URLs in JS (`getVideoURI('/media/2x2-green')`),
  // so no `src` scan finds them: without the files their subtests can only fail, which reads as a
  // driver gap when it is a manifest gap.
  'media/2x2-green.mp4',
  'media/2x2-green.webm',
  'media/white.mp4',
  'media/white.webm',
  // …and input type=image's reftests this image.
  'media/poster.png',
  'media/1x1-green.png',
  'media/A4.webm',
  // The text track tests' media, whose URLs they build in JS too, and the tracks of its CORS tests.
  'media/counting.mp4',
  'media/counting.webm',
  'media/test.mp4',
  'media/test.webm',
  'media/foo-no-cors.vtt',
  'media/foo.vtt',
  'media/foo.vtt.headers',
  'media/test-av-384k-44100Hz-1ch-320x240-30fps-10kfr.webm'   // (what compression/compression-output-length compresses)
  // NOTE: service-workers/service-worker (vendored above) ships the FULL upstream
  // test-helpers.sub.js — `service_worker_test` and friends run against the real SW runtime.
  // The hand-written minimal helper that used to live at that path (with_iframe only, while SW
  // tests were meant to abort) is gone; webmessaging/broadcastchannel and the SW subtests in
  // FileAPI / fetch/api all include the upstream helper now. The tree also hosts committed
  // local `csim-*` fixtures (SW round-trip regression guards) — `cleanTree` preserves those.
];

// Files the WPT server serves under a name of its own (tools/serve aliases): vendored at the served path from the
// path in the tree. `/resources/WebIDLParser.js` is webidl2, which idlharness tests include by the served name.
// `/media/movie_300.webm`, of five megabytes, is the five-second one: what asks for it asks its origin, not its length.
const ALIASED_FILES = {
  'resources/WebIDLParser.js': 'resources/webidl2/lib/webidl2.js',
  'media/movie_300.webm':      'media/movie_5.webm'
};

// Runs git on the clone, with none of the user's configuration: the fetch is anonymous, and says nothing of who makes it.
function git(args, options = {}) {
  return execFileSync('git', ['-C', CLONE, ...args], {
    env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_SYSTEM: '/dev/null', GIT_TERMINAL_PROMPT: '0' },
    maxBuffer: 2 ** 31 - 1,
    stdio: ['pipe', 'pipe', 'inherit'],
    ...options
  });
}

function has(sha) {
  try {
    git(['cat-file', '-e', `${sha}^{commit}`], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}

// The commit `ref` names, its files in the clone.
async function fetchCommit(ref) {
  await mkdir(CLONE, { recursive: true });
  git(['init', '--quiet', '--bare', '.']);
  if (/^[0-9a-f]{40}$/.test(ref) && has(ref)) return ref;
  console.error(`Fetching ${ref}…`);
  git(['fetch', '--quiet', '--depth', '1', REPO, ref]);
  return git(['rev-parse', 'FETCH_HEAD']).toString().trim();
}

// Trees vendored in part: the files a predicate keeps — the tree's own tests it names, and its top-level `support/`.
// `css/selectors` is a thousand files of every selector; the ones the focus model decides are vendored with it
// (html/interaction/focus), and the `:has()` invalidation tests with the relative selector invalidation, the rest a
// backlog to vendor deliberately. `css/css-fonts` is 2500 files, most of them reftests of glyph rendering: the font
// matching tests (`matching/`, and the ones of `variations/` and the top level that hold a family's faces against a
// weight, a slant or a stretch) with the fonts they load, and the keyword lists css/cssom's font-family-serialization
// test reads from its `support/`. `css/css-shadow` (css-scoping's tests, renamed) is the rest of shadow-tree styling,
// a backlog of its own: `::part()`'s tests and the `:host:has()` ones. Of the `<iframe>`'s and the `<img>`'s, the lazy
// loading tests and what they load.
const SELECTED_FILES = {
  'css/selectors': (path) => /^css\/selectors\/(focus-visible|focus-within)[^/]*$/.test(path)
    || /^css\/selectors\/invalidation\/has-[^/]*$/.test(path)
    || path.startsWith('css/selectors/support/'),
  'css/css-fonts': (path) => path.startsWith('css/css-fonts/matching/')
    || /^css\/css-fonts\/variations\/(at-font-face-font-matching|at-font-face-descriptors|font-weight-matching)\.html$/.test(path)
    || /^css\/css-fonts\/variations\/resources\/csstest-weights-[^/]*\.ttf$/.test(path)
    || /^css\/css-fonts\/font-face-(range-order|style-normal)\.html$/.test(path)
    || path === 'css/css-fonts/support/font-family-keywords.js',
  'svg': (path) => path.startsWith('svg/types/scripted/')
    || path.startsWith('svg/animations/')
    || path === 'svg/idlharness.window.js'
    || /^svg\/coordinate-systems\/(svgtransformlist-replaceitem|viewBox-baseVal-change-invalid)\.html$/.test(path)
    || /^svg\/geometry\/svg-(baseval-in-display-none|length-convert-to-percentage-precision)\.html$/.test(path)
    || path === 'svg/painting/scripted/SVGMarkerElement-orientType-synchronization.html'
    || /^svg\/scripted\/(text|tspan)-[^/]*\.svg$/.test(path),
  'html/semantics/selectors/pseudo-classes': (path) => /\/input-checkbox-switch[^/]*$/.test(path),
  'html/semantics/embedded-content/the-iframe-element': (path) => /lazy/.test(path)
    || /\/(resources\/(empty|subframe|subframe-post-msg|unload-reporter)\.html|support\/blank\.htm)$/.test(path),
  'html/semantics/embedded-content/the-img-element': (path) => /lazy/.test(path)
    || /\/(image\.png|resources\/(green\.png|image\.png|newwindow\.html|referrer-checker-img\.py)|support\/relevant-mutations\.js)$/.test(path),
  'css/css-pseudo': (path) => /^css\/css-pseudo\/(((reference|crashtests)\/)?(chrome-)?first-(letter|line)-|input-textarea-ref)[^/]*$/.test(path),
  'css/css-shadow': (path) => path.startsWith('css/css-shadow/part/') || /^css\/css-shadow\/host-has-[^/]*$/.test(path)
};

// Parts of a vendored tree left out for now, with what brings them back. html/cross-origin-opener-policy/reporting/ is
// backlog: HTML's "Queue a violation report" is normative, and the Reporting API it reports through is not built.
// css/css-anchor-position/container-queries/ holds the tests of css-anchor-position-2, a draft of `container-type: anchored`
// that Chrome alone ships (measured 2026-12-26): once a second engine has it. storage/buckets/ holds the Storage Buckets
// API's, a WICG proposal Chrome alone ships: once it is a standard.
const EXCLUDED_PREFIXES = [
  'html/cross-origin-opener-policy/reporting/',
  'storage/buckets/',
  'css/css-anchor-position/container-queries/'
];

// Every file of the commit, listed once: the trees are picked out of it.
function listFiles(sha) {
  return git(['ls-tree', '-r', '-z', '--name-only', sha]).toString().split('\0').filter(Boolean);
}

function filesOf(files, tree) {
  return files
    .filter((path) => path.startsWith(`${tree}/`))
    .filter((path) => !EXCLUDED_PREFIXES.some((prefix) => path.startsWith(prefix)))
    .filter((path) => SELECTED_FILES[tree]?.(path) ?? true);
}

// Each path's bytes at the commit, a batch of them in memory at a time.
const BATCH = 2000;
function* read(sha, paths) {
  for (let start = 0; start < paths.length; start += BATCH) {
    const batch = paths.slice(start, start + BATCH);
    const out = git(['cat-file', '--batch'], { input: batch.map((path) => `${sha}:${path}\n`).join('') });
    let at = 0;
    for (const path of batch) {
      const eol = out.indexOf(10, at);
      const header = out.toString('utf8', at, eol);
      const size = Number(/ blob (\d+)$/.exec(header)?.[1] ?? NaN);
      if (Number.isNaN(size)) throw new Error(`${path}: ${header}`);
      yield [path, out.subarray(eol + 1, eol + 1 + size)];
      at = eol + 1 + size + 1;
    }
  }
}

// Is this path inside a HARNESS_ONLY tree, and if so is it one of the files we keep? Support
// files ride along whole (they are what the tests include); everything else has to be an `.html`
// carrying the harness: a fact about the file's content, not its name.
function inHarnessOnlyTree(path) {
  return HARNESS_ONLY_TREES.some((t) => path === t || path.startsWith(`${t}/`));
}
function keepInHarnessOnlyTree(path, buf) {
  const segments = path.split('/');
  if (segments.includes('support') || segments.includes('resources')) {
    return !HARNESS_ONLY_WITHOUT_SUPPORT.some((t) => path.startsWith(`${t}/`));
  }
  if (!/\.(html|htm|xht|xhtml|xml|svg)$/i.test(path)) return false;
  // The same names `WptRunner.test_files` rejects, rejected here too, so a file it would never
  // visit is never committed either.
  // (…its type flag what comes after the last `-` up to the first `.`, as sourcefile.py reads it: `-manual.https.html`)
  if (/-(ref|notref|manual)(\.[^/.]+)*\.(html|htm|xht|xhtml|xml|svg)$/i.test(path)) return false;
  // A `<script src="/resources/testharness.js">` element, as WPT's manifest and `WptRunner#harness_files` ask — not
  // the text, which a page about the harness shows too. The same pattern as WptRunner::TESTHARNESS_SCRIPT: keep the two
  // alike.
  return /<(?:[\w.-]+:)?script\b[^>]*\ssrc\s*=\s*["']?\/resources\/testharness\.js["'\s>]/i.test(buf.toString('latin1'));
}

async function writeVendored(path, buf) {
  const dest = join(OUT, path);
  await mkdir(dirname(dest), { recursive: true });
  await writeFile(dest, buf);
}

// Remove a vendored tree, PRESERVING locally-authored `csim-*` files — hand-written regression
// guards committed inside otherwise-vendored trees (e.g. the service-worker round-trip
// fixtures) — the same way resources/testharnessreport.js is preserved above. Directories left
// non-empty by a surviving fixture are kept.
async function cleanTree(dir) {
  let entries;
  try {
    entries = await readdir(dir, { withFileTypes: true });
  } catch {
    return; // tree doesn't exist yet
  }
  for (const ent of entries) {
    const p = join(dir, ent.name);
    if (ent.isDirectory()) await cleanTree(p);
    else if (!ent.name.startsWith('csim-')) await rm(p, { force: true });
  }
  try {
    await rmdir(dir);
  } catch {
    // non-empty (a csim-* fixture survived) — keep it
  }
}

async function main() {
  const sha = await fetchCommit(REF);
  console.error(`Vendoring web-platform-tests @ ${sha}`);

  // LIST FIRST, clean second: what is missing upstream fails before anything here is deleted.
  // (…every tree, or the ones named on the command line — a tree newly added to TREES vendored without
  // the others; the harness and SUPPORT_FILES come along either way, a SUPPORT_TREES entry only when
  // named. At the pin only: WPT_VERSION records one commit for every tree.)
  const all = [...TREES, ...SUPPORT_TREES];
  const named = process.argv.slice(2);
  const unknown = named.filter((tree) => !all.includes(tree));
  if (unknown.length) throw new Error(`not in TREES or SUPPORT_TREES: ${unknown.join(', ')}`);
  if (named.length && sha !== PINNED) throw new Error('a subset of the trees is vendored at the pinned commit only');
  const trees = named.length ? named : all;

  const files = listFiles(sha);
  const paths = [];
  for (const tree of trees) {
    const own = filesOf(files, tree);
    if (!own.length) throw new Error(`${tree}: no file of it at ${sha} — moved, or gone`);
    console.error(`  ${tree}: ${own.length} files`);
    paths.push(...own);
  }
  const single = ['resources/testharness.js', ...SUPPORT_FILES, ...TEST_FILES];
  const known = new Set(files);
  const missing = [...single, ...Object.values(ALIASED_FILES)].filter((path) => !known.has(path));
  if (missing.length) throw new Error(`not at ${sha}: ${missing.join(', ')}`);
  paths.push(...single);

  // Clean the vendored trees (but keep our committed resources/testharnessreport.js).
  for (const tree of trees) {
    await cleanTree(join(OUT, tree));
  }
  await rm(join(OUT, 'resources', 'testharness.js'), { force: true });
  for (const served of Object.keys(ALIASED_FILES)) await rm(join(OUT, served), { force: true });

  let skipped = 0;
  for (const [path, buf] of read(sha, paths)) {
    if (inHarnessOnlyTree(path) && !keepInHarnessOnlyTree(path, buf)) skipped++;
    else await writeVendored(path, buf);
  }
  const served = Object.entries(ALIASED_FILES);
  for (const [from, buf] of read(sha, served.map(([, from]) => from))) {
    await writeVendored(served.find((entry) => entry[1] === from)[0], buf);
  }
  console.error(`  ${paths.length - skipped} files written`);
  if (skipped) console.error(`  ${skipped} reftest/unused files left out (harness-only trees)`);

  // Fixtures a vendored in-scope test imports by a FIXED relative name that is ABSENT from the WPT
  // tree. Written AFTER the trees + cleanTree so a re-vendor recreates them: cleanTree spares only
  // `csim-*` names, and these names are fixed by the importing test, so they can't take that prefix.
  // Trivial no-op scripts (matching the sibling `resource-timing/resources/empty.js`).
  for (const [rel, content] of Object.entries(LOCAL_FIXTURES)) {
    await writeVendored(rel, content);
  }
  console.error(`  ${Object.keys(LOCAL_FIXTURES).length} local fixtures written (absent upstream)`);

  await writeFile(
    join(OUT, 'WPT_VERSION'),
    `${sha}\nweb-platform-tests/wpt\ntrees: ${TREES.join(', ')}` +
      `\ntest files: ${TEST_FILES.join(', ')}` +
      `\nharness-only trees: ${HARNESS_ONLY_TREES.join(', ')}` +
      `\nselected-file trees: ${Object.keys(SELECTED_FILES).join(', ')}` +
      `\nsupport: ${SUPPORT_TREES.join(', ')}, resources/testharness.js, ${SUPPORT_FILES.join(', ')}` +
      `\naliased: ${Object.entries(ALIASED_FILES).map(([served, from]) => `${served} (${from})`).join(', ')}\n`
  );
  // A file of a list it has gone from, or one put here by hand, would never be brought up to date.
  if (!named.length) {
    const kept = new Set([...paths, ...Object.keys(ALIASED_FILES), ...Object.keys(LOCAL_FIXTURES), ...LOCAL_FILES, 'WPT_VERSION']);
    const strays = (await readdir(OUT, { recursive: true, withFileTypes: true }))
      .filter((ent) => ent.isFile() && !ent.name.startsWith('csim-'))
      .map((ent) => relative(OUT, join(ent.parentPath, ent.name)))
      .filter((path) => !kept.has(path));
    if (strays.length) console.error(`In spec/wpt, and in none of the lists here (list or delete them): ${strays.join(', ')}`);
  }
  console.error(`Done. Pinned SHA written to spec/wpt/WPT_VERSION.`);
  console.error(`Next: bundle exec ruby script/regen_wpt_expected_failures.rb  # refresh the allowlists`);
}

// Only when RUN, never when imported. `main()` deletes every vendored tree before it downloads,
// so a module that merely wants the lists (a reviewer reconstructing WPT_VERSION, a future
// script reusing TREES) used to wipe spec/wpt as a side effect of `import`.
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
