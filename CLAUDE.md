# capybara-simulated — engineering principles

This driver runs Capybara tests in-process, in V8 driven through rusty_racer.
The DOM's nodes live in a Rust arena (`ext/csim_native/src/dom.rs`) behind JS
bindings (`lib/capybara/simulated/js/src/`, bundled to `js/bridge.bundle.js`);
the style engine (stylo, `style.rs`) styles the page and the Rust walk lays it
out (`walk.rs` builds the records from the computed styles, `layout.rs` lays
them out). The codebase has a few load-bearing rules; deviations have
repeatedly cost us regressions or paint us into a corner.

The Ruby side supports Ruby 3.3, so name block parameters (`{|x| … }`): the
implicit `it` is Ruby 3.4+, and on 3.3 it raises only when the block runs.

## 1. Spec conformance is the bar; where both engines depart from it, they win

This driver exists to run real app suites in-process, so it has to
behave like a real browser. The **primary, objective correctness bar is
spec conformance**, measured by the vendored web-platform-tests gate
(`spec/wpt_gate/`, defined in `spec/support/wpt_gate.rb` — the same tests
Chromium / Firefox hold themselves to). Fix the spec contract and every
library built on it works for free. What a test wants to know, though, is
what a real browser does with the page: where Chrome and Firefox both do
something else than the spec's text, follow them ("When the spec and the
engines disagree", below).

