# capybara-simulated

*A simulated browser environment with DOM, JavaScript, CSS and box layout—without a browser.*

capybara-simulated is an in-process Capybara driver. You shouldn't have to drop a system test down to a lower layer just because a real browser is expensive — a test written from the user's point of view should describe what the user actually does, not the HTTP requests your test code assembles.

capybara-simulated lets you keep those user-facing system tests without paying the cost of a real browser: nothing to download or boot, no WebDriver to set up. Everything runs in-process, and the JavaScript your app actually loads — Turbo, Stimulus, React, … — runs as-is, so you're verifying real behavior rather than a mock.

Its correctness is held continuously to the same
[web-platform-tests](https://github.com/web-platform-tests/wpt) that
Chromium and Firefox use.

capybara-simulated is not a complete replacement for real-browser testing. But it sits between `rack_test` and a real browser, running the majority of system tests that don't depend on pixel-accurate rendering.

## Is it a fit?

**A good fit when** your tests are JavaScript-driven but don't depend on pixel-accurate rendering:

- **No browser to install or boot** — no Chrome, no WebDriver, no Node toolchain; everything runs in-process. On the system suites of the five apps below (measured 2026-12-18 against Chrome 159, each app under its own browser driver), a whole run takes **0.4–0.5×** the browser's wall time on Avo, Forem and Redmine (Hotwire and server-rendered Rails apps), about **0.6×** on Discourse (a large single-page app) and about **0.9×** on Mastodon, whose few examples are mostly app boot. Part of the lead on Avo and Forem is the HTTP cache the driver keeps across tests, as Selenium's Chrome does, where Cuprite and Playwright start every test from a cold one (see [Other factors](#other-factors)); Redmine runs under Selenium, cache for cache. A single small spec file run from cold is about even: Rails' boot dominates it.
- **Deterministic** — a virtual clock and synchronous in-process execution remove the wall-clock timing, network, and rendering races that make headless-browser suites flaky.
- **Real front-end JS runs**: inline `<script>` + event handlers, MutationObserver, custom elements, `<template>`, Shadow DOM, ES modules and import maps, **Hotwire (Stimulus + Turbo)**, Trix.
- **Drop-in**: the Capybara DSL is unchanged — register `:simulated` and go. Just this gem; its JS engine (V8) comes with it.
- **Held to spec**: a vendored [web-platform-tests](https://github.com/web-platform-tests/wpt) conformance gate — the same DOM / HTML tests Chromium and Firefox hold themselves to, their reference tests included (the driver renders both the test and its reference and compares the two images) — plus the full system suites of five real apps — Redmine / Forem / Avo / Mastodon / Discourse — run against the driver in [capybara-simulated-vs-world](https://github.com/ursm/capybara-simulated-vs-world).

**Reach for a real browser** (Selenium / Cuprite) **when** your tests need what this driver doesn't simulate **by design** — there's no text shaping engine, so **pixel-accurate rendering** (glyph shaping — kerning, ligatures — and the real line-breaking algorithm) is out. There *is* a box layout — block and inline flow, floats, positioned boxes, flexbox, grid and tables, with text measured from the font files — so `getBoundingClientRect()`, `elementFromPoint()`, `obscured?`, the spatial selectors, scrolling and drag-and-drop all work against real boxes, and `save_screenshot` paints a real PNG of them. But where a line of text breaks can differ from a browser's, and everything below it moves with it: it answers "where is this, and what's on top", not "how exactly would this render". A screenshot shows what a test saw; it is not a visual-regression baseline.

Most of the rest runs in-process — including the things that usually mean "you need a real browser": **`within_frame`**, **multiple windows / tabs**, **WebSocket + Action Cable**, **EventSource**, and **Web Workers** all work. Each has constraints (settle timing, the layout model); see [Capabilities & limits](#capabilities--limits).

## Install

```ruby
gem 'capybara-simulated', group: :test
```

`bundle install`. Requires Ruby ≥ 3.3. The gem ships its JS bridge under `lib/capybara/simulated/js/` and the vendored JS deps under `vendor/js/`, so there's no Node toolchain at consume time.

### System libraries

**fontconfig** — text is MEASURED from the font file fontconfig resolves each CSS family to (the
same face a browser gets on the same machine), so a box's height and a line's wrapping depend on
the fonts installed; a canvas draws its text in that face too. The driver opens the library at
`require` and says so if it is missing (Linux distributions ship it; on macOS, `brew install fontconfig`). Images, video
frames and canvas files are decoded and encoded inside the driver: nothing else needs installing.

### JS engine

JavaScript runs on V8, via [rusty_racer](https://github.com/ursm/rusty_racer) — a rusty_v8-based Ruby binding with the native ES Module API, `ScriptCompiler::CachedData` snapshots, and per-frame realm contexts the driver builds on. It is a dependency of the gem, so there is nothing to add to your Gemfile: the V8 engine is linked into the driver's native extension, and rusty_racer supplies the Ruby API around it.

### Native extension

That extension (`csim_native` — the V8 engine, the native DOM and the layout) is Rust. **Platform gems** ship it
precompiled for **x86_64-linux** and **aarch64-linux** (glibc 2.35 or newer) and **arm64-darwin**, on Ruby 3.3, 3.4,
4.0 and 4.1: there `bundle install` compiles nothing. Their extension is also optimized by a profile of what it runs,
which a source install's is not: the driver's own work takes about a tenth less time in it (measured on x86_64-linux).

Anywhere else — another platform (Intel macOS, musl, Windows), or a Ruby the platform gems carry no build for — Bundler installs the
source gem, which compiles the extension during `bundle install`. That machine needs:

- **Rust 1.95 or newer** (`cargo`, e.g. via [rustup](https://rustup.rs));
- **libclang**, for the bindings to Ruby's headers (`libclang-dev` on Debian / Ubuntu, `clang` on Fedora; Xcode's on
  macOS) — set `LIBCLANG_PATH` where it is not found;
- a **C++20 compiler** (GCC 12+ or Clang 14+: the URL parser, [Ada](https://github.com/ada-url/ada), is C++);
- **network access** during the build: crates.io, GitHub for rusty_racer and the pinned forks of stylo, html5ever and
  rav1d, and the prebuilt V8 the `v8` crate downloads from rusty_v8's GitHub releases (`RUSTY_V8_ARCHIVE` /
  `RUSTY_V8_MIRROR` point it at a local copy);
- **time and disk**: a cold build compiles some 300 crates — 10 to 15 minutes on a CI runner, a few GB of build files.

### Licenses

The gem is MIT-licensed. Every gem's JavaScript bundles third-party code — web-streams-polyfill (MIT) — and a platform
gem's extension statically links more — V8 (BSD-3-Clause) and the libraries it is built with, the stylo style engine
and its selector matcher (MPL-2.0), html5ever, the rav1d AV1 decoder (BSD-2-Clause), the OpenH264 decoder
(BSD-2-Clause) and others: their notices are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), which every gem
carries. OpenH264 is compiled from its source, and
Cisco's royalty-free H.264 patent license covers only the binaries Cisco itself distributes — so it does not cover this
decoder; weigh that where H.264 patents matter to you.

## Use

`require 'capybara/simulated'` registers the `:simulated` driver.

### RSpec

```ruby
# spec/spec_helper.rb (or spec/rails_helper.rb)
require 'capybara/rspec'
require 'capybara/simulated'

Capybara.javascript_driver = :simulated
# Optional: use :simulated for non-JS specs too.
# Capybara.default_driver = :simulated
```

Tests tagged `js: true` (or `type: :system, js: true` in Rails) run in the driver:

```ruby
RSpec.describe 'sign-in', type: :system, js: true do
  it 'logs the user in' do
    visit '/login'
    fill_in 'Email',    with: 'alice@example.com'
    fill_in 'Password', with: 'hunter2'
    click_button 'Log in'
    expect(page).to have_text('Welcome, Alice')
  end
end
```

For Rails system tests, set the driver via `driven_by`:

```ruby
RSpec.describe 'sign-in', type: :system do
  before { driven_by :simulated }
  # ...
end
```

### Minitest

`Capybara.javascript_driver` is RSpec-only — `ActionDispatch::SystemTestCase` ignores it. Set the driver explicitly:

```ruby
# test/application_system_test_case.rb
require 'capybara/minitest'
require 'capybara/simulated'

class ApplicationSystemTestCase < ActionDispatch::SystemTestCase
  driven_by :simulated
end
```

### Plain Capybara DSL (no framework)

```ruby
require 'capybara/dsl'
require 'capybara/simulated'

Capybara.app = MyRackApp
Capybara.default_driver = :simulated

include Capybara::DSL

visit '/'
click_link 'About'
puts page.text
```

### Downloads

A navigation whose response is not a document is a download, as in a browser — and unlike `rack_test`, which shows any
response as `page.body`. That covers a `Content-Disposition: attachment` response, a `<a download>` link, and any
response whose type no document is made of (HTML "load a document"): `text/csv`, `application/zip`,
`application/octet-stream`, a response with no `Content-Type` whose body is binary, and the like. The page stays where it
was, and `current_url` keeps reporting the document it shows (`about:blank` for a window that has none yet). A PDF is
no download: the driver has a PDF viewer, as Chrome and Firefox do (`navigator.pdfViewerEnabled` is true), and a PDF
navigation shows its (empty) viewer document at the PDF's URL. A response with no `Content-Type` is sniffed (MIME
Sniffing): a body that begins with one of the tags the sniffer knows (`<html`, `<p`, `<div`, …) renders as HTML, any
other text — one beginning with `<h2>`, say — as plain text. The file is saved to the first of these that is set:

1. `ENV['CSIM_DOWNLOADS_DIR']`
2. `Capybara.save_path`
3. `./tmp/downloads`

```ruby
click_link 'Export CSV'
expect(File.read('tmp/downloads/report.csv')).to include('id,name')  # with neither of the first two set
```

### Permissions and geolocation

What a browser's automation would grant a page, `page.driver` grants the session — of the permissions, the clipboard's
(`clipboard-read`, `clipboard-write`; any other name raises `ArgumentError`):

```ruby
page.driver.grant_permissions('clipboard-read', 'clipboard-write')  # back to the defaults with clear_permissions
page.driver.set_geolocation(latitude: 35.6, longitude: 139.7)       # what navigator.geolocation reports
page.driver.set_geolocation(denied: true)                           # its error: PERMISSION_DENIED
```

### Driver options

`:simulated` is registered with the defaults. To change one, register a driver of your own:

```ruby
Capybara.register_driver :simulated_mobile do |app|
  Capybara::Simulated::Driver.new(app, viewport: [390, 844], external_network: true)
end
```

- `viewport:` — `[width, height]` of every window, in CSS pixels (default 1024×768).
- `user_agent:` — the `User-Agent` the session sends and `navigator.userAgent` reports.
- `touch:` — `true` for a touchscreen pointer.
- `autoplay:` — `true` lets a `<video>` or `<audio>` play with sound though no user has interacted with the page, as
  Chrome's `--autoplay-policy=no-user-gesture-required` does. Off by default, as in Chrome and Firefox: an audible
  element's `play()` is rejected with a `NotAllowedError` (and `autoplay` starts nothing) until the user clicks, types
  or taps on the page — a muted element, or one at volume 0, plays either way, and one made audible while it plays is
  paused. A test that calls `play()` from a script with no click before it either mutes the element or turns this on.
- `popup_blocking:` — `true` turns the pop-up blocker on, as the Chrome and Firefox a user runs have it: `window.open`,
  a `target="_blank"` link's `click()` or such a form's `submit()` opens nothing — `window.open` returns `null` —
  unless the page's window has transient activation (a click, a key or a tap within the last five seconds), which the
  window it opens consumes: a second one in the same handler is blocked too, and the console says which. Capybara's
  own actions are a user's, so `window_opened_by { click_link … }` opens its window either way; a script the test
  runs (`execute_script("window.open(…)")`) is a script's, and is blocked. Off by default, as in every test driver's
  browser: Selenium, Playwright and Cuprite start Chrome with `--disable-popup-blocking`.
- `external_network:` — whether a request may go to a host your app does not serve (a CDN, a video embed, a payment
  widget, an API). Off by default: nothing leaves the process. Such a request fails as a browser's does when the
  network refuses it: a page or a frame gets the browser's network-error document (a frame's `load` still fires), an
  image or a script its `error` event, a `fetch()` a rejected promise, a WebSocket or an `EventSource` its failure.
  `true` sends every other host's request to the network, at that network's speed (where the network refuses one, the
  app is asked for it); an Array of `host` or `host:port` sends only those:

  ```ruby
  Capybara::Simulated::Driver.new(app, external_network: ['localhost:4020'])   # a local streaming server
  ```

  Each entry is a host — a name (an internationalized one in either form), an IPv4 address, or an IPv6 address in
  brackets (`[::1]`) — optionally followed by `:port`; a host alone allows every port of it. No scheme, path or
  whitespace, and no wildcards (`*.example.com` names no host — list each one): `Driver.new` raises an `ArgumentError` for
  those. Names compare case-insensitively, a trailing dot ignored.

  The hosts your app serves are read as each request is made, so a test may set `Capybara.app_host` whenever it likes
  (a tenant's subdomain per test):

  - the app's host and port: `Capybara.app_host` where it is set, else `Capybara.server_host` and
    `Capybara.server_port` — and, for the default server host `127.0.0.1` with no `app_host`, the stand-in
    `http://www.example.com`, which the driver treats as a secure context as it does the loopback address;
  - another name at that port, where a real server would answer it too: a name of the app's site
    (`admin.shop.test` beside `shop.test`), or any name where the port is not 80 or 443 (none of these with the
    stand-in);
  - `localhost`, `127.0.0.1` and `[::1]` at `Capybara.server_port`;
  - the origin of any document the app itself served in this session (until `reset!`): a page loaded under an
    `app_host` the test has since changed still reaches the app with its own requests.

  Anything else is another host — `localhost` at another port among them: a local streaming server, a Vite dev server.
  Name it in the Array to reach it.

### Environment variables

Set them before the run starts: the V8 ones are read once, as the engine starts, and the rest as the driver first
needs them. A switch (an "on" / "off" below) is on for `1`, `true`, `on` or `yes` and off for any other value — case
and surrounding space ignored — and an unset or empty one keeps its default.

| Variable | Default | Effect |
| --- | --- | --- |
| `CSIM_TRACE` | `on-failure` | How much each test's trace records: `off`, `on-failure` or `full` (see [Trace](#trace)); any other value raises `ArgumentError` as a window opens. |
| `CSIM_TRACE_DIR` | unset | Where the RSpec / Minitest integration writes each test's trace (see [File output](#file-output)). |
| `CSIM_DOWNLOADS_DIR` | `Capybara.save_path`, else `./tmp/downloads` | Where a download is saved (see [Downloads](#downloads)). |
| `CSIM_SNAPSHOT_CACHE_DIR` | `~/.cache/capybara-simulated/snapshot` | Where the V8 startup snapshot of the bundled JavaScript is kept between runs. |
| `CSIM_SNAPSHOT_CACHE` | on | Off builds the snapshot afresh in every process and writes none. |
| `CSIM_SCRIPT_CACHE_DIR` | `~/.cache/capybara-simulated/script-cache` | Where compiled bytecode of large page scripts is kept between runs, keyed by the script's content and V8's version. |
| `CSIM_SCRIPT_CACHE` | on | Off compiles every script afresh and writes no bytecode. |
| `CSIM_V8_FLAGS` | unset | V8 flags, whitespace-separated, with or without the leading `--` (see [Memory](#memory-with-many-parallel-workers)). |
| `CSIM_V8_MAX_OLD_SPACE_MB` | `4096` | V8's old-space limit. A script that exceeds it fails its test with `RustyRacer::V8OutOfMemoryError`; the run goes on. |
| `CSIM_V8_STACK_KB` | `2000` | V8's stack size. |
| `CSIM_V8_CALL_TIMEOUT_MS` | `0` (none) | Ends a single call into the engine that runs longer than this with `RustyRacer::ScriptTerminatedError`, whose message names the looping script frame — for a suite where a page's infinite loop would otherwise hang the run. |
| `CSIM_CONSOLE_STDERR` | off | On echoes every page `console` message to stderr as it is logged. |

Both caches are safe to share between processes and to delete at any time; each entry is checked against what it was
made from, and a stale or damaged one is ignored. Neither grows without bound: an entry no process has read or written
for 7 days is deleted (a read keeps it), so a V8 upgrade's or an old bundle's leftovers go by themselves. On CI, keep
the directories between jobs to skip the snapshot build and the compiles; where they cannot be written, the driver
goes on without them.

**Tuning knobs.** The defaults are what the driver is tested with; change one to diagnose a timing or memory problem,
not as configuration to keep:

| Variable | Default | Effect |
| --- | --- | --- |
| `CSIM_POLL_TICK_STEP_MS` | `100` | How far each Capybara poll moves the page's virtual clock, in ms. |
| `CSIM_FF_HORIZON_MS` | `600` | An idle page waiting on a timer due within this many ms has its clock moved straight to it; `0` turns the fast-forward off. |
| `CSIM_FF_TRANSIENT_GUARD_POLLS` | `6` | How many idle polls the page is held before it is fast-forwarded, so a test can still see the state before a debounce fires. |
| `CSIM_USER_ACTION_DRAIN_MS` | `0` | Runs everything due within this many ms of virtual time right after each user action, before Capybara looks — faster, but a transient state a test waits for can be skipped. |
| `CSIM_CLOCK_WALL` | off | On restores the old clock that advanced with wall time instead of by fixed poll steps. |
| `CSIM_V8_GC_PRESSURE_MB` | `1024` | Heap (external memory included) past which the driver asks V8 for a full collection; `0` never. |
| `CSIM_V8_RESET_GC_MB` | `64` | Heap growth since the last such collection past which a session's reset collects; `0` never. |
| `CSIM_SCRIPT_CACHE_MIN_BYTES` | `65536` | The smallest script whose bytecode goes to the on-disk cache. |

The other `CSIM_*` variables the source reads are internal: diagnostics for working on the driver itself
(`CSIM_V8_PROF`, `CSIM_HEAP_DIAG`, `CSIM_HOSTFN_TRACE`, `CSIM_SCRIPT_CACHE_DEBUG`, `CSIM_STYLE_VERIFY`,
`CSIM_ARENA_VERIFY`, `CSIM_NL_REUSE_VERIFY`, `CSIM_DRIVER_FRAMES`) and a hook for its own test harness (`CSIM_LOCAL_ALL_HOSTS`). They may
change or go without notice.

## Trace

Each Capybara action (`visit`, `click`, `set`, …) is recorded as a step in a per-test trace: URL before / after, console output and network requests during the step, plus elapsed and per-step durations. Where the action itself raises (and only then, by default) the post-action DOM is captured too. With [file output](#file-output) on, a failing example's trace also gets one **screenshot** of the state it ended in.

Recording is **on by default** — fully in-memory, no files written unless you opt in via `CSIM_TRACE_DIR`. Wall-time overhead is run-to-run-variance equivalent because the expensive parts fire only where they cannot cost a test anything: the DOM is serialized on an action error and only once per action however many times Capybara retries it, and the screenshot is painted after the example.

### Modes (`CSIM_TRACE=…`)

| value | recording | DOM snapshot | screenshot |
|---|---|---|---|
| (unset) / `on-failure` | yes (default) | per step on action error only | one, of the state a failing example ended in (file output only) |
| `full` | yes | after every action — debug-heavy | per action too — debug-heavy |
| `off` | nothing recorded, `record_action` early-exits | — | — |

A screenshot is painted from the layout the driver already holds (see [Screenshots](#works-with-constraints)), so it shows what the test *saw*, and rides inline as a `data:` URL so a trace stays one file and the viewer still opens from `file://`.

**Where** it is taken matters more than it sounds. A paint is 33 ms for a small page and 236 ms for a 2000-row table, so painting an action's *failure* would put it inside Capybara's retry window. Capybara retries for the whole wait: one failing click records **183 attempts** in its 2 s window here, and photographing them turned a click waiting on an overlay to clear from 35 ms into 563 ms, which is enough to turn an action a retry would have rescued into a failure.

So by default the trace paints exactly once, **after** the example and only if it failed, where no wait window is running. That paint is the [file output](#file-output) integration's: it is taken just before the trace is written, while the page is still the one the example ended on (in RSpec, in an `after` hook the integration prepends to the configuration's, so it runs before Capybara's session reset — though after an example group's own `after` hooks; in Minitest, before the test's own teardown resets the session), and stored as the trace's `metadata[:screenshot]`. An in-memory trace read from your own hook carries no screenshot — call `page.save_screenshot` there for one. `CSIM_TRACE=full` adds a shot per action that *succeeded* — never a failing attempt, for the reason above, and the successful attempt is the interesting frame of a retried action anyway. Each shot is ~60-75 KB of inline base64, so a long trace in `full` mode is a multi-MB single-file HTML.

### Inspecting traces

In an after-hook:

```ruby
after(:each) do |example|
  next unless example.exception && (trace = page.driver.current_trace)

  trace.steps.each {|step| puts "#{step.description} -> #{step.url_after}" }
  puts trace.steps.flat_map(&:console).map {|c| "#{c[:severity]} #{c[:message]}" }
  puts page.html  # the state the example ended in
end
```

A step's `dom_after` holds the page as that action left it where the action itself raised (or after every action in
`full` mode); a failure Capybara raises while *finding* an element, or an expectation's, leaves it `nil`.

### File output

Require the test-framework integration in your `spec_helper` /
`rails_helper` (RSpec) or `test_helper` /
`application_system_test_case.rb` (Minitest):

```ruby
require 'capybara/simulated/rspec'     # RSpec
require 'capybara/simulated/minitest'  # Minitest / Rails system tests
```

With `CSIM_TRACE_DIR=/path/to/dir` set, each example that recorded a trace is written to `<dir>/<slug>-<digest>.json` after it runs — the title made filename-safe, then 12 hex digits that tell apart examples whose titles slug alike; both integrations are inert when the env var is unset.

```sh
CSIM_TRACE_DIR=tmp/csim-traces bundle exec rspec spec/system
```

The metadata block on each trace includes `title`, `file`, `outcome` (`passed` / `failed`), and the exception message — enough to index a CI artifact directory by failure.

### Viewing traces

The recorded JSON stays plain data; to look at one, render it into a self-contained HTML viewer with the bundled CLI:

```sh
capybara-simulated trace tmp/csim-traces/checkout_flow-3f2a9c1e7b04.json
# wrote /tmp/checkout_flow-3f2a9c1e7b04.html   (then opens it in your browser)
```

By default the HTML is written to a temp file and opened in your browser. The viewer works straight from `file://` — the trace JSON is embedded inline, and there is no webfont or CDN to reach for, so it opens offline from a CI download.

It opens **on the step that failed** (that is what you came for, and on a long trace it is nowhere near the top), keeps that failure in a banner while you read any other step, and marks the step list: `!` where an action failed, `·` where one only logged a warning or error. Per step you get the URL before / after, console output, network requests — click a row for its headers and bodies — the error, and the post-action DOM snapshot as HTML. Screenshots sit in a side rail, which distinguishes the state the example ENDED in from the state at one step. `j` / `k` move, `f` jumps to the failure, and **Load JSON…** / drag-and-drop swaps in any other trace file.

`-o PATH` writes the HTML somewhere specific (`-o -` to stdout); `--no-open` skips launching the browser. Browser launching uses [launchy](https://rubygems.org/gems/launchy) when it's installed (`gem 'launchy'`, recommended for reliable cross-platform / WSL opening) and falls back to the platform opener (`xdg-open` / `open` / `start`) otherwise.

### Programmatic

For finer control, call `driver.start_tracing(...)` / `driver.stop_tracing(path: ...)`. The shape mirrors `capybara-playwright-driver`:

```ruby
RSpec.describe 'flaky payment flow', type: :system, js: true do
  it 'completes a checkout' do |example|
    page.driver.start_tracing(case_id: 'PAY-1431')
    visit '/checkout'
    fill_in 'Card', with: '4242424242424242'
    click_button 'Pay'
    expect(page).to have_text('Thank you')
  ensure
    page.driver.stop_tracing(path: "tmp/traces/#{example.full_description.gsub(/[^\w.-]+/, '_')}.json")
  end
end
```

`start_tracing` takes any metadata to record with the trace; `stop_tracing` writes it as JSON to `path` (directories
created as needed) and returns the path — or, with no `path`, returns the `Trace` itself.

### Trace JSON schema

```jsonc
{
  "version": 1,
  "metadata": { "title": "...", "outcome": "passed", "...": "..." },
  "steps": [
    {
      "index":       0,
      "kind":        "visit",       // visit / click / set / send_keys / select / unselect / submit / refresh / go_back / go_forward
      "description": "visit /checkout",
      "url_before":  null,
      "url_after":   "http://www.example.com/checkout",
      "dom_after":   null,          // populated only on action error or in `full` mode
      "shot_after":  null,          // …and the same moment PAINTED, as a `data:image/png;base64,…`
                                    // URL — `CSIM_TRACE=full` only, and only for an action that
                                    // SUCCEEDED. A failing example's final state is painted once
                                    // into `metadata.screenshot` instead (see above).
      "console":     [{ "severity": "info", "message": "Stripe.js loaded" }],
      "network":     [{ "method": "GET",    "url": "/checkout", "status": 200 }],
      "elapsed_ms":  0,
      "duration_ms": 38,
      "error":       null
    }
  ]
}
```

## Performance characteristics

The driver builds a base snapshot once per process — the bundled bridge plus the vendored JS deps, as a V8 `Snapshot`. That snapshot warms a single long-lived isolate whose context is reset to a clean realm per navigation (`Context#reset`), so every navigation lands on a clean, warm JS context near-instantly.

### Library snapshot policy

Per visit, `<script src>`-referenced libraries (jQuery, Stimulus, …) re-evaluate fresh against the new page. They are **not** baked into a per-app snapshot — preserving library state across page navigations is what real browsers don't do, and trying to do it broke `$.ready` Callbacks queues whose user-app callbacks referenced page-specific DOM.

### Other factors

- **`<script src>` parsing** dominates `visit` on JS-heavy pages. Each external script is fetched through the in-process Rack app, compiled, and run in V8 — a large one from bytecode the on-disk script cache kept from an earlier run (see [Environment variables](#environment-variables)).
- **Style resolution** runs in Servo's style engine (stylo), natively: stylesheets are parsed once per distinct source and cached by content, so repeat visits reuse the parsed sheets, and a restyle after a mutation recomputes only what the mutation can have changed.
- **HTTP cache**: in-process fetches go through an RFC 9111 cache, one per session, like a persistent browser profile's. `Capybara.reset_sessions!` keeps it, as Chrome and Firefox keep theirs across a Selenium session's reset: a response is reused for as long as its own `Cache-Control` / `Expires` / validators allow (fingerprinted bundles, still-fresh `<script src>` / `<link rel=stylesheet>` sources and `@font-face` files), and what the app serves with no freshness (Rails' `max-age=0, private, must-revalidate` pages and JSON) is asked of it again, so test-local server state reaches the page. A page itself is never kept for the next test, however fresh (Chrome and Firefox would show it again): a navigation after a reset asks the app, unless a service worker answers it with what its own script fetched or cached. Cuprite and Playwright start every test from a cold cache instead (a new browser context per reset). A test whose app serves *new* bytes at a cacheable URL it already served — a stylesheet digested from a DB row that a rolled-back example reuses — gets the cold cache a fresh Playwright / Cuprite context starts with via `page.driver.clear_http_cache` (or `Capybara::Simulated.clear_http_cache` from a hook). Parsed stylesheets, compiled bytecode and decoded images are memoized by content, so they never go stale and are not affected.
- **DOM ops stay native** — the document tree lives in the native extension, and a find (CSS or XPath), a `has_?` or an event dispatch walks it there in one call from Ruby; only the resulting handle ids come back. Modify-heavy tests (SortableJS dragging thousands of items) run at engine speed, not at the speed of a Ruby round trip per node.
- **Polling** (Capybara `default_max_wait_time`) advances a *virtual* JS clock — timers fire as polling steps the clock forward, not in real time. A page that schedules `setTimeout(x, 2000)` doesn't block for 2 s; the callback fires once polling has advanced the clock past it, and an idle page waiting on a near timer has its clock moved straight to it.

### Memory with many parallel workers

A test worker's memory is mostly your app's (Rails and the test's own objects), then V8's heap. Where the number of
parallel workers is bounded by RAM rather than by cores, two settings trade a little CPU for memory. Neither is a
default: both are the host's to choose.

- `CSIM_V8_FLAGS=--heap-growing-percent=50` — `CSIM_V8_FLAGS` hands V8 flags (whitespace-separated, with or without the
  leading `--`) to the engine before its first isolate. This one caps how far V8 lets its heap grow between two major
  collections, so garbage is collected sooner: less memory, more GC work.
- `MALLOC_ARENA_MAX=2` — glibc's own setting (Linux), read by every process of the run: fewer malloc arenas for the
  process's threads to spread freed memory over.

Measured on 2026-12-18 (Linux x86-64, 32 CPUs, one worker; PSS of the test process sampled every 2 s; difference from
the default):

| Suite | Setting | Median PSS | Peak PSS | Instructions | Wall |
| --- | --- | --- | --- | --- | --- |
| [Avo](https://github.com/avo-hq/avo) system specs (396 examples, 3 runs each) — 1014 MB median, 1194 MB peak, 176 s | `heap-growing-percent=50` | −91 MB | −171 MB | +1.2% | within noise |
| | `MALLOC_ARENA_MAX=2` | −31 MB | −68 MB | −0.5% | within noise |
| | both | −162 MB | −221 MB | +1.2% | within noise |
| [Redmine](https://www.redmine.org) system tests (122 runs, 1 run each) — 547 MB median, 599 MB peak, 43 s | `heap-growing-percent=50` | −63 MB | −103 MB | +1.9% | equal |
| | `MALLOC_ARENA_MAX=2` | −9 MB | −48 MB | +0.5% | +1.4 s |
| | both | −74 MB | −117 MB | +2.3% | equal |
| [Discourse](https://github.com/discourse/discourse) system specs (98 examples, 1 run each) — 1810 MB median, 2237 MB peak, 68 s | `heap-growing-percent=50` | ±0 | −275 MB | +7.8% | (run disturbed) |
| | `MALLOC_ARENA_MAX=2` | −279 MB | −392 MB | −0.3% | (run disturbed) |
| | both | −409 MB | −719 MB | +7.1% | +1.2 s |

The memory comes back at every size; what it costs depends on how much JavaScript the app runs — about 1% of the
run's instructions on Avo, 7–8% on Discourse, whose pages are a large single-page app. Measure your own suite before
keeping either.

## Capabilities & limits

Most features run in-process; the notes below are mostly "works, but…", followed by the short list of things that need a real browser **by design**.

### Works, with constraints

- **Layout-backed geometry** — a box layout (block flow with margin collapsing and floats, inline runs, absolute / relative / fixed and shrink-to-fit, flexbox, grid track sizing and placement, CSS Tables 3 table layout, percentage, viewport and container units, `display: contents`, overflow clipping, the flat tree through shadow roots and slots, and cross-realm frames) backs the page-visible geometry, so there is *one* geometry that both the driver and the page's own JS read. That gives you `obscured?` (real occlusion, including out through nested iframes), the spatial selectors (`:above` / `:below` / `:left_of` / `:right_of` / `:near`), `scroll_to` / `scroll_by` clamped to the real scrollable range, geometry that follows `resize_to` (so a mobile-breakpoint test measures mobile boxes), and `drag_to` — which drives jQuery UI, SortableJS, Dragula and jsTree. Text runs are measured with the font's own advance widths, inline content shares a line and is put in visual order by the Unicode Bidirectional Algorithm (`direction`, `dir`, `<bdi>` / `<bdo>`, `unicode-bidi`), tables get real CSS Tables 3 column sizing, and a flex container breaks its items into lines and resolves each line's items together (CSS Flexbox §9: `flex-wrap`, bases, grow / shrink, the automatic minimum, gaps, `auto` margins, `justify-content` / `align-items` / `align-content`), so on the block, inline, absolute, flex, grid and table shapes an app page is built from the boxes it reports match Chrome's to the sub-pixel (measured against headless Chrome, fixture by fixture). It is laid out only when something asks for geometry, and again only once something it reads has changed. What it does *not* do: glyph shaping (kerning / ligatures, Arabic joining) and the real line-breaking algorithm — see [Out of scope](#out-of-scope-by-design--use-selenium--cuprite).
- **Screenshots** — `save_screenshot` (and `full: true` for the whole document) rasters the laid-out page: backgrounds (colours, pictures, gradients, `background-clip: text`), borders of every style with rounded corners and `border-image`, box shadows, outlines, collapsed table borders, images, inline SVG, canvases, a video's poster or first frame, the documents of its frames, text runs in the font they were measured in with their decorations and shadows, form controls with their values and their widgets (a checkbox's tick, a select's arrow, a date's fields, a file input's file names, in Chrome's look), transforms, `opacity`, `filter` and `backdrop-filter`, blending (`mix-blend-mode`, `background-blend-mode`), `mask`, `overflow`, `clip` and `clip-path` clipping, scroll offsets, and paint order by stacking context (CSS 2.1 appendix E — the order `elementFromPoint` hit-tests in, so what a screenshot shows on top is what a click lands on). It reads the same boxes every geometry query reads, so a screenshot shows what the driver believes — which makes it useful for seeing what a failing test saw, and unsuitable as a pixel baseline. A page that takes no screenshot decodes no background image. Not painted: a filter or a mask in another document (`filter: url(other.svg#f)`), a mask image on an SVG element, scroll bars, the caret, a selection, and a `<progress>` or `<meter>` the page restyles.
- **`within_frame` / `switch_to_frame`** — each `<iframe>`, `<frame>`, and `<object>` or `<embed>` that holds a document runs its own scripts in its own per-frame realm; the DSL routes finds, reads, interactions, `evaluate_script`, and navigation into the active frame, nested frames included — the target frame's realm is rebuilt from the fetched document, the top page untouched.
- **Multiple windows / tabs** — each window has its own document, sessionStorage and history (cookies + localStorage shared). `open_new_window` / `within_window` / `switch_to_window` / `window_opened_by` drive them; JS `window.open` opens a real window, `window.opener` links back, and `postMessage` crosses windows. A window in the background keeps running — its timers, its loads, the messages sent to it — as the active one is driven and polled. `target="_blank"` opens with no opener (modern-browser default). A link's or a form's new window (`target="_blank"`, or a name no window has) opens inside the click or the `submit()` that follows it, as `window.open` opens one — three clicked in one handler are three windows — and the document it was opened for loads as a task of the new window's, after what the handler queued for now. `postMessage` carries real structured data (V8's own serializer, not a lossy JSON hop) — `undefined` / `Map` / `Set` / `Date` / `BigInt` / typed arrays / cyclic graphs all round-trip — and a `transfer`-list buffer moves **zero-copy** (backing store handed over, source detached). `resize_to` moves the whole viewport: `innerWidth` / `innerHeight`, the `@media` cascade, `matchMedia` change + `resize` events, **and** the layout the geometry surface reports — so a mobile-breakpoint test measures mobile boxes. Each window has its own viewport. `maximize` / `fullscreen` restore the window to the display's size: the driver's `viewport:` (1024×768 by default).
- **Content Security Policy** is enforced, and its violations are reported: `securitypolicyviolation` events, and the requests of `report-uri` and of `report-to` (`Reporting-Endpoints`, `ReportingObserver`). A report to one of the app's own hosts is a real request to the Rack app, on a thread no page and no Capybara wait is held by (`Capybara.reset_sessions!` waits for those still queued, up to its usual 10 seconds for the app's requests under way); one to any other host goes nowhere. A test that asserts on what the app did with its reports waits for those under way with `page.driver.await_reports`.
- **WebSocket + Action Cable** — `new WebSocket(url)` works in-process over the `rack.hijack` socket the Rack app hijacks (hand-rolled RFC6455, including subprotocol negotiation). The real `@rails/actioncable` consumer connects, subscribes, and receives broadcasts, so `turbo_stream_from` live updates work. Constraints: server pushes land at settle (not instant); the Cable app must use the **async / in-process** adapter (a real Redis adapter needs real Redis). `EventSource` is likewise real (a background reader thread, its events delivered at settle), and Web Workers run on isolates of their own, on clocks that follow their window's.
- **`fetch` / XHR** — answered in-process by your Rack app, whose whole response body is read before the page sees any of it: a response body streams to the page only as the chunks of an already complete body, so a server that pushes over time needs an `EventSource` or a WebSocket. A request's own body may be any `BodyInit`, a `ReadableStream` (`duplex: 'half'`) included.
- **Visibility** — Capybara's `visible?`, and so every find's visibility filter, is WebDriver's element displayedness: the check Selenium's `isDisplayed` atom makes, as ChromeDriver, geckodriver and Capybara's own copy of it make it — computed natively from the element's computed style and its laid-out box (`display`, `visibility`, `opacity`, a zero size, and ancestors whose `overflow` clips it away). So content revealed by `:hover` (`tr:hover .icon`) is displayed only once the pointer is over it, as in a real browser: `find('tr', text: 'foo').hover` moves the pointer there, after which `find('.icon')` finds that row's icon. A bare `find('.icon')` before any hover finds none displayed. `:focus` / `:focus-within` follow the real focus, as Capybara's actions move it.

### Out of scope (by design — use Selenium / Cuprite)

- **Pixel-accurate rendering.** Text is measured from the font's advance widths but not SHAPED (no kerning or ligatures — right-to-left text is reordered, but each run measured unshaped), and lines break by a simplified rule rather than the full line-breaking algorithm, so where a paragraph wraps — and so everything laid out after it — can differ from a browser's. Anything asserting *rendered appearance* — exact text wrapping, a sticky header's pixel offset, whether two boxes overlap by 3px — needs a real browser. That includes comparing screenshots: `save_screenshot` paints from this same layout, so it will differ from a browser's PNG wherever the layout does.

## Architecture

Pages run in-process in V8, driven through [rusty_racer](https://github.com/ursm/rusty_racer), which the native extension links as a library. The engine is that extension, in Rust; JavaScript is the page's interface to it; Ruby is the Capybara-facing host.

- `ext/csim_native/` — the native extension (`csim_native`): V8 (rusty_racer) plus the engine. The DOM's nodes live in an arena (`dom.rs`); the platform's processing models run over it — the HTML parser, the event loop and its virtual clock, navigation and session history, fetch with its HTTP cache and cookie store, workers and service workers, structured clone, and the rest. Servo's style engine (stylo, `style.rs`) styles the page; the box layout reads the computed styles — `walk.rs` builds the layout records, `layout.rs` lays them out (block, inline, floats, positioned, flex, grid, tables) — measuring text from the font files fontconfig resolves (`font.rs`), and the page-visible geometry, hit testing and the painter behind `save_screenshot` (`paint.rs`) all read the boxes it leaves. Capybara's finds are answered over the arena too: CSS by Servo's `selectors` crate (`selector.rs`), XPath by `xpath.rs`.
- `lib/capybara/simulated/js/src/` — the JavaScript bindings: the Web IDL interfaces a page's scripts see (`Document`, `Element`, `fetch`, …), most of them thin wrappers over the engine's operations, bundled with esbuild into `js/bridge.bundle.js` (shipped in the gem, so there is no Node toolchain at install time). `vendor/js/` holds the vendored third-party polyfills (Web Streams, …).
- `lib/capybara/simulated/browser.rb` — one window: its Rack client, the event-loop steps a Capybara command and its polling drive, the modal handler queue and the trace recorder. Owns the JS runtime via `V8Runtime`. The hot operations (`find_css` / `find_xpath` / DOM ops / event dispatch) are single round trips into the engine returning handle ids; per-result iteration stays Ruby-side.
- `lib/capybara/simulated/v8_runtime.rb` — the V8 isolate / realm wrapper, with the host-fn table in `host_fns.rb`. The base snapshot bakes in the bundled bindings + vendored deps, so a per-navigation realm reset costs a few milliseconds rather than a fresh bundle evaluation.
- `lib/capybara/simulated/driver.rb` — the Capybara `Driver::Base` surface (visit / find / execute_script / windows / modals / tracing API), holding the session's state every window shares.
- `lib/capybara/simulated/node.rb` — `Driver::Node` over a `(handle_id, context_gen)` pair, so a handle from a realm that has since been rebuilt can't ghost into the next one.

## Changes

See [CHANGELOG.md](CHANGELOG.md) — upgrading from 0.11 included.

## License

[MIT](LICENSE).
