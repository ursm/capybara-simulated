# capybara-simulated — engineering principles

This driver runs Capybara tests in-process, in V8 driven through rusty_racer.
The DOM's nodes live in a Rust arena (`ext/csim_native/src/dom.rs`) behind JS
bindings (`lib/capybara/simulated/js/src/`, bundled to `js/bridge.bundle.js`);
the style engine (stylo, `style.rs`) styles the page and the Rust walk lays it
out (`walk.rs` builds the records from the computed styles, `layout.rs` lays
them out). The codebase has a few load-bearing rules; deviations have
repeatedly cost us regressions or paint us into a corner.

## 1. Spec conformance is the bar; real-browser behavior is how we check it

This driver exists to run real app suites in-process, so it has to
behave like a real browser. The **primary, objective correctness bar is
spec conformance**, measured by the vendored web-platform-tests gate
(`spec/wpt_gate/`, defined in `spec/support/wpt_gate.rb` — the same tests
Chromium / Firefox hold themselves to). Fix the spec contract and every
library built on it works for free.

The app suites (Avo / Discourse / Forem / Redmine / Mastodon) are the
**integration check and regression early-warning** — they catch
real-world breakage WPT can't: library interaction, ordering across many
APIs, the actual workflows the driver exists for. But they are **not a
frozen-behavior contract**. Keeping every existing app test green with no
changes is *not* a goal. When spec conformance conflicts with a behavior
an app test happened to rely on, favor the spec: make the driver
spec-correct and update the test. Do **not** grow a driver hack to
preserve a quirk (that's rule 2), and don't spend effort chasing
driver-dependent edge cases just to lift a green count.

This is what lets us make foundational pieces more spec-faithful even
when it shifts app-test timing — e.g. moving the timer / event-loop model
from the pragmatic wall-sync clock toward a real HTML event loop (task
queues + microtask checkpoints + spec timer ordering).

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
   as it does over Blink. The reason must quote both texts, so the entry
   can be re-checked when the test is updated. "It's only a draft" is
   no argument either way: most CSS specs never leave Working Draft, and
   the latest draft is the spec. Example: css-transitions inherited
   transitions — the 2013 WD's "must not start a transition" vs the
   current WD / ED §3 "both transitions will run" (Firefox);
   `properties-value-inherit-001/003` `events` subtests.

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
  figures where they differ (`script/golden_vs_chrome.rb`).
- **FLEX SIZING is IN SCOPE** — the "flex / grid track sizing" clause above was
  written before the box layout existed and was retired 2026-08-31.
  `flex_row_sizes` / `flex_column_sizes` (`layout.rs`) break lines and distribute
  free space over `flex-grow` / `flex-shrink` today; the css-flexbox allowlist earns out exactly
  six `.tentative` files and nothing for sizing, and the ~1000 remaining
  subtests are coarse-model gaps (e.g. the scrollable overflow region), not a
  missing algorithm. css-grid is vendored since 2026-12-21 (its testharness
  files), its failures in scope — only `grid-lanes/` (masonry, an unratified
  Grid 3 draft) is earned out. (See the `flex-sizing-in-scope` memory.)
- **Text is MEASURED, not estimated** (since v0.8.x): run widths come from the
  font file's own `hmtx` advances and line boxes from its `hhea` metrics, for
  the face fontconfig resolves the CSS family to — the same face Chrome gets on
  the same machine. So a wrong text width is a bug to diagnose, not "we don't
  have glyph metrics". What is still missing is SHAPING (kerning / ligatures)
  and the real line-breaking algorithm.
- **Bidi is IN SCOPE** (ruled 2026-12-21) — it used to sit in the SHAPING
  parenthesis above, and it does not belong there: the Unicode Bidirectional
  Algorithm (UAX #9) reorders RUNS by their characters' bidi classes and the
  `direction` / `unicode-bidi` properties, reading no font table, as IDNA reads
  none — the `unicode-bidi` crate, not a shaping engine. Mixed-direction text's
  visual order moves gBCR / Range rects / `elementFromPoint` and the paint, so a
  failing bidi geometry test is a backlog item, not an exclusion. Text with no
  right-to-left character under no `direction: rtl` / `unicode-bidi` skips it.
- **`display: contents` is MODELED** — the clause above listed it as an
  unmodelled *rendering* subsystem beside glyph shaping, and that was retired
  2026-09-20. It generates NO BOX: for layout the element is replaced by its
  children, in its place (CSS Display 3 §3.1). In the walk, `children`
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
  purpose, because picking the wrong one by default is how the bug below
  survived as long as it did.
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
  The gap this entry used to name is CLOSED (2026-09-22) — when TWO layouts
  still existed, the Rust walk and a JS one, held against each other by parity
  sweeps, which is what "both engines" and "parity" mean below. A box-less element
  resolved a USED WIDTH of its own, so a percentage-sized `::before` / `::after`
  of one resolved against that instead of against the parent's content box —
  40px where Chrome says 50 — and likewise through `padding`, through a `margin`
  that is no box's edge at all, and through a declared `width` that replaced the
  basis outright. A phantom box, and it was the OTHER engine's block flow that
  kept it: once one enumeration is what lays the children out, there is no box
  for the percentage to find. `css/cssom/getComputedStyle-pseudo.html` came off
  the allowlist with it, and the walk took the shapes it used to refuse.
  The cost of getting there is the lesson worth keeping: the phantom box was
  load-bearing for every list that had NOT been converted, and the failures it
  had been hiding were each invisible in a different way. A baseline read
  `child._lb.y` off a box that no longer existed and killed a corpus file
  mid-run, so a crash arrived as an ok-count ten lower. The scrollable-overflow
  walk found no `_lbExt`, skipped the subtree and reported a scroller
  unscrollable — no mismatch, no decline, no crash. The clearance scan's
  identity test stopped matching and reported a float written AFTER a box as one
  it must clear. And the runs spliced out of the element lost its font,
  `white-space` and `line-height` in BOTH engines at once — right before the
  flatten and wrong after it, with parity never broken and so no sweep able to
  see it. Parity is blind to a shared error, and a single enumeration is only
  safe when the plain name is the one that looks through.
  The allowlist still holds nine subtests mentioning `display: contents`: an
  animation inside one, a flex item's computed `min-width`, five form controls'
  computed `display`, a wheel-event target change, and `commitStyles` in a
  `display: none` subtree. None is a layout gap. All nine are re-tested every
  run — the gate turns RED on an allowlisted subtest that starts passing.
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
(`realmHooks.evictWindowProxy`'s successor, platform-globals.js); and a window
`window.open` made in its opener's isolate — or a frame, whose initial about:blank
was read while its `src`'s navigation was under way — keeps its Window when its initial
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
alternative is asynchronous navigation fetches and "Run Service Worker". List and justify these
explicitly; don't let them multiply.

Caveat: real-browser behavior is the tiebreak only where the spec does
not say. Where the spec is silent or ambiguous, match Chromium / Firefox
observable behavior (rule 2) — and where both engines agree on something
the spec leaves open, follow them. Where the spec DOES say and one engine
departs from it, the spec wins: Chrome is not the only browser, and a
Blink quirk is not a contract (e.g. Chrome keeps a `<br>` a line break
whatever `display` / `float` / `position` it declares; the spec, and
Firefox, apply them). Check a second engine before calling a behavior
"what browsers do" — Firefox is at `/usr/bin/firefox-bin` (headless
`--screenshot`; it has no `--dump-dom`). Measure either one's figures for a
spec with `FONTCONFIG_FILE=spec/fonts/fonts.conf` (its absolute path): the
specs run in those vendored fonts, not the machine's. A behavior real browsers
*do* have, that an app depends on, is in scope and must work.

## 2. No library-shaped hacks

It is tempting to add `if node.tagName == 'TRIX-EDITOR' …` or check
for `data-controller="key-value"`. Don't.

The fix has to come from one of two places:

- **Spec compliance.** The DOM, HTML, and Web platform specs describe
  the contracts (`beforeinput` cancel-and-default, `<template>` content
  fragment, `readystatechange` on `document.readyState` transitions,
  `<option value="">` serialization, …). Fix the contract and every
  library that depends on it works for free.
- **Real-browser observable behavior.** Where the spec is silent or
  ambiguous (e.g. `innerText` falling back to `textContent` when an
  element isn't being rendered), match what Chromium / Firefox actually
  do. Verify with a small repro page if necessary.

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