The app suites (Avo / Discourse / Forem / Redmine / Mastodon) are the
**integration check and regression early-warning** — they catch
real-world breakage WPT can't: library interaction, ordering across many
APIs, the actual workflows the driver exists for. But they are **not a
frozen-behavior contract**. Keeping every existing app test green with no
changes is *not* a goal. When spec conformance conflicts with a behavior
an app test happened to rely on and the browsers don't share, favor the
spec: make the driver spec-correct and update the test. Do **not** grow a
driver hack to preserve a quirk (that's rule 2), and don't spend effort
chasing driver-dependent edge cases just to lift a green count.

This is what lets us make foundational pieces more spec-faithful even
when it shifts app-test timing — e.g. the event loop and its timer
ordering (`ext/csim_native/src/timers.rs`).

### In scope vs out of scope

Out-of-scope status is **earned by showing why a subtest can't be
satisfied**, never assumed because a fix looks like work. The default is
**in scope**. A subtest is out of scope (allowlisted / skipped, *not* a
driver bug) only when one of these holds:

1. **It needs a subsystem we deliberately don't model.** A *rendering*
   engine — glyph SHAPING (kerning, ligatures, the line-BREAKING
   algorithm) — a real async
   runtime, or legacy-multibyte / Unicode-version-tied
   encoding tables (ISO-2022-JP & friends; the *residual* IDNA cases where
   the `idna` crate diverges from the WPT reference — **not IDNA wholesale**: see
   the in-scope note below).
2. **It's a spec edge no real browser-built library or app depends on,
   AND satisfying it would require a library-shaped hack (rule 2) or a
   *measured* performance regression (rule 3).** Examples: attribute /
   property names around the 2³² index boundary; `Object.freeze` on a
   platform exotic object.
3. **The test holds text the spec has since WITHDRAWN, and the current
   draft says the opposite.** The current draft wins over a stale test,
   as it does over a single engine. The reason must quote both texts, so
   the entry can be re-checked when the test is updated. "It's only a draft" is
   no argument either way: most CSS specs never leave Working Draft, and
   the latest draft is the spec. Example: css-transitions inherited
   transitions — the 2013 WD's "must not start a transition" vs the
   current WD / ED §3 "both transitions will run" (Firefox);
   `properties-value-inherit-001/003` `events` subtests.
4. **Chrome and Firefox both fail it, doing the same thing**, and the driver
   does what they do ("When the spec and the engines disagree", below). The
   reason quotes the spec's text and gives both engines' answers and the
   versions they were measured in. A test both fail in different ways is case
   5's or in scope; one both fail for want of the feature is in scope as any
   other, unless the user has ruled that feature out: `mask-border-*` (2026-12-26); `DataCue`, `AudioTrack(List)`,
   `VideoTrack(List)` and text tracks out of a media file (2026-12-27); layout and
   animation worklets (2026-12-30), none of which either ships; paint
   worklets (2026-12-30), Chrome's alone; and a colour input's `alpha` (2026-12-30), until one of them ships it: a page
   would submit another value here than in either; and, until one ships it, each feature that neither has (those the tests of
   2026-12-29 brought, 2026-12-30; those of older tests, 2026-12-31; `NEITHER_SHIPS` in `script/regen_wpt_expected_failures.rb`
   names them, with what each engine answered): the `switch` checkbox, the `filter()` image function, the statement form of
   `@property`, `matchContainer()`, `extended` canvas tone mapping, `link-parameters`, `half-border-box`, the options bag of the
   `WebSocket` constructor, the `features`, `variations` and `palettes` of a `FontFace` and the like. One either engine has is in scope.
5. **Chrome and Firefox differ, and the test contradicts the spec's CURRENT
   text**, which decides then ("When the spec and the engines disagree", below)
   and which the driver does (ruled 2027-01-02). Passing the test would be
   following one engine's quirk, or nobody's. The reason quotes the current
   text and gives both engines' answers, with their versions and the date they
   were measured. Where the text is silent or ambiguous, or the driver does
   something else than it says, the subtest stays in scope.

Everything else is in scope — fix it, favouring spec over app-quirk.
Cost and risk decide **priority and approach (incremental, perf-safe,
validated), not whether.** A high-cost-but-correct change (e.g. the
namespaced-attribute model: SVG `xlink:href`, case-sensitivity — all
real contracts) is scheduled as a careful staged effort, never skipped
for being tedious. "Addressable but annoying" is a backlog item, not an
exclusion. **"Not modeled yet / haven't built it" is never itself a reason
— that's the backlog.** An earned out-of-scope names the *subsystem* and
*why it can't be satisfied here*, not the effort.

**Already in scope — do NOT re-exclude these** (each has been wrongly
earned-out before as "a subsystem we don't model", then reverted):
- **Multi-origin: cross-origin iframes, SOP, postMessage-origin,
  `document.domain`, storage / Blob-URL partitioning.** Buildable in-process
  plumbing on parts we already have (per-frame V8 realms, the Rack harness);
  cross-origin is pure ORIGIN TAGGING, not a network boundary — no real DNS
  / `*.localhost` needed. Backlog, not a non-goal. (See the
  `multi-origin-in-scope` memory.)
- **Box layout is MODELED** (`ext/csim_native/src/walk.rs` → `layout.rs`,
  the only layout since 2026-10-02, when the JS layout and the JS walk that fed
  it were deleted): block flow, inline runs, absolute / relative / fixed
  (shrink-to-fit included), margin collapsing, floats, FLEX layout (line
  breaking + grow/shrink distribution), grid track sizing and placement, CSS
  Tables 3 auto/fixed TABLE layout with anonymous table objects, overflow
  clipping, the flat tree, cross-realm frames — and the page-visible geometry
  (`getBoundingClientRect` / `elementFromPoint` / `offset*` / `client*` /
  `scroll*`) reads from it, so there is ONE geometry. Visual hit-testing,
  gBCR truthiness and viewport-clip visibility are therefore IN scope: a
  failing geometry test is a model gap to diagnose (does it need glyph
  SHAPING, or just a box rule we haven't written?), not an
  automatic "needs a layout engine" exclusion. Nothing stands behind the walk:
  a page it DECLINES is laid out as its root box alone, so every spec session
  asserts it declined nothing (`spec/support/session_teardown.rb`,
  `rust_declines: true` to opt out), and the layout specs hold each shape to a
  recorded golden (`spec/support/layout_golden.rb`) that also carries Chrome's
  and Firefox's figures where they differ (`script/golden_vs_browsers.rb`).
- **FLEX SIZING is IN SCOPE** — `flex_row_sizes` / `flex_column_sizes`
  (`layout.rs`) break lines and distribute free space over `flex-grow` /
  `flex-shrink`. In css-flexbox only `.tentative` files are earned out, nothing
  for sizing; the remaining failures are coarse-model gaps (e.g. the scrollable
  overflow region), not a missing algorithm. css-grid's testharness files are
  vendored and its failures in scope — only `grid-lanes/` (masonry, an unratified
  Grid 3 draft) is earned out. (See the `flex-sizing-in-scope` memory.)
- **Text is MEASURED, not estimated** (since v0.8.x): run widths come from the
  font file's own `hmtx` advances and line boxes from its `hhea` metrics, for
  the face fontconfig resolves the CSS family to — the same face Chrome gets on
  the same machine. So a wrong text width is a bug to diagnose, not "we don't
  have glyph metrics". What is still missing is SHAPING (kerning / ligatures)
  and the real line-breaking algorithm.
- **Bidi is IN SCOPE** — it is not SHAPING: the Unicode Bidirectional
  Algorithm (UAX #9) reorders RUNS by their characters' bidi classes and the
  `direction` / `unicode-bidi` properties, reading no font table, as IDNA reads
  none — the `unicode-bidi` crate, not a shaping engine. Mixed-direction text's
  visual order moves gBCR / Range rects / `elementFromPoint` and the paint, so a
  failing bidi geometry test is a backlog item, not an exclusion. Text with no
  right-to-left character under no `direction: rtl` / `unicode-bidi` skips it.
- **`display: contents` is MODELED.** It generates NO BOX: for layout the
  element is replaced by its children, in its place (CSS Display 3 §3.1). In the walk, `children`
  enumerates the children the FLOW lays out, looking through every box-less one
  (`boxless`) to the children that stand in for it, and every box-level consumer
  asks it — block flow, flex and grid item collection, the margin-collapsing run,
  the clearance scan, baseline candidates and the run gather; `layout_parent` is
  the nearest ancestor that HAS a box. A RUN spliced through such an element
  still draws with that element's font, collapses by its `white-space`
  (`text_ws_mode`) and sits on its `line-height`, and a text node has no element
  of its own to ask. INHERITED properties only, and that is the rule rather than
  a shortcut — what a box-less element can hand its content is exactly what
  inherits to it, so `vertical-align` (not inherited, and applying to an inline
  BOX) is read off the nearest element that HAS one, as Chrome does. It gets no
  box at all, so it can neither float, establish a context, nor answer a
  geometry read. The raw flat-tree list is `flat_children`, and a caller that
  wants THAT is the exception: the plain name is the looking-through one on
  purpose, because picking the raw list by mistake fails silently — a scroller
  reported unscrollable, a float cleared that comes later, a run that lost its
  font — with no crash and no decline.
  Thirty-one shapes are held against headless Chrome in
  `spec/display_contents_spec.rb`, every one of them also asserting that the
  Rust walk took the page — inline content on a line,
  one and two block children through it, a flex item, a grid item, ignored
  padding, nested `contents`, a float through it, `max-content` across it, a
  table row through it, a margin collapsing through it, an out-of-flow one that
  IS a box again, a baseline-aligned flex item, a font-size / a wrap / a
  `white-space` / a `line-height` through one, a `vertical-align` on one (which
  is IGNORED) and one on an inline box around one (which is not) with the boxed
  span as the control, a styled `<slot>`'s assigned text, a float written AFTER
  a box spliced through one, an overflowing subtree behind one, and six
  percentage-sized pseudos — with the Chrome figures in the
  file, because an argument that lives only in a commit message is the "memory
  of a measurement" this list exists to replace.
  The allowlist still holds one subtest mentioning `display: contents`, a
  wheel-event target change. It is no layout gap, and it is re-tested every
  run: the gate turns RED on an allowlisted subtest that starts passing.
- **IDNA, Streams, Workers, EventSource are MODELED** (the `idna` crate /
  web-streams-polyfill / thread / TCPSocket). A failing IDNA test is usually
  a driver over-/under-rejection bug to fix (e.g. an `xn--` A-label browsers
  keep but we rejected), not a "Unicode table" to exclude — diagnose the
  actual divergence first.

**Unratified specs default OUT** — chasing an in-flux spec only bakes in
churn. A `.tentative` path/suffix is auto-routed out-of-scope by
`regen_wpt_expected_failures.rb` and self-heals (ratification changes the
path → it re-enters in-scope as a fresh failure). An idea-stage **WICG**
proposal with no `.tentative` in its name is listed explicitly with a
`[WICG]`-tagged reason; the `wpt_gate` drift check turns the gate RED when
that test's `<link rel=help>` stops referencing WICG (it standardized), so
it gets re-audited — the signal the missing suffix can't give. Do **not**
blanket-exclude every WICG-linked test: a WICG-linked feature we DO support
(ARIA reflection) must keep failing loudly, never be hidden out-of-scope.

A bounded, documented conformance gap is acceptable **only** when it's
the deliberate cost of a load-bearing design choice and the alternative
costs more than it's worth — e.g. `HTMLCollection extends Array` (for
framework array-iteration compat) forces `length` into
`getOwnPropertyNames`; and a WindowProxy is a JS Proxy, which cannot commit
HTML's willful invariant violation (tc39/ecma262#672), so a property defined
non-configurable through it outlives the navigation that replaces its window
(`frameWindowProxyFor`, platform-globals.js); and a promise reaction job whose
handler is itself an incumbent-reading operation (`p.then(w.postMessage.bind(w, …))`,
handed to `then` in a realm other than the one whose script runs the microtask
checkpoint) finds its incumbent in the realm of that script — the bindings code
driving the event loop, the handler's realm only where no JavaScript is on the
stack — where HTML's HostMakeJobCallback keeps the incumbent of the `then` that
queued it: V8 records no incumbent with a promise reaction job, and
the alternative is wrapping every `then` handler (`incumbent_operation`,
navigables.rs) — Chrome agrees with V8, Firefox with the spec; and the primary window —
the Capybara session's own — is never script-closable, where HTML makes a
window whose session history has one entry closable by its script
(`Driver#primary_window?`, `Browser#script_close`): closing it would end the session under the
test that every later command addresses, for a page that merely called
`close()` on itself; and a function of a top-level page that has since
navigated away, called directly, still runs in its own realm, as a browser
runs it, but reads an empty document there, where a browser's reads the
document it was made with: each document is a realm, whose arena the engine
drops as its navigable goes on to the next (one document per realm, as below)
— a page's realm number, 0, the next document's too, whose `location` it then
reads (a navigated frame's or pop-up's reads its own old document, as a
browser's does); and, of the same one
document per realm, a WindowProxy a pop-up holds of a page that left its
browsing context group (a cross-origin opener policy's switch) reads that
window's members but its CrossOriginProperties as undefined, where HTML would
still let same-origin code read the old Window's: realm 0's number and global
are the next document's, so the proxy answers as a discarded browsing context's
(`closed`, no `parent` / `top` / `opener`, `postMessage`, `close()` and its
Location's navigations doing nothing) and reaches nothing of it
(`realmHooks.evictWindowProxy`'s successor, platform-globals.js); and a WindowProxy is its
realm's own, where HTML has one of each browsing context: a window read from or written to a window's
property, or a container's `contentWindow`, is the reader's (`opener.popup === window`), but one a
function is given or returns, or an array or a closure holds, is that of the realm it comes from
(`parent.windows[0] === window` is false, `cross-origin-objects.html`'s "jointly observe the same
identity"): one for all takes V8's global proxies, rusty_racer's to give (`frameWindowProxyFor`,
platform-globals.js); and a window
`window.open` made in its opener's isolate — but one opened at about:blank or at
no URL — or a frame, whose initial about:blank was read while its `src`'s
navigation was under way — keeps its Window when its initial
about:blank navigates to a document of its origin, as HTML says, but keeps its
Document object too, renewed (its listeners, handlers, observer registrations,
adopted sheets, fonts, selection range, design mode, visibility and initial-about:blank flag
reset, its sockets and event sources closed) and parsed again, where HTML makes a new one: the bridge holds one document
per realm — its handle 0, its arena root, the module state of every binding of the
realm read it — so a second Document of a live realm would need every one of those
re-keyed; its expandos, and its `html` / `head` / `body` objects, which the parse
keeps, outlive it (`reuse_window_realm` / `reuse_frame_realm`, v8_runtime.rb); so
the initial about:blank of a frame with no `src`, which loaded as it was inserted,
is not kept for a later navigation's document, where HTML keeps it — Chrome and
Firefox make a new Window there too (measured 2026-11-01), and keeping it would
give the common script-written frame the Document gap above (bridge.entry.js
`realmHooks.frameWindow`); and a service
worker runs on the event loop of the Browser that hosts the session's
(the primary window's, `Browser#sw_host`), so its clock is that window's
virtual clock — another window's controlled fetch, answered there, ends that
window's step at the ask and runs the host's workers to the host's time then
(`run_hosted_workers_due`), but not while the host is mid-step itself; an answer
that takes time holds no clock of the asking window's while it waits
(`hold_for_sw_fetch` is the host's): the driver's windows run one at a time on
virtual clocks of their
own, which a worker of every window's has to follow one of — and a timer any
worker, dedicated, shared or service, sets as its own scripts have run its
`Date` past the clock it follows falls due on that clock all the same, running
with its `Date` lifted to the timer's time
(`Timer::not_early`, timers.rs), where HTML would run it that much later: falling due
later would move it by the driver's own script time too; and a worker timer due less
than a frame (`FRAME_STEP_MS`, 16 ms) ahead of the clock it follows runs at that
window's next frame (`Browser#worker_due_within`), up to a frame late — a service
worker's 10 ms timer answers at 16: a finer step would cost more worker round trips
per virtual second; and a worker's
`Date` stays its maker's document's, where a next page's begins again at the
wall clock, so a service worker that outlives a page reads as far ahead of the
next one as the last page's virtual time ran ahead of real time — every
message's time is on the agent's `Date` scale, converted at each end
(`agent_shift_of`, agent_clock.rs); one going back with the page's ran its
`performance.now()` back too. A navigation
into the scope of a worker still activating waits for it as Handle Fetch
says — in place, as long as the worker is at work, the host's event loop
stepped to whatever of it is due next (`sw_activation_awaited`), or deferred
where it can't wait so (a script of the host's on the stack, the worker
parked with nothing of its own to do, `SW_ACTIVATION_VIRTUAL_MS` of virtual
time gone) and made again once the worker activates, if no navigation,
traversal or reload has replaced it as its navigable's ongoing one
(session_history.rs `begin_navigation`) — except a
redirect's later hop into such a scope, which waits what it can in place
and, as no deferral can make a chain's hop again, goes on to the network
where it can't; and a request awaited in place — a navigation's, a sync XHR's —
holds its window's event loop for as long as the service worker takes to answer, so a handler that
needs the page's reply gives up as soon as it is known to be stalled (`worker_stalled?`: a navigation to
the network, a sync XHR a network error, where Chrome and Firefox answer in about 30 ms) — and likewise one
that needs a lifecycle step, whose steps run in no wait: an unregister job queued behind an Install, a handler awaiting it after a
changed script going to the network — a frame's wait
holds its parent too (a 60 s handler in an iframe, the parent's timers at 60 s of its clock all at once),
a 400 s timer's answer is still taken, where Chrome gives up at about 300 s and Firefox at 60 s
(worker_records.rs `ANSWER_VIRTUAL_MS`), and a handler in its script past `WORKER_ANSWER_GUARD` (an 8 s compute
answers, a 12 s one doesn't, Chrome and Firefox allow about 60 s) is ended for good: nothing restarts
it on demand, so its registration's `active.state` stays `activated`, the next page has no controller and
no Soft Update, its timer died with it, until a client's `update()` brings the registration back: the
alternative is asynchronous navigation fetches and "Run Service Worker". And a window's
frame indices are, to its own scripts, ordinary configurable properties of its global, so a `delete
window[0]`, a `defineProperty` of one or a write past the last takes effect until
the window's next frame comes or goes, where a WindowProxy refuses them: refusing
takes an indexed handler on the template the snapshot's global is made of,
rusty_racer's to give (`window_indices.rs`); and `'use strict'; el = 5`, where
only an element has the name `el`, is a ReferenceError, as in Chrome, where the
text and Firefox make it the window's own: V8 resolves no strict assignment by an
interceptor on the global's prototype chain, and a Proxy there instead lets one to
a name declared nowhere define it (`named_properties_object`, legacy.rs); and a
response body its app writes for good is cut, for a `fetch()` or an asynchronous
XMLHttpRequest, at a minute of the app's sleeps, 4,000,000 writes or 256 MiB, all of it
written before the page has its head, where a browser has each chunk as it is sent and the
app hears of the page's abort: the app's next write raises `Errno::EPIPE` then, whatever
the page does, a warning names the URL and the bound, and the page's stream stays open
after what came; a synchronous, navigation, subresource or keepalive one is read for ever,
and so in effect is one a thread of the app's own writes as it sleeps
(ActionController::Live). Going on with one as the page does takes a fiber, in which a
finite body loses its caller's locks, its database connection under
`isolation_level = :fiber` and most of its stack (`read_rack_body`, browser.rb;
`streamed_response_spec.rb`). List and
justify these explicitly; don't let them multiply.

### When the spec and the engines disagree

Two wants pull apart here: a browser's defect is not worth reproducing, and
yet a page that works in every browser must work in the driver, and one that
is broken in every browser must not pass in it. What tells a defect from the
platform is whether a second, independent engine does the same. Work from the
spec and the WPT as ever; where a measurement shows an engine doing something
else, decide in this order:

1. **Chrome and Firefox do the same thing: do that**, whether the spec is
   silent, ambiguous or says otherwise. (Both lacking a feature is no behavior
   to follow: whether the driver has it is a question of scope.)
2. **They differ: the spec decides.** One engine's quirk is no contract (e.g.
   Chrome keeps a `<br>` a line break whatever `display` / `float` /
   `position` it declares; the spec, and Firefox, apply them).
3. **They differ and the spec doesn't say:** choose for a stated reason — what
   the rest of the model does, what an app depends on — and record it with
   both engines' answers.

Both engines agreeing is not followed in two cases only:
- **One of them has accepted it as a bug** and means to change it (its tracker,
  or the spec issue, says so): do what it is changing to.
- **It would cost what a test driver is for**: determinism, or no request to
  the network by default.

Measure, don't recall: check a second engine before calling a behavior "what
browsers do", in the very case at hand, and look for the case next to it where
the two part. Read the CURRENT draft and the spec's open issues first — a text
the working group has resolved to change is not the spec. Firefox is at
`/usr/bin/firefox-bin` (headless `--screenshot`; it has no `--dump-dom`).
Measure either one's figures for a spec with
`FONTCONFIG_FILE=spec/fonts/fonts.conf` (its absolute path): the specs run in
those vendored fonts, not the machine's. A behavior real browsers *do* have,
that an app depends on, is in scope and must work.

**Departures from the spec's text, both engines being against it.** Don't "fix"
these back to the text. Add each new one here, with a spec that holds it; when
the text or an engine changes, measure again. Measured in Chrome 159 and
Firefox 162, but for those that give a date:
- `dragenter` nobody cancels keeps its target, which HTML hands to the body
  (whatwg/html#11608; 2026-12-09).
- An `about:blank` or `blob:` document inherits its same-origin initiator's
  cross-origin opener policy, which HTML's steps give none (whatwg/html#5198;
  2026-11-06).
- `X-Frame-Options: SAMEORIGIN` shows the page in an `<iframe sandbox>` without
  `allow-same-origin`, whose opaque origin HTML would compare and refuse.
- A `line-clamp` box's `scrollHeight` is its whole content's, which CSS
  Overflow 4 §5.3 ends at the clamp (2026-12-21).
- A fragment navigation, or the focus reset of an intercepted one, brings the focus neither into
  a frame nor out of one, unless its target or an `autofocus` delegate takes it, where HTML
  focuses the viewport (`frame_focus_spec.rb`; 2026-12-28).
- As the focus goes into a frame, the page's Window hears `blur`, and `focus` as it comes back; the
  documents between hear nothing, and the container neither hears of it nor is a `relatedTarget`,
  where HTML's focus update steps tell the container and no Window whose document stays on the
  chain. `window.focus()` does nothing in that `blur`, nor the top window's in the `blur` of a frame
  the focus leaves for somewhere else in the page (`frame_focus_spec.rb`; 2026-12-28).
- A frame of another origin focuses what is in it (`focus()`, a dialog, a popover) with no user
  activation, where HTML's "focus-without-user-activation" "has a default allowlist of 'self'"; but it
  never autofocuses, whatever its `allow` says, nor does a frame of the page's own origin in it (`frame_focus_spec.rb`; 2026-12-28).
- A frame no user has activated can't navigate a parent or top of another
  origin, but to a page of that one's own site; and no document, activated or
  not, a frame beside it that is of another origin and in no document of its
  own: that one's `location` throws, and its name finds it not. HTML asks about
  sandboxing alone.
- A page frames itself one level deep, which HTML refuses.
- `window[n]` is in the order the frames were inserted, HTML's in tree order.
- A document closed or navigated away from before its load, a pop-up's or a
  frame's initial `about:blank` too, has its `pagehide` and `visibilitychange`,
  which HTML keeps to a page that was showing.
- `beforeunload` has the document as its target, HTML's the window.
- `clipboard.readText()` of a clipboard with no text is `''`, not a rejection.
- Closing a dialog in a shadow tree gives the focus back to an element slotted
  into it.
- A flex item with a `width` asks that of a row as wide as its content, however
  wide its own content is, where css-flexbox §9.9.3 has the larger of the two;
  and what it asks of the least width of a row that wraps leaves its
  `flex-basis` out.
- A grid's `auto` rows grow to their limits past its `max-height`; one whose
  rows are sized a second time keeps the height of the first; a subgrid with an
  automatic span takes one track, however many lines it names.
- A `<sub>` and a `<sup>` inherit their `line-height`, which HTML's sheet makes
  `normal`; a table's percentage columns widen nothing of what it asks for inside
  a flex or grid container or a cell; a grid item's `auto` margin is `0px` to
  `getComputedStyle`, not the used one.
- A percentage margin of a table's row, group, column or cell, which has none, is `0px`
  to `getComputedStyle`, where a length is reported as itself.
- A text field's client and scroll boxes leave its inline padding out
  (csswg-drafts#13502), and `scrollIntoView` reads `block` / `inline` in the
  target's writing mode, not its scroller's (csswg-drafts#11796).
- `img.x` / `y` are relative to the viewport, not the initial containing block.
- `<defs>`, `<clipPath>`, `<symbol>` and the like compute to `display: inline`,
  drawn no more than SVG's `none !important` has them, and the observers see what
  is in one; an SVG element out of its place (a `<tspan>` in no `<text>`) has no
  box, and an empty container a client rect of no size.
- A `<link>` or an `@import` whose sheet failed to load has an empty one, in
  `styleSheets` too, where HTML makes none, and so has an `@import` whose URL does
  not parse; a constructed sheet's `href` is null.
- A `download` link to another origin is followed as any link is, and one to its
  own origin is requested as a navigation (Sec-Fetch-Mode `navigate`), which a
  redirect to another origin makes one the page follows.
- A top-level POST from a frame under another site's page sends its `SameSite`
  cookies, which Fetch's step 4 withholds.
- What a service worker makes with `new Response()` is `basic`, not filtered by
  its request's tainting — but for another element's no-cors request than a
  script's, where the two part and the text stands.
- A request to a page's own origin that its service worker answers with another origin's `cors` or opaque response has its
  timings hidden in the page's Resource Timing entry, which the text's TAO check, asking about the request, shows; and an
  answer the worker made itself has a `transferSize` of 0 and no `nextHopProtocol`, where the text counts 300 octets of
  headers (`sw_timing_spec.rb`; 2026-12-28).
- An RP ID that is not already the domain it parses to is refused, and a host
  with an underscore taken.
- `DOMParser` makes an `XMLDocument` of XML; `PerformanceObserver.observe` takes
  other members beside `entryTypes`; `surroundContents` makes a mutation record
  for each child; `:fullscreen` matches no shadow host; a canceled `copy` with
  nothing set leaves the clipboard as it was; `unwrapKey('jwk')` of no JSON
  object is a DataError, an `ImageData` side past 2³¹ an IndexSizeError, and a
  SharedArrayBuffer to `Blob`, XHR, WebSocket or `sendBeacon` a TypeError.
- `execCommand`, where its draft says otherwise (`exec_command_draft_spec.rb`):
  an alignment goes on the block itself, with no `<div>` round it; a list
  toggled off leaves bare lines; `createLink` and `unlink` leave what isn't
  selected of a link as it was; a second colour or size goes on the `<font>` or
  `<span>` there; `outdent` removes a `<blockquote>` whatever its attributes; a
  list inserted in an `<li>` becomes its siblings, and a sublist stays in its
  item; what is typed over bold text, or once it is deleted, is bold; a block or an
  `<hr>` inserted at a line's end goes after its block, which keeps its `<br>`, and
  one in place of a selection across blocks leaves no empty block; a paragraph
  deleted up to a list's item goes, and the item stays; Delete joins across
  non-editable blocks to the next line; `indent` and `outdent` leave the white space
  round a list's items where it is; an `align` that is right already stays; a
  decoration or, with `styleWithCSS`, a colour taken off part of a `<span>` or
  `<font>` splits it; `foreColor` takes `currentColor`, and `fontSize` a value by the
  number it starts with; a phrase element's host has its lines broken by Enter,
  whatever its `display`; a subscript or a superscript splits an element with a
  `vertical-align` of its own; a link or a `<mark>` amid text that is given a colour
  keeps its own; what ends a fragment inserted at a block's end goes in no copy of
  that block; what is typed after a line break that ends an inline element is
  out of it; an inline command draws the selection in to the text it styled, and a
  style put on a paragraph keeps the `<br>` that ends it; `insertLineBreak` over an
  image drops the elements round it; a command's state asks no `<br>` beside text;
  `fontSize` puts a `<font>` on text a style, the page's own too, makes that size already, and
  leaves one of that size as it is; the lines after a block in an inserted fragment are in
  no copy of the block they came into; an image goes outside every inline element it is at
  the edge of, a link too; and a space beside an inserted image, rule or fragment is a
  no-break one (`editing_edges_spec.rb`, `editing_spaces_spec.rb`; 2026-12-26).
- A user's keys in an editing host, over the same draft (`editing_lines_spec.rb`,
  `editing_block_atoms_spec.rb`): Backspace and Delete leave an `<img>` laid out as a
  block, a line of its own, from the line beside it, and Delete between one or an
  `<hr>` and an empty block does nothing; Delete in an empty flex item, float or
  positioned box removes it; Enter after a line feed the text keeps, a `<br>`, or a
  block image or a float alone, holds the first part open with a `<br>`, and in a link
  goes on in it; Backspace over the space hidden at a line's end takes the last character
  shown; a line feed beside an edit becomes a space; and images side by side are one word
  to Control and an arrow.
- Dragged text is deleted where it was before it is inserted where it goes, both ahead of `dragend`, where HTML deletes it after that;
  the `dragend` goes to the editing host the text left; a drag's `dropEffect` over a target is `move` by default, whatever is dragged;
  and a drag that holds `text/html` alone is inserted in an editing host, where HTML asks for `text/plain`
  (`drag_selection_spec.rb`, `drag_and_drop_spec.rb`; 2026-12-29).
- `getSelection()` shows a script a range in a shadow tree, and a deletion of nothing
  has the caret as its target range.
- A `javascript:` URL's navigation ends no other, where HTML's ends the one under
  way; of two that return strings the first makes the document (whatwg/html#2590,
  #12120).
- A click on a button or an input with nothing to do follows the link it is in,
  where HTML has one activation target (whatwg/html#1567) — but not a click a
  label passed on to it, nor a user's on a file or colour input, where the two
  part.
- `focus()` scrolls nothing along an axis the element is shown on, where HTML
  centres it all the same; a textarea also scrolls to its caret. `blur()` in a
  frame leaves the focus in the frame's document, not the top one's. The user's own
  move of the focus, Tab's, does scroll, where HTML's focusing steps don't: it
  centres what it focused, in the documents round its frame too.
- A fragment's element is looked for once more after `DOMContentLoaded`, where
  HTML stops as the parser does.
- Each control is validated as its turn comes, where HTML collects the invalid
  ones before the first `invalid`.
- A document is unloaded before its frames, those in the order they were made
  (`beforeunload` in that order too), where HTML unloads the frames first.
- `window.open()` in a `pagehide` or `visibilitychange` handler opens a window as
  the page goes on to a new entry, where HTML returns null; as the document is
  replaced in its entry, reloaded or traversed from, the two part, so null.
  `open(url)` asks no `beforeunload` of the pop-up's initial `about:blank`, and a
  window no script opened that navigated itself with `open(url, '_self')` has no
  `opener` in the next document.
- A key that changes a range, a date or a time field fires `change` with its `input`,
  where HTML has it wait for the user to commit the value (`field_keys_spec.rb`).
- `selectionDirection` is `forward` where it is not `backward`: `none`, which HTML
  leaves to the platform, is neither engine's.
- `stepUp()` of an empty number field whose `max` is below 0 gives the greatest value
  it allows, where HTML leaves it empty.
- `document.close()` fires `DOMContentLoaded`, and `stop()` the loads it lets go,
  before they return, where HTML queues tasks.
- A page its own CSP sandboxes loads under a cross-origin opener policy, where
  HTML has a network error (whatwg/html#8481).
- `tabIndex` of `<audio>` and `<video>` is 0, HTML's -1;
  `document.activeElement` is null with no body, HTML's the root element; a
  form's own keys are its indices, where Web IDL adds its controls' names.
- A form that posts to its document's own URL adds a history entry, which HTML
  has replace the one there.
- A navigation a page begins in its `pagehide` or `visibilitychange`, as it goes
  on to a new entry of its own origin, is made from the next document, where HTML
  ignores it; `open(url, '_self')` in `beforeunload` or `pagehide` returns its
  window, HTML's null.
- Removing the last frame a document's `load` waits for fires it before the call
  returns, where HTML queues a task — but one removed as the `DOMContentLoaded` of a
  document a script wrote is fired, once that is over.
- A pop-up opened at `about:blank` or at no URL gets a new Window as it navigates,
  where HTML keeps the first one's for a document of its origin.
- A response of an unknown `text/*` type is shown as text, which HTML has
  downloaded; one of an unknown `+xml` type is downloaded, HTML's an XML document.
- `HTMLDocument` is an interface of its own, HTML's an alias of `Document`.
- A frame's document that a script opened holds its parent's `load` until it is
  closed or the frame removed, which HTML says an open does not — but not one
  opened as its container's `load` fires (Chrome's; Firefox holds).
- `sendBeacon` encodes its URL's query in the document's encoding, Beacon's in
  UTF-8.
- A `<wbr>` in a `<nobr>` is `nowrap`; a placeholder takes no pointer events;
  `bordercolor` colours the cells' borders too; `fit-content(<length>)` is no
  `width`; what is in a text control or a media element has no computed style.
- An initial `about:blank` has a navigation timing entry, which HTML makes none
  of, and its unload gives the next document no unload times; a same-origin
  redirect that leads on to another origin counts as none in that document.
- A `backface-visibility: hidden` box makes neither a stacking context nor a containing
  block, where css-transforms-2 has it make both; and turned away, with no `transform`,
  `z-index` or `opacity` of its own to make it one, it leaves the hit, and so the click,
  to a positioned box or a stacking context in it that nothing is over, where the text
  hides all it holds — as the paint does: Chrome's, Firefox showing it (2026-12-26).
- `perspective-origin` is placed from the corner of the border box whatever `transform-box`
  says, where css-transforms-2 §9 has the reference box's; and a `clip-path` on an inline box
  in pieces takes the size of its first piece whatever `box-decoration-break` says, where
  css-masking §5.1 goes by that property (2026-12-26).
- The name of a transform function is serialized with its capitals (`translateX()`),
  which CSSOM lowercases.
- An SVG transform list is written as its functions, SVG 2's as each item's
  matrix, and `removeItem` writes the attribute; the `value` of an `SVGLength` of
  no element in %, em, ex or rem throws, SVG 2's by a basis of 100 and the initial
  font size; an `SVGPoint`'s and an `SVGMatrix`'s numbers must be finite.
- `SVGPoint`, `SVGRect` and `SVGMatrix` are interfaces of their own, which no page
  constructs or clones, where the Geometry Interfaces have them aliases of `DOMPoint`,
  `DOMRect` and `DOMMatrix`; `getBBox()`, `viewBox` and `getCTM()` answer them.
- An inner `<svg>`'s and a `<symbol>`'s `x`, `y`, `width` and `height`, and a `<use>`'s
  last two, are the attributes', whatever CSS says, where SVG 2 has them properties.
- An SVG value set to what it already is makes no mutation record (and leaves the
  attribute as it is spelled: Firefox's, Chrome writing it again untold); the two numbers
  of a pair (`stdDeviation`, `order`) are written once where they are equal, by
  `setStdDeviation(3, 3)` too; `value` set on an `SVGLength` or an `SVGAngle` keeps
  its unit; a marker's `orientType` set to an angle leaves an angle as it is, and
  its `orientAngle` takes `'auto'`; `<textPath>` has `side`, and `<filter>` `href`.
- `inert` on an SVG element does nothing; an SVG `<a>` has `hreflang` and `type`, which
  SVG 2 dropped.
- A `<clipPath>`, gradient, pattern, mask or filter that is `display: none` or `contents`, or in
  a `display: none` `<defs>`, `<symbol>`, `<svg>`, `<a>` or `<switch>`, or in a shape, a text or
  a metadata element, applies to nothing, where SVG 2 has `display` leave them be — but under a
  `display: none` `<g>` or `<marker>` it applies; a filter primitive that is `display: none` is
  left out; a pattern of no size, no content or an empty `viewBox` gives the fallback colour; and
  the `transform` of an element with no box is not in its `getCTM()` (2026-12-26).
- A `<textPath>` whose `path` is empty goes by its `href`, and is one only as a child of a `<text>`
  or an `<a>`; text on a closed subpath does not go on past its start or end; and `textLength` on
  an `<a>` does nothing (`svg_text_layout_spec.rb`; 2026-12-26).
- In css-motion-1 (`motion_path_spec.rb`; 2026-12-26): `offset-path: path()` starts at the corner of
  the element's own border box, whatever `<coord-box>` is beside it; a shape a `url()` names leaves
  its `transform` out, takes its percentages of its own viewport, and is none where it is not
  rendered; a bare `<coord-box>` has the `border-radius` declared; `ray(… sides)` from a point on
  the box's edge has a length, the text's 0; and a `shape()` that nothing closes is a loop.
- A block's intrinsic widths measure every line of it in its `::first-line`'s font
  (`first_line_breaking_spec.rb`; 2026-12-26).
- An `<a>` in an SVG text and a `<textPath>` of `display: contents` are not drawn, where CSS Display's
  appendix B hoists what is in them (`svg_geometry_spec.rb`; 2026-12-27).
- `letter-spacing` is kept off a letter by its script (Arabic, Syriac, N'Ko, Mandaic, Mongolian, Phags-pa,
  Hanifi Rohingya), not by whether it joins (`letter_spacing_spec.rb`; 2026-12-27).
- A Range over white space or a newline that a line removed has a rect of no width at that line's edge
  (`range_rects_spec.rb`; 2026-12-27).
- Lines break at punctuation where UAX #14 has no break: between `?` and a letter, `-` and `%`, `)` and `(`,
  `!` or `|` and a letter that is not ASCII, and a hyphen and a symbol; and not after a `/` before an ASCII
  letter. After a text of `overflow-wrap: anywhere` or `word-break: break-all` one may break whatever the
  `white-space` of the element round both (`line_breaking_spec.rb`; 2026-12-27).
- A block has no `::first-letter` where a tab, a line break or an ideographic space follows its opening
  punctuation, nor where its text starts with an invisible character or a mark on nothing; the space after a
  text of punctuation alone is in the letter; of nested blocks that each have one, the innermost's alone
  applies; and `innerText` has the letter's `text-transform`, and not the collapsible space after a floated
  one: `I am` is `Iam` (`first_letter_spec.rb`; 2026-12-27).
- The `innerText` of an option of a closed drop-down is its text as written (`inner_text_breaks_spec.rb`;
  2026-12-27).
- A line of text up to about 1/64px too wide for its box stays one line, and a row of floats or flex items goes by whole units
  of that: `33.34%` three times over is one row of 100px (`exact_fit_spec.rb`; 2026-12-27).
- Preserved white space before a collapsible space at a wrapped line's end takes room where it fits, and hangs only where it
  doesn't, and an ideographic space at the end of an element, or of a text of one direction, does not hang with the white space
  after that, where CSS Text §4.1.2 hangs the whole of either (`scrollable_overflow_region_spec.rb`; 2026-12-27).
- `innerText` has a `::first-line`'s `text-transform`, but not on a text right in a `display: contents` element, nor on that of a
  list item with its marker outside in the block whose `::first-line` it is, though both are painted so; the selection as a
  string has the text as written (`first_line_breaking_spec.rb`, `text_transform_language_spec.rb`; 2026-12-27).
- The `opacity` of a block's `::first-line` does not fade the first line of a block nested in it (`painted_lines_spec.rb`;
  2026-12-27).
- Scroll anchoring does not count what a positioned box reaches as its static parent's (`scroll_anchoring_spec.rb`;
  2026-12-27).
- An absolutely positioned box at its static position in a block container is not moved by the container's `align-items`,
  nor, in a line, by its `justify-items`; `justify-self: left` and `baseline` are the start side in a right-to-left one too;
  an inline-level box before any line has opened is not aligned; and `end` does not move one amid text that runs against its
  block's direction (`layout_abspos_static_position_spec.rb`; 2026-12-27).
- A `column-span: all` box is not moved by the relative boxes round it, sticks for as long as its multi-column container goes
  on, and has its `offsetLeft` / `offsetTop` from there; and it is drawn, clipped, stacked and hit as the container's own: no
  `opacity`, `clip-path`, `overflow` or `z-index` of a box between the two applies to it (`multicol_spec.rb`; 2026-12-27).
- In the Sanitizer API (`sanitizer_spec.rb`; 2026-12-27): the default configuration has no MathML `a`; and an SVG animation's
  `attributeName` of `href` with any one prefix, declared or not, is taken out where `javascript:` URLs are, where the text has
  `href` and `xlink:href` alone.
- The event of an SVG element's inline handler is named `evt`, HTML's `event` for every element
  (`event_handler_attributes_spec.rb`; 2026-12-27).
- A `<textarea>` scrolls whatever its `overflow`, `visible` too (`scroll_boxes_spec.rb`; 2026-12-27).
- In css-anchor-position-1 (`anchor_positioning_spec.rb`, `native_layout_anchor_spec.rb`; 2026-12-26):
  the anchor of a name is the last acceptable box of that name in tree order, a near ancestor's no
  sooner (csswg-drafts#13364), and one that is not the default anchor, nor scrolled with it, is where it
  is with nothing scrolled; the position option last shown is tried first when the options are tried
  again, and kept where none fits; a box in a `position-area` is laid out in the area of where its
  anchor has scrolled to whenever the page is laid out anew, where the text has the offset remembered;
  `getComputedStyle` has the scroll shift, as of the last rendering update, in an inset of an axis with
  one; and it, `checkVisibility()` and `innerText` tell nothing of a box `position-visibility` hides.
- In the CSS Typed OM (`typed_om_values_spec.rb`, `typed_om_style_maps_spec.rb`; 2026-12-26): a
  gradient, a shorthand (a `var()` or a CSS-wide keyword in it too), a list one of whose items has no
  object of its own, and the properties `typed_om.rs` lists (`TEXT_ALONE`, `KEYWORD_ALONE`) are plain
  `CSSStyleValue`s, and only the coordinated lists (animation, background, mask, transition) have a
  value for each item; an image value is taken by any property that takes images; a 2D `CSSScale` is
  written with both factors, a matrix component whose `is2D` is false as `matrix3d()`, and `toMatrix()`
  of a 3D component is 2D where its matrix is flat; setting a custom property to `''` and a
  `CSSNumericValue` as an effect's `duration` are TypeErrors.
- `registerProperty()` and `@property` need `inherits`, and an initial value for any syntax but
  `*`, and an `@property` in a shadow tree registers nothing; `transition: all` leaves the custom
  properties out; and the computed value of a registered one that is a transform function, or a
  list with an item no Typed OM object describes (colours aside), is one plain `CSSStyleValue`
  (`registered_properties_spec.rb`; 2026-12-26).
- In the Navigation API (`navigation_api_spec.rb`; 2026-12-27): an intercepted push or replace leaves `history.state` null, where
  HTML keeps the current one's; a navigation a `navigate` listener cancels or intercepts ends none planned before it; a page's
  refresh to its own URL is a `reload` to that event, HTML's a `replace`, and a form's GET to the URL it is at a `push`; an
  entry's `url` is hidden by its document's own referrer policy, not its request's; an intercepted traversal scrolls to where
  its entry was left whatever `scrollRestoration` says, but not where the document has been scrolled since; and in a traversal
  that moves a page and a frame within their documents, the frame's `navigate` comes once the page's move is done.
- A frame's `pageshow` fires after its container's `load`, HTML's before it; and a navigation to a `file:` URL by a document that
  is not a file's goes nowhere, with no event, where HTML makes a network error's document (`navigation_api_spec.rb`;
  2026-12-27).
- `beforeunload` is asked before a script's navigation (`location`, `navigation.navigate()`, `open()` of a navigable there is, a
  frame's `src`) or a pop-up's `close()` returns, HTML's in parallel or in a task; a form's, a refresh's and a traversal's come later
  all the same. And the Referer such a navigation sends is its document's URL as it began, HTML's as the request is made
  (`beforeunload_timing_spec.rb`; 2026-12-27).
- A form a frame's own document submits as its `DOMContentLoaded` or its `load` is fired does not hold the page's `load`, where HTML's
  navigation, begun in a task ahead of the frame's `load`, delays it (`frame_load_navigated_spec.rb`; 2026-12-27).
- A navigation, or a `stop()`, after a document's parse and before its `load` ends that load: neither its `load`, its `pageshow` nor its
  container's `load` fires, though the navigation makes no document — but a link's or a form's to a `mailto:` URL, which leaves
  them — where HTML's "abort a document" ends a parser alone (`navigation_ends_load_spec.rb`; 2026-12-27).
- A press made in a frame keeps the pointer in the frame's document until its release, what is outside being on the frame's `<html>`,
  where Pointer Events has the target be the hit test's (`pointer_across_frames_spec.rb`; 2026-12-27).
- In HTML's text tracks (`text_tracks_spec.rb`; 2026-12-27): a WebVTT file loads whatever its MIME type or its response's status;
  `loadedmetadata` and `loadeddata` don't wait for the text tracks, `canplay` does; `load()` drops no event a text track has
  queued; a `<track default>` a script adds before the task of the automatic selection is selected too, and a default
  `chapters` track is shown; a cue whose time is set goes after its equals; one its new times take from the position has no
  `exit`; and one that ends before it starts enters and exits as playback comes to its start.
- A media element removed from its document is paused from a task, HTML's a microtask (`media_playback_spec.rb`; 2026-12-27).
- A `list-style-image` of no size of its own is about 0.4em, where CSS Lists 3 §3.3 sizes it by a default object size of 1em square
  (`content_images_spec.rb`; 2026-12-27).
- An `em` in a canvas context's `filter` is of the context's own `font`, HTML's the canvas element's; and a `url()` there of a
  `<filter>` with no primitives draws as with none, where Filter Effects 1 §9.3 has nothing drawn (`canvas_filter_spec.rb`;
  2026-12-27).
- What reaches out of a column is under the box's own background in the next column, where css-multicol-1 §3.5 has the columns'
  contents drawn in CSS 2.1's order, all of the box's background first (`column_overflow_spec.rb`; 2026-12-27).
- `document.caretRangeFromPoint()` is there beside `caretPositionFromPoint()`, which CSSOM View made of it
  (`caret_from_point_spec.rb`; 2026-12-27).
- A CSS animation or transition of a `::details-content` fires no events and is in no `getAnimations()`, where css-animations-1 and
  Web Animations have those of any pseudo-element (`details_content_spec.rb`; 2026-12-27).
- `commitStyles()` adds in no animation below the committing one that is over, where Web Animations §6.4 has the whole stack
  endpoint-inclusive (`style_engine_spec.rb`; 2026-12-27).
- A `<feImage>` of another origin taints a canvas when it was fetched with CORS too, where Filter Effects 1 §15.1 has one fetched
  with No-CORS (`canvas_filter_spec.rb`; 2026-12-27).
- The `width` and `height` of a `<canvas>` whose control was transferred become those of what it shows, where HTML has its natural
  size alone follow (`offscreen_canvas_control_spec.rb`; 2026-12-27).
- A lazily loaded frame whose navigation has begun holds its page's `load` as any frame does, where HTML's "current navigation was
  lazy loaded" has it hold nothing; and `focus()` of an `<iframe>` scrolls nothing, where HTML scrolls the target into view
  (`lazy_iframe_spec.rb`; 2026-12-28).
- Of images (`image_update_spec.rb`; 2026-12-28): an `<img>` with no `src` attribute fires no `error` where its `<picture>` or `srcset`
  selects no source; `moveBefore()` of an `<img>` or a `<source>` into, out of or within a `<picture>` selects again, where HTML's
  moving steps have a move out alone; a lazy image that has loaded once loads a new `src` at once wherever it is, where HTML puts off
  each load; and one put off selects again among its sources as it is resumed, which HTML has for `sizes=auto` alone, and until then
  has no `currentSrc`. A change of its `crossorigin`'s state, or an adoption, asks again for an image still coming, where HTML leaves a
  pending request of the same URL alone; one a document not fully active never asked for is `complete`; and the images of one URL and
  CORS mode under way are one request and one timing entry, `no-store` or not.
- An image a page has loaded is `complete` at once in another document of its origin while the HTTP cache keeps it fresh, where
  HTML's list of available images is each document's own; an image CSS names and an `<img>` of its URL are one request and one
  timing entry; and a `cors` and a no-CORS request of one URL are made one after the other (`image_sharing_spec.rb`; 2026-12-28).
- In css-animations-2 §4.2 (`style_engine_animations_spec.rb`; 2026-12-28): a keyframe made of several blocks comes where the last of
  them does, not the first, and takes no property a later keyframe of its offset has; and one that declares
  `animation-composition: replace` is apart from one that declares none.
- In CSS View Transitions (`view_transitions_spec.rb`; 2026-12-28): `:active-view-transition-type(*)` is a syntax error; and the
  rejection of a transition's `finished` promise, its update callback having failed, is reported as unhandled, where the text marks
  it handled.
- An installed variable font is set only at a named instance fontconfig lists: `font-variation-settings`, optical sizing,
  `font-stretch` and a slant do nothing to its axes, where css-fonts-4 §7.2 varies it; and an `opsz` in an `@font-face`'s own
  `font-variation-settings` beats automatic optical sizing, which §7.2 applies later (`variable_fonts_spec.rb`; 2026-12-28).
- An underline goes on under a bitmap emoji, where CSS Text Decoration 4 §2.9 has it skip any glyph's ink
  (`colour_fonts_spec.rb`; 2026-12-28).
- `font-size-adjust: ic-width` and `ic-height` adjust a face with no `水` as if its advance were 1em, where css-fonts-5 leaves it
  as it is (`font_size_adjust_spec.rb`; 2026-12-28).
- A `text-shadow` is of a text's fill alone, not of its `-webkit-text-stroke`; the translucent glyphs of a canvas text composite
  one over another, over the shadows of all; and `text-emphasis` does nothing in `::first-line` and `::first-letter`, where
  css-pseudo-4 has it apply (`text_ink_spec.rb`; 2026-12-28).
- The `text-shadow` of an SVG text is as many CSS pixels away, and as soft, whatever scales the text, where SVG 2 has a length in user
  units (`text_ink_spec.rb`; 2026-12-28).
- A canvas's `fillRect()` with one side of 0, under an operator that applies to the whole canvas, clears it, where HTML has it do
  nothing (`canvas_raster_spec.rb`; 2026-12-28).
- `beforeunload` is asked for each hyperlink followed in one task before the next is told to `navigation`, and before the document of
  another window or frame an earlier one went to is made, where HTML asks in parallel (`beforeunload_timing_spec.rb`; 2026-12-28).
- Of frames inserted together a `javascript:` URL's runs first, a `srcdoc`'s document comes next and a fetched one's last, where HTML
  has them in the order they were inserted; and a frame's document that a `javascript:` URL's string replaces as it loads fires no
  `load` (`javascript_url_frame_spec.rb`; 2026-12-28).
- An `<img>` whose request is refused is `complete` before its `error` is fired (`image_update_spec.rb`; 2026-12-28).
- An `<img>` set to a URL its document has loaded, which a policy has come to refuse since, fires `error`, where HTML takes it from
  the list of available images and asks no policy (`image_update_spec.rb`; 2026-12-29).
- A preload of a script, a style sheet or a font answered with a status that is not ok fires `error`, where HTML has a network
  error alone do so (whatwg/html#1142; `async_subresources_spec.rb`; 2026-12-29).
- Two `<link rel=preload>`s of one URL, or one inserted again, share the request still under way whatever its caching, where HTML's
  "preload" makes one for each (`async_subresources_spec.rb`; 2026-12-29).
- A request let go of before its response, that of an image given another `src` too, has a Resource Timing entry
  (`resource_timing_spec.rb`; 2026-12-28).
- As the system focus leaves a window, its focused element has its `change`, `blur` and `focusout` before the Window's `blur`, and
  `:focus` matches nothing in it (`document_focus_state_spec.rb`; 2026-12-28).
- An element taken out from under the pointer leaves no `out` for its parent to hear, and the mouse events that were due at it go to
  what is there now (`pointer_still_spec.rb`; 2026-12-28).
- What an http page of a loopback host asks for is no mixed content, where Mixed Content §4.3 has any potentially trustworthy
  document prohibit it; and a frame whose navigation is blocked as mixed content keeps its document and fires no `load`, where the
  network error makes one of its own; nor is what a service worker's `WindowClient.navigate()` takes a frame of such a page to
  (`mixed_content_spec.rb`, `sw_client_navigate_mixed_content_spec.rb`; 2026-12-29).
- `upgrade-insecure-requests` leaves the URLs of loopback hosts as they are, where Upgrade Insecure Requests §4.1 exempts no host
  (`mixed_content_spec.rb`; 2026-12-29).
- A document at an `https:` URL navigated to that URL spelled `http:`, which `upgrade-insecure-requests` upgrades, has its entry
  replaced, though `navigation` is told of a `push`, where HTML compares the URL as written, and pushes (`mixed_content_spec.rb`;
  2026-12-29).
- A link the user declines to leave the page for lets the link or `location` navigation it took the place of go on, where HTML's
  navigate has ended that one before it asks (`beforeunload_timing_spec.rb`; 2026-12-29).
- Of `Link` headers (`link_header_spec.rb`; 2026-12-30): a preload with an invalid `as` does not stop the later ones, where HTML's
  "process link headers" returns; `prefetch` and `modulepreload` are obtained, where the text does nothing; and one with an `anchor`
  is left alone, which the text does not ask about.
- As its environment changes, an image selects again though a request of it is pending, fires no `load` for the URL it shows at
  another density, and is dropped where no source is left, where HTML returns, fires, and returns (`image_environment_spec.rb`;
  2026-12-30).
- A `<style>` with a duplicate attribute keeps its nonce, which CSP's "Is element nonceable?" takes from any element
  (`nonce_spec.rb`; 2026-12-30).
- A `javascript:` URL is checked against the policy of the document it runs in too, not its source's alone (whatwg/html#4651;
  `policy_container_navigation_spec.rb`; 2026-12-30).
- Of service workers (`sw_page_exchange_spec.rb`; 2026-12-30): `ServiceWorker.postMessage()` from a document that is not fully active
  throws an InvalidStateError, which its steps don't; registering a script behind a redirect is a SecurityError, where the network
  error is a TypeError; and `waitUntil()` holds the event no microtask longer than the promise it is given, itself and no new one, which
  Web IDL makes.
- An `integrity` entry with an empty digest, or a character that is not base64's, is ignored, where SRI's "parse metadata" keeps it to
  match nothing (`fetch_integrity_spec.rb`; 2026-12-30).
- A timer set in a microtask of a timer's task has that task's nesting level, where HTML asks the running task, then the microtask
  (`timer_nesting_spec.rb`; 2026-12-30).
- In css-shapes-1 (`shape_outside_spec.rb`; 2026-12-29): a line beside only part of a float's margin box also meets the parts of its
  shape above and below the line, where the text has the line's own height; and a `shape-outside` image is fetched for an element
  that has a box and does not float, where the property applies to floats alone. An `inset()` whose sides add up to more than its box
  is not reduced, where §3.1 has the sides "proportionally reduce the inset effect to 100%": it has no size, at the left or top side it
  names, and so for the start of an `offset-path`; and a float's shape wholly past its margin box leaves the lines at that edge, where
  §6.1 has it "clipped to the float's margin box", nothing left of it (`shape_outside_spec.rb`; 2026-12-30).
- Of the effects of an SVG element (`svg_effects_spec.rb`; 2026-12-30): a `<feImage>` of an image the page may read can be the map of
  a `<feDisplacementMap>`, where Filter Effects 1 §15.1 taints every one; the `bias` of a `<feConvolveMatrix>` is added to each
  premultiplied component, not scaled by the alpha; a mask of one image alone that has none to show leaves the element unmasked, where
  css-masking-1 §7.1 has "an image layer of transparent black"; and `backdrop-filter` on a shape does nothing, where
  filter-effects-2 §2 applies it to graphics elements too.
- An SVG document's root `<svg>` is clipped to its size whatever its `overflow` (`svg_effects_spec.rb`; 2026-12-30).
- Percentages in what a `<clipPath>` or a `<mask>` holds are of the viewport of the `<svg>` it is in, where css-masking-1 §6.1 has the
  user coordinate system of the element referring to it; and the viewport of a file `url(file.svg#id)` names has no size for its
  media queries and the `vw` in it (`svg_external_resources_spec.rb`; 2026-12-29).
- A later import map's top-level rule is dropped only where its key is a specifier already resolved or a `/`-ended prefix of one, where
  HTML drops each that a resolved "specifier starts with" (`import_map_registration_spec.rb`; 2026-12-30).
- A body removed after the parse, or once rendering has begun, holds no rendering, where HTML asks only whether "the body element of
  document is null"; and what the parser puts in the head after a script made the body holds it, where by that text it would not
  (`render_blocking_spec.rb`; 2026-12-30).
- In Trusted Types (`trusted_types_spec.rb`; 2026-12-30): `execCommand()` takes a TrustedHTML, where HTML has a `DOMString`; the
  `'script'` of `require-trusted-types-for` is known in lower case alone, where the ABNF's strings are case-insensitive; and the
  `javascript:` URL of a parsed frame's `src` never runs under it, whatever the default policy returns, where the text runs what that does.
- An XMLHttpRequest (`xhr_streamed_body_spec.rb`; 2026-12-30) fires no last `progress` where all of its body has been told, leaves a
  character cut in two out of its `responseText` while loading, and tells of parts within 50 ms of the last by a timer, where XHR
  fires one always, decodes what has come, and returns.
- Two `<link rel=prefetch>`s of one URL share the request under way and its timing entry, where HTML has each make one
  (`prefetch_spec.rb`; 2026-12-30).
- The first paints of a document in a frame nobody can see wait until it is seen, where Paint Timing has them whatever the frame
  (`paint_timing_spec.rb`; 2026-12-30).
- A disabled `<textarea>` or list box that scrolls takes no focus, where HTML has "the scrollable regions of elements that are being
  rendered and are not inert" focusable (`focus_spec.rb`; 2026-12-30).
- In the Clipboard API (`clipboard_bindings_spec.rb`; 2026-12-30): `write()` of more than one item is a NotAllowedError, where the text
  writes the first; so is a Blob of another type than the one it is given for, where the text writes it by its own; a PNG that does not
  decode is a DataError, the text's a NotAllowedError; and the Blob `getType()` gives for a `web ` format keeps that prefix in its type.
- The `offsetParent` of a fixed box slotted into a shadow tree that holds its fixed containing block is the next positioned box out, or
  the body, where CSSOM View has null (`offsets_spec.rb`; 2026-12-30).
- The `offsetX` and `offsetY` of a mouse event, a click too, are whole numbers, a pointer event's not, and stay the offset once it has
  been dispatched, where CSSOM View has a double, and `pageX` after that; and the `movementX` and `movementY` given to `new MouseEvent()`
  are cut to whole numbers, Pointer Lock's doubles (`pointer_gesture_spec.rb`; 2026-12-30).
- `XMLSerializer` keeps an `xmlns` that repeats the parent's, and writes no prefix an element has given to another namespace, where DOM
  Parsing leaves the one out and takes the other from its map (`dom_parser_spec.rb`; 2026-12-30).
- The type of an XMLHttpRequest's `blob` response leaves out the parameters of the response's own Content-Type, where XHR has the final
  MIME type whole (`xhr_response_type_spec.rb`), and `Response.blob()`'s has the values of its parameters in lower case, Fetch's as they
  came (`fetch_response_spec.rb`; 2026-12-30).
- `createImageBitmap()`'s `flipY` turns an image already turned by its EXIF data, which HTML disregards (`canvas_image_spec.rb`;
  2026-12-30).
- A date or a time field does not block implicit submission, HTML's list of the fields that do having them
  (`form_submission_states_spec.rb`; 2026-12-30).
- A control keeps the form the parser gave it until the two are parted, by `moveBefore()` too, and a fragment's parse gives none, where
  HTML asks whether the two are "no longer in the same tree" (`form_data_spec.rb`, `form_submission_states_spec.rb`; 2026-12-30).
- `createContextualFragment()` makes the scripts in its templates run too, DOM Parsing's the fragment's own alone
  (`range_fragment_spec.rb`; 2026-12-30).
- `history` and `customElements` are the same objects once a frame's initial `about:blank` has gone, where HTML has the new document's
  (`frame_initial_about_blank_spec.rb`; 2026-12-30).
- `link.as` reads `''` for `worker`, `sharedworker`, `serviceworker`, `audioworklet` and `paintworklet`, HTML's keywords for it
  (`idl_reflection_spec.rb`; 2026-12-30).
- An ISO-8859-8 document has no `unicode-bidi` of its own, where HTML's §15.3.5 gives it one (`document_encoding_spec.rb`; 2026-12-30).
- Setting an option's `selected` to what it already is leaves the option clean and its select as it was, and so does taking the
  `selected` attribute from one that is not selected, where HTML makes the option dirty and resets the select (whatwg/html#9682;
  `select_ask_for_reset_spec.rb`; 2026-12-31).
- A transition whose element is hidden, removed or given another value as it ends, in its `finished` reaction, a `finish` or
  `transitionend` listener or that frame's animation frame callback, is canceled, where css-transitions-1 §5 has it complete "prior to
  the first style change event" after its end (`css_transition_animation_objects_spec.rb`; 2026-12-31).
- `updatePlaybackRate()` on a running script animation of a frame that is gone leaves it pending at the rate it had, where Web Animations
  §4.4.15.2 applies the new one as "animation's current time is unresolved" (`web_animations_spec.rb`; 2026-12-31).
- What a shared worker's script throws as it is run fires an ErrorEvent at its SharedWorkers, where HTML reports up from a dedicated
  worker alone (`shared_worker_error_spec.rb`; 2026-12-31).
- `slot.assign()` signals a slot given other nodes than it was last given where those are not the ones assigned to it: one is not its
  host's child, or its root assigns by name and the node is not the slot's by name already, where DOM signals only as the assigned
  nodes change (`slot_signal_spec.rb`; 2026-12-31).
- The upload's events of a same-origin XMLHttpRequest fire where the page has got its `upload` by the end of the request's `loadstart`,
  whether or not anything listens yet, and its `timeout` where it has got it by the time that is due, where XHR sets its upload listener
  flag by the listeners there are as `send()` is called (`xhr_phases_spec.rb`; 2026-12-31).
- A `font-family` of one identifier given in quotes is written without them, `"emoji"` and `"ui-serif"` too, where CSSOM keeps a
  string — but not a keyword both know, `"serif"` or `"math"` (`cssom_declarations_spec.rb`; 2026-12-31).
- A range's value has 15 digits, a whole number all of its own, and an exponent from 1e18, where HTML has the best representation of the
  number; an input that a listener of its press made another control has no click, nor has what it is in; and a range its `input`
  listener moved takes no focus (`range_slider_spec.rb`, `click_activation_spec.rb`; 2026-12-31).
- A window shows a frame of another origin by its container's `name`, to its own origin and to others, where HTML's document-tree child
  navigable target name property set takes only the frames of the window's origin (`cross_origin_objects_spec.rb`; 2026-12-31).
- `scroll()`, `scrollTo()` and `scrollBy()` called on another origin's window throw the SecurityError, where Web IDL rejects the promise
  CSSOM View has them return (`cross_origin_objects_spec.rb`; 2026-12-31).
- The fill of an SVG line there and back has its points alone in it, for `isPointInFill()` and a hit, where SVG 2 has a point on the
  path's edge inside (`svg_stroke_spec.rb`; 2026-12-31).
- A CSS animation or transition whose effect a script took away has its end event at the next frame whatever its current time, one
  before its start too, where css-animations-2 §4.2 and css-transitions-2 §6.1 have it in the before phase
  (`css_transition_animation_objects_spec.rb`; 2026-12-31).
- Of `content-visibility` (`content_visibility_auto_spec.rb`; 2026-12-31): an `auto` box remembers its size with no `auto` in its
  `contain-intrinsic-size`, where css-sizing-4 §5.2.1 has it need that keyword, and forgets it as `content-visibility` goes, or once
  it is out of the document for a frame, where the text keeps it on the element; `scrollIntoView()` of something in a skipped box, or a
  fragment to it, shows the box first, where css-contain-2 §4.5 scrolls by the size it has skipped; the `scrollWidth` and
  `scrollHeight` of a box that skips its contents take them in once a script has measured something in them, where §4 has the box
  contained in size, as if empty; and a CSS animation or transition running as its contents come to be skipped runs on, its events, its
  `finished` promise and its style waiting until they are shown, where §4 has "Existing animations do not advance in their timeline".
- A media element in contents hidden by `content-visibility: hidden` fires its events as they come, where css-contain-2 §4.5 holds them
  until it is shown (WPT `media-events-deferred-while-skipped.html`; 2026-12-31).
- An access key acts for an element that is `hidden`, or in one that is, where HTML passes it over; and an `accesskey` of several
  characters is none, where HTML splits it at its spaces (`access_key_spec.rb`; 2026-12-31).
- A shadow root keeps its `adoptedStyleSheets` as its host goes into a template's contents and out of them, where the text empties them
  at every adoption (`adopted_stylesheets_spec.rb`; 2026-12-31).
- An insertion is checked again once the steps of its removals have run, and refused with the removals standing, where DOM checks once
  (`insertion_validity_spec.rb`; 2026-12-31).
- Of scroll-driven animations (`scroll_timelines_spec.rb`; 2026-12-31): an `animation-range` that names a view's range on a scroll
  progress timeline, which scroll-animations-1 gives none, keeps the offset beside the name; `updateTiming({iterations: Infinity})` of
  an animation on a progress timeline is a TypeError, where the text has each iteration last no time; and the list a `ViewTimeline`
  takes as its `inset` may have the string `'auto'`, where the text has a `CSSNumericValue` or a `CSSKeywordValue`.
- `createImageBitmap()` takes the `imageOrientation` `'none'` as `'from-image'`, where HTML has it no value any more ("It was renamed to
  "from-image""); and its `resizeQuality` `'pixelated'` takes each pixel's nearest one whatever the size, where HTML scales to an
  integer multiple so and the rest of the way by bilinear interpolation (`canvas_image_spec.rb`; 2027-01-01).
- A canvas's `clear` operator clears under the shape alone, a transparent one too, and all that the clip leaves where the shape casts a
  shadow, where HTML composites any shape, on a bitmap without end, "within the clipping region" (`canvas_raster_spec.rb`; 2027-01-01).
- A Text node that `splitText()`, `insertNode()` or `surroundContents()` splits records its shorter data before the new node's insertion,
  where DOM's split inserts first (`range_contents_spec.rb`; 2027-01-01).
- The resolved value of `grid-template` has the tracks of an axis as they are listed (`repeat(2, 1fr)`), where its longhands have the
  sizes in px, of which CSSOM has a shorthand serialized (`grid_track_listing_spec.rb`; 2027-01-01).
- `<link rel=modulepreload as=text>` fires `error` and requests nothing, though both import text modules, where HTML has "A module preload
  destination is "json", "style", "text", or a script-like destination" (`preload_destination_spec.rb`; 2027-01-01).
- A vertical replaced box of a ratio alone asks nothing of an `auto` grid row, where CSS Grid 2 §12.1 has it "assume the available space
  that it would have if any row with a definite max track sizing function had that size and all other rows were infinite"
  (`layout_writing_modes_spec.rb`; 2027-01-01).
- In quirks mode (`quirks_percentage_height_spec.rb`; 2027-01-01): the search for a percentage height's basis stops at a multi-column
  container, and the root and the body give theirs less their margins, borders and padding, where Quirks §3.5 passes over every block
  container of an `auto` height, to the initial containing block; and a table with no row or row group has no height of its own whatever
  it declares, with a caption or a column too, and keeps its borders, where §3.10 has "border-style property of none", and leaves a table
  with one of those two as it is.
- A clock value of an SVG animation may start with its point (`.5s`), where SMIL's grammar has "Timecount ::= DIGIT+" before it
  (`svg_animation_timing_spec.rb`; 2027-01-01).
- `transform-origin`, `white-space` and `text-overflow` are animated by no SVG animation element, where css-transforms-1 ("Animation type:
  by computed value"), css-text-4 and css-overflow-4 have them animatable (`svg_animation_spec.rb`; 2027-01-01).
- `endElement()` and `endElementAt()` of an SVG animation that is not active do nothing, where SMIL 3 has each call create "a single
  instance time (in the appropriate instance times list)": one before a `begin=2s` leaves it to begin
  (`svg_animation_timing_spec.rb`; 2027-01-01).
- What an SVG animation shows of an element's `class` is what `getElementsByClassName()` goes by, where DOM has its `class` attribute's
  value (`svg_animation_spec.rb`; 2027-01-01).
- While an SVG animation gives an element its `href`, `href.baseVal` reads and writes the plain `href`, `''` with none, where SVG 2 has "the
  deprecated 'xlink:href' attribute being returned if it is present and the 'href' attribute is not" (`svg_animation_spec.rb`; 2027-01-01).
- A media element selects its resource once the task is over, after every microtask of it and the scripts and listeners still to run in
  it, where HTML has "the user agent must queue a microtask" (`media_state_spec.rb`; 2027-01-01).
- Of two declarative refreshes due together the later one is followed, where HTML has "If document's will declaratively refresh is true,
  then return" (`declarative_refresh_spec.rb`; 2027-01-01).
- A parser-blocking script in the head holds rendering until it has run, though it is taken out or moved meanwhile, where HTML has
  "Whenever a render-blocking element element becomes browsing-context disconnected, unblock rendering on element"
  (`render_blocking_spec.rb`; 2027-01-01).
- In quirks mode a list item's lines keep their strut, where Quirks §3.4 has "the element's line-height must be ignored" for any block
  container (`quirks_mode_layout_spec.rb`; 2027-01-01).
- Setting a `style` attribute to the text it has does nothing: a `var()` in it keeps the base URL it was parsed at, and a policy the page
  has taken since does not judge it, where HTML parses and judges it again as it "has its value changed", which DOM's "change an
  attribute" has any set do (`base_url_moves_spec.rb`, `content_security_policy_spec.rb`; 2027-01-01).
- `:lang()` goes by the first language of a `Content-Language` that names several, where HTML has "the language of node is unknown"
  (`element_state_native_spec.rb`; 2027-01-01).
- A form's sandbox is asked about again once `formdata` has been heard, where HTML repeats only "If form cannot navigate, then return"
  (`sandbox_spec.rb`; 2027-01-01).
- An IntersectionObserver in a frame of another site clips its target to what the page shows of the frame, in the frame's own coordinates,
  where IntersectionObserver §3.2.7 has "Map intersectionRect to the coordinate space of container" for any frame
  (`intersection_observer_spec.rb`; 2027-01-01).
- A page's parser inserts an element its own constructor or callback has put elsewhere already, moving it, where HTML has "element's parent is
  non-null" among the conditions to return at (`live_parse_build_spec.rb`; 2027-01-01).
- A hidden row, row group, column or column group of a table is `display: none` and `visibility: visible`, where HTML §15.3.8 has
  "tr, tr[hidden] { display: table-row; }" and `visibility: collapse` (`ua_stylesheet_tables_spec.rb`; 2027-01-01).
- A style query compares colours by a powerless component too, where css-color-4 §12 has "convert any powerless components to missing
  components" (`container_queries_spec.rb`; 2027-01-01).
- A negative `SVGLength` a script sets reads back as it was set, where SVG 2 §4.3.7 has the object synchronized with the initial value an
  invalid one is treated as; the working group kept that text, which Firefox says it can't implement (w3c/svgwg#1210): one set by `value`,
  `valueInSpecifiedUnits` or `newValueSpecifiedUnits()`, `valueAsString` being where the two part; and an `<svg>` whose `width` or `height`
  is set so has none, where that initial value is `auto` (`svg_values_spec.rb`; 2027-01-02).
- `textLength` of an SVG text is 0 once its attribute is taken away or is no length, where SVG 2 has the text's advance
  (`svg_values_spec.rb`; 2027-01-02).
- A grid item of a percentage size in an intrinsic track is aligned by a baseline of its own, where CSS Grid 2 §11.4 has it "not participate
  in baseline alignment" (`layout_grid_baseline_spec.rb`; 2027-01-02).
- More of `execCommand`, over the same draft (`exec_command_draft_spec.rb`; 2027-01-01): an aligned block is joined with no aligned neighbour,
  and a `<center>` stays; `outdent` leaves the part of a quotation that stays its attributes, splits the elements its lines are in, where the
  draft makes new `<blockquote>`s in them, and takes the `<br>` that ends the line out with it; and the white space beside a block that
  is indented stays out of the quotation, as that between blocks and round a list's items stays where it is written under any of these
  commands.
- And more (`exec_command_draft_spec.rb`; 2027-01-02): a list command makes an item of each `<br>` line of a paragraph, leaves a sublist in
  the item it changes, as `indent` and `outdent` do, and toggled at a caret makes a list apart from the one before it; its state is false of
  a selection that ends at the start of the block after the list, and of an item and its sublist of the other kind; `formatBlock` leaves the
  comments before a bare line out of the block it makes; a line joined to a list item's brings no style, nor a colour for its links; a
  selection that ends after a non-editable element stays there; and Enter in the empty item of a list that is its own editing host leaves
  it, is a `<br>` in a `<form>`, and splits no `<div>` round a `<section>` or the like.
- A key that deletes nothing fires `beforeinput` and no `input`, which WPT's `input-events-typing.html` has (`editing_lines_spec.rb`;
  2027-01-02).
- `execCommand('cut')` at a caret in something editable, where a user's gesture allows one, returns true, where Clipboard API §8.2 has false
  (`clipboard_actions_spec.rb`; 2027-01-02).
- No reaction of a promise runs for a document that has been left, in its own realm, where HTML runs the job (`frame_realm_spec.rb`;
  2027-01-02).
- `innerWidth` and `innerHeight` of a frame a fraction of a pixel wide or high are whole numbers, where CSSOM View has the viewport's
  size (`zoomed_natural_size_spec.rb`; 2027-01-02).
- A navigation that began as a POST, and a page's refresh to its own URL, go past a
  fresh response the HTTP cache has; going back to a POST's page shows the response it
  had, with no request, but one sent with `no-store` or `Vary: *`.

**Kept to the text, against both engines**, by the first exception: an iframe
removed from the page fires no `pagehide`, `visibilitychange` or `unload`
(whatwg/html#10194: Chromium is trying the text's way; 2026-12-24); and a
`commandfor` button in a form, untyped or a reset one, has no target popover
(whatwg/html#12184, crbug.com/530875852, bugzil.la/2051243); and
`position-try-fallbacks` tactics go by the containing block's writing mode, not the box's own
(csswg-drafts#12869, #13076, bugzil.la/1995256; 2026-12-26); and
the reactions of form-associated custom elements to `moveBefore()` come in HTML's order (whatwg/html#13242, crbug.com/584647624,
bugzil.la/2091800; `custom_element_parser_spec.rb`; 2026-12-30); and a `TextDecoder` starts afresh after a `decode()` that threw
(whatwg/encoding#369, bugzil.la/2094779; `encoding_api_surface_spec.rb`; 2026-12-30); and an SVG timeline set back to before a `beginElement()` forgets
that begin (crbug.com/40957718, bugzil.la/2098601; WPT `backwards-seek-resets-dynamic-begin-times.html`; 2027-01-01); and an element of `display: contents`
takes focus (whatwg/html#9425, crbug.com/1366037; `focus_spec.rb`; 2027-01-02).
By the second, determinism: no page the HTTP cache has from before a session's
`reset!` answers a navigation after it, where both show it again
(`navigation_http_cache_spec.rb`; 2026-12-26).
And for what a test has no use of: a `<link rel=icon>` and `/favicon.ico` are not fetched, where both engines fetch them after `load`
for their tabs; HTML names no time to, and the app would only have more requests to answer (`link_manifest_spec.rb`; 2026-12-30).

**Ahead of the text**, where one engine alone has the feature and the issue, the tests and the engines at work on it have what the text
is to say (measured in Chrome 159; 2027-01-01): a NUL in a processing instruction's data is U+FFFD, the end of input in a
`<template for>` takes its markers out (whatwg/html#13036), a `<template for>` patches where its `shadowrootmode` attaches no shadow
root (whatwg/html#13075; `template_for_spec.rb`, `html_processing_instructions_spec.rb`), and a processing instruction's
`setAttribute()` and `toggleAttribute()` refuse a name or a value XML has none of, which Chrome 159 still takes (whatwg/dom#1524;
`processing_instruction_spec.rb`).
And of `reading-flow` (whatwg/html#10613; `reading_flow_spec.rb`; 2027-01-02): what is in an item or a container of `tabindex=-1` is out of Tab's
order with it, as in Chrome, where HTML's text, which has no reading flow yet, leaves it in; but what is slotted into an item that is a host stays in
it, where Chrome's Tab never comes to it.

**Where one engine alone has the feature, and does what the text doesn't say:** a dialog whose `overlay` transitions keeps its modal layout until that
ends, as in Chrome, where HTML's sheet gives it to `dialog:modal` alone (`overlay_transitions_spec.rb`; 2027-01-02).

## 2. No library-shaped hacks

It is tempting to add `if node.tagName == 'TRIX-EDITOR' …` or check
for `data-controller="key-value"`. Don't.

The fix has to come from one of two places:

- **Spec compliance.** The DOM, HTML, and Web platform specs describe
  the contracts (`beforeinput` cancel-and-default, `<template>` content
  fragment, `readystatechange` on `document.readyState` transitions,
  `<option value="">` serialization, …). Fix the contract and every
  library that depends on it works for free.
- **Real-browser observable behavior.** Where Chromium and Firefox agree on
  what the spec leaves open or says otherwise ("When the spec and the engines
  disagree", rule 1), match what they actually do. Verify with a small repro
  page if necessary.

If the failing test is one library on top of standard surfaces, the
fix lives in those surfaces. Specifically:
- Trix not seeing typed text → fix `set` for contenteditable to fire
  `beforeinput` with `inputType` / `data` / `getTargetRanges` on the
  prototype, not "detect Trix".
- Tagify not rendering tags → fix DOMParser cross-document node
  identity, not "detect Tagify".
- Avo's polymorphic belongs-to submitting wrong field → fix
  `<template>` content inertness, not "detect Avo".

Library-shaped hacks accumulate and turn the driver into a museum of
workarounds that drift out of sync with each library's next release.

## 3. Performance is part of the contract

The reason this driver exists at all is that it's an order of
magnitude faster than booting a real browser per test. That speed
budget is non-negotiable.

When adding driver code:
- Hot paths (`record_action`, `find_css` / `find_xpath`, `dispatch_event`,
  every dom_op) should short-circuit cheaply when a feature is off.
  Cache env-var decisions at construction; don't re-read per call.
- DOM serialization (`Browser#html`) is expensive — it walks the whole
  document. Avoid serializing in hot paths; defer to write-time.
- JS-side allocations matter too. The `console.*` wrapper is per-call
  on every app log; the FormData iterator is per-form-submit. Keep the
  primitive-only fast path.
- Per-result O(N) scans (e.g. ancestor walks for visibility / template
  filtering) get hit hundreds of times per `find` on Avo-scale pages.
  Prefer constant-time gates or the native arena's helpers (selector
  matching and `closest` run in Rust over the arena) over hand-rolled walks.
- When in doubt, profile against the Avo / Forem / Redmine suites
  before shipping. A correctness fix that doubles the run time is a
  regression.
