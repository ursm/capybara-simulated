# Dev helper: regenerate the WPT conformance allowlists by running the whole
# vendored WPT subset and recording each file's current non-PASS state. Run after
# implementing a fix so the symmetric conformance gate stays honest.
#
#   bundle exec ruby script/regen_wpt_expected_failures.rb
#
# The allowlist is SPLIT across two files:
#   - spec/support/wpt_expected_failures.yml — IN-SCOPE backlog (bare name lists,
#     plus the HARNESS_ERROR sentinel for files whose harness never completes; a
#     harness status other than OK is a pseudo-subtest, `[harness] ERROR`, …, and a
#     crashtest's failure its one, `[crashtest] never loaded`, …)
#   - spec/support/wpt_out_of_scope.yml      — EARNED non-goals ({name, reason}
#     lists; needs a subsystem we deliberately don't model, per CLAUDE.md rule 1)
#
# Partitioning rule: a freshly-observed failing subtest defaults to IN-SCOPE
# (rule 1: out-of-scope is earned, never assumed). An observed failure that is
# ALREADY listed in wpt_out_of_scope.yml stays out-of-scope and keeps its reason.
# So this script preserves manual out-of-scope classifications across regens; to
# reclassify a subtest, move its line between the two files by hand. A subtest
# that now PASSes is dropped from whichever file listed it.
#
# Output per file (only files with something to record are listed):
#   "dom/nodes/Node-appendChild.html":
#   - "Appending to a text node"        # IN-scope: subtest currently FAIL/TIMEOUT
#   "dom/nodes/some-broken.html": HARNESS_ERROR   # harness never completed
#
# Serialized with Psych (not String#inspect) so the writer's escape grammar is
# the exact inverse of the gate's YAML.safe_load_file reader — a subtest name
# containing e.g. `#{` would make an inspect-quoted scalar that Psych rejects.
#
# The wpt_spec gate is symmetric over the UNION of both files: a non-PASS subtest
# in NEITHER turns the suite RED (fix it or list it), and a listed subtest that
# now PASSes ALSO turns it RED (delete the stale line). Shrinking the in-scope
# file is the parity roadmap.
require 'etc'
require 'tmpdir'
require 'fileutils'
require_relative '../spec/support/wpt_runner'

# A `.tentative` test (or one under a `tentative/` directory) targets an unratified
# spec. Per CLAUDE.md rule 1 these default to OUT-OF-SCOPE — chasing an in-flux spec
# only bakes in churn — and they're self-healing: when WPT ratifies it, the suffix /
# directory goes away, the path changes, and the test re-enters as a fresh in-scope
# failure. So auto-classify their failures out-of-scope instead of hand-listing every
# subtest (one such file carries 100+). A manual out-of-scope entry (the `pool` check
# below) still wins and keeps its specific reason. The rare exception CLAUDE.md notes —
# a `.tentative` behaviour real browsers already ship AND an app depends on, which is
# in-scope — has no carve-out here (this routes it out unconditionally); none qualify
# today, and one that did would need an explicit in-scope allow-set added above.
def tentative_path?(rel)
  rel.match?(%r{(?:\A|/)tentative/}) || rel.match?(/\.tentative\./)
end
TENTATIVE_REASON = 'Unratified `.tentative` spec — auto-classified out-of-scope ' \
  '(chasing in-flux specs bakes in churn). Re-enters in-scope automatically when WPT ' \
  'drops the tentative path/suffix. CLAUDE.md rule 1.'

# A `-print` reftest is one WPT prints, comparing the pages. css/css-break's failing ones need the page boxes themselves:
# the driver has the screen alone, and nothing a page's script or a session can ask is answered from a printed page. What
# they share with the columns of a multi-column container (break rules, boxes of one piece) the rest of that tree holds.
def print_path?(rel)
  rel.match?(%r{\Acss/css-(?:anchor-position|break)/.*-print\.\w+\z})
end
PRINT_REASON = 'Needs a PAGED medium: the test is printed and its pages compared (the `-print` name flag of WPT). The driver ' \
  'renders to the screen alone, with no page boxes, and nothing a script or a session can ask reads a printed page. ' \
  'Fragmentation itself is in scope, over the columns of a multi-column container.'

# WICG / pre-standard files that are morally `.tentative` (an idea-stage proposal no
# browser ships and no app depends on) but DON'T carry a `tentative` path. Listed
# explicitly — NOT auto-routed by "links to WICG", because a WICG-linked feature we DO
# support (e.g. ARIA reflection) must keep failing loudly, not get hidden out-of-scope.
# The reason carries WptRunner::WICG_REASON_TAG (the SAME constant the wpt_spec drift
# check scans for, so the writer and reader can't drift) — that check re-surfaces the
# entry when the test's <link rel=help> stops referencing WICG, i.e. it standardized,
# the signal a missing `.tentative` suffix can't give. Map: rel => reason.
WICG_OUT = {
  'IndexedDB/storage-buckets.https.any.js' =>
    "#{WptRunner::WICG_REASON_TAG} Storage Buckets (wicg.github.io/storage-buckets, a WICG draft that only " \
    'Chromium ships): `navigator.storageBuckets` and its per-bucket `indexedDB` are not implemented, and the ' \
    "test's /storage/buckets/ helpers are not vendored."
}.freeze

# Unratified proposals that are morally `.tentative` (an in-flux spec no browser ships and
# no app depends on) but carry NEITHER a `tentative` path NOR a WICG `<link rel=help>` — a
# whatwg proposal still under discussion, an Editor's Draft only one engine ships. Listed
# explicitly with a reason; routes ALL of the file's failing subtests out-of-scope. A key
# ending in `/` names a directory, every file under it. Unlike WICG_OUT there's no `<link>`
# drift signal, so a re-audit is manual — revisit when the feature lands in the published
# spec, or a second engine ships it. CLAUDE.md rule 1 ("Unratified specs default OUT"),
# ruled per entry by the user (2026-12-21 for the three directories below). Map: rel or dir/ => reason.
WICG_REPORTS = lambda {|what|
  "Unratified: a report of a type the Reporting API leaves to another spec, #{what} — a WICG draft that only Chromium " \
    'ships. Out of scope per CLAUDE.md rule 1 ("Unratified specs default OUT"): what the test asks of the endpoints ' \
    'themselves, a Content Security Policy violation\'s report asks too (spec/csp_reports_spec.rb).'
}
DOCUMENT_POLICY_REPORTS = WICG_REPORTS.call("Document Policy's `document-policy-violation` (wicg.github.io/document-policy)")
DEPRECATION_REPORTS     = WICG_REPORTS.call('`deprecation` (wicg.github.io/deprecation-reporting)')
PROPOSAL_OUT = {
  'reporting/crashReport-test.html' =>
    'Unratified: `window.crashReport`, the Crash Reporting proposal\'s (wicg.github.io/crash-reporting), which only ' \
    'Chromium ships. Out of scope per CLAUDE.md rule 1 ("Unratified specs default OUT").',
  'reporting/document-reporting-bypass-report-to.https.sub.html'            => DOCUMENT_POLICY_REPORTS,
  'reporting/document-reporting-named-endpoints.https.sub.html'             => DOCUMENT_POLICY_REPORTS,
  'reporting/document-reporting-override-endpoint.https.sub.html'           => DOCUMENT_POLICY_REPORTS,
  'reporting/document-reporting-default-endpoint.https.sub.html'            => DEPRECATION_REPORTS,
  'reporting/document-reporting-destroy-after-document-close.https.sub.html' => DEPRECATION_REPORTS,
  'reporting/document-reporting-not-batch-different-document.https.html'    => DEPRECATION_REPORTS,
  'reporting/document-reporting-path-absolute.https.sub.html'               => DEPRECATION_REPORTS,
  'content-security-policy/embedded-enforcement/' =>
    'Unratified: CSP Embedded Enforcement (w3c.github.io/webappsec-cspee, a Working Draft untouched since 2018 that only ' \
    'Chromium ships — Firefox and Safari never implemented `<iframe csp>` / `Sec-Required-CSP`). Out of scope per ' \
    'CLAUDE.md rule 1 ("Unratified specs default OUT"); re-audit if a second engine ships it.',
  'css/css-grid/grid-lanes/' =>
    "Unratified: grid-lanes (masonry) layout, CSS Grid Layout 3, an Editor's Draft whose syntax is still moving (the " \
    '`display: grid-lanes` form replaced `grid-template-*: masonry` in 2025). Out of scope per CLAUDE.md rule 1 ' \
    '("Unratified specs default OUT"); re-audit when Grid 3 reaches a stable draft both engines ship.',
  'intersection-observer/v2/' =>
    "Unratified: IntersectionObserver v2 (`trackVisibility` / `delay` / `isVisible`, occlusion), an Editor's Draft " \
    'from 2019 that only Chromium ships. Out of scope per CLAUDE.md rule 1 ("Unratified specs default OUT"); ' \
    're-audit if a second engine ships it.'
}.freeze
# …and the reason of the entry naming `rel` or a directory holding it, if one does.
def proposal_reason(rel)
  PROPOSAL_OUT[rel] || PROPOSAL_OUT.find {|key, _| key.end_with?('/') && rel.start_with?(key) }&.last
end

# A feature of a stable spec that NO engine ships, ruled out of scope by the user: a test of it says nothing of what a page
# does in a browser. Routed by the name of the file or, in a file that asks about others too, of the subtest.
MASK_BORDER_REASON =
  'No engine ships it: `mask-border` and its longhands (CSS Masking 1 §7) are supported by neither Chrome 159 (which has ' \
  'its own `-webkit-mask-box-image` alone) nor Firefox 162 (`CSS.supports("mask-border", "initial")` is false in both; ' \
  'measured 2026-12-26). Ruled out of scope by the user (CLAUDE.md rule 1, 2026-12-26); re-audit when an engine ships it.'
def unshipped_reason(rel, name = '')
  MASK_BORDER_REASON if rel.start_with?('css/css-masking/') && "#{rel} #{name}".include?('mask-border')
end

# The note of the transformed-iframe files that hold an edge-on frame's target to be out of sight.
TARGET_IN_A_FRAME_ON_EDGE =
  'IN SCOPE, against the test: it turns the frame perpendicular to the viewport and asserts that the target in it does ' \
  'not intersect ("Target is not visible as it\'s rotated perpendicularly to viewport", `assert_false(isIntersecting)`). ' \
  'Current Intersection Observer §3.2.8 has "Let isIntersecting be true if targetRect and rootBounds intersect or are ' \
  'edge-adjacent, even if the intersection has zero area (because rootBounds or targetRect have zero area)", and the ' \
  'frame is drawn as a line in the viewport. Chrome 159, Firefox 162 and the driver report it intersecting, its ratio 0 ' \
  '(measured 2026-12-22: under `rotateY(-45deg) rotateX(90deg) rotateZ(20deg)` a rectangle 199.34 by 0, under ' \
  '`rotateX(90deg)` one 150 by 0). The text is not withdrawn. Re-check when the test or the text changes.'

# The note of the two list files that accumulate a `<length-percentage>` over iterations.
LENGTH_PERCENTAGE_ACCUMULATED =
  'IN SCOPE, against the test: it has the second item of `0px, 50%` → `100%, 100px`, halfway through its third iteration ' \
  'under `iterationComposite: "accumulate"`, be `calc(25% + 50px)`, as though it had not accumulated. Current Web ' \
  'Animations 2 has, "current iteration times", "the property value of target property on keyframe" replaced with "the ' \
  'result of combining the property value on the final keyframe … with the property value on keyframe … using the ' \
  'accumulation procedure": twice 100px more, `calc(25% + 250px)`, as Firefox 162 has it; Chrome 159 has no ' \
  '`iterationComposite` (measured 2026-12-26). Re-check when the test changes.'

# In-scope files whose failures are the driver following the spec's CURRENT text where the test asserts otherwise, and
# the text is not withdrawn — so no earned out-of-scope (CLAUDE.md rule 1, case 3, needs a withdrawn text), but no
# backlog to chase either until one of the two changes. Each note is written above its file's entry in the in-scope
# allowlist, quoting both, so the next regen keeps it. Map: rel => note.
IN_SCOPE_NOTES = {
  'css/css-properties-values-api/animation/custom-property-animation-length-percentage-comma-list.html' =>
    LENGTH_PERCENTAGE_ACCUMULATED,
  'css/css-properties-values-api/animation/custom-property-animation-length-percentage-space-list.html' =>
    LENGTH_PERCENTAGE_ACCUMULATED,
  'css/css-properties-values-api/animation/custom-property-animation-transform-function.html' =>
    'IN SCOPE, against the test: it has the `<transform-function>` `translateX(250px)` added to `translateX(100px)` make ' \
    '`translateX(350px)`, as their accumulation does. Current css-properties-values-api-1 §2.5 has a transform function ' \
    'interpolate "as per the transform property", and css-transforms-2 §15 "Addition of two transform lists Va and Vb is ' \
    'defined as list concatenation": `translateX(100px) translateX(250px)`, as Firefox 162 has it; Chrome 159 has the ' \
    'test\'s (measured 2026-12-26). Re-check when the test or the text changes.',
  'css/css-properties-values-api/animation/custom-property-transition-transform-function-to-list.html' =>
    'IN SCOPE, against the test: it has no transition run from `translateX(100px)` to `translateX(200px) rotate(90deg)` ' \
    'for the syntax `<transform-function>|<transform-list>`. Current css-properties-values-api-1 §2.5: "a value that ' \
    'parsed as a <transform-list>, a <transform-function>, or a <transform-function>+ instead interpolates as per the ' \
    'transform property", which interpolates those two. Firefox 162 runs it, Chrome 159 does not (measured 2026-12-26). ' \
    'Re-check when the test or the text changes.',
  'navigation-timing/response-start-after-coop-bcg-switch.https.html' =>
    'IN SCOPE, against the test: it asserts a `redirectCount` of 0 for two redirects each with `Timing-Allow-Origin: *` ' \
    'that lead on to another origin. Current HTML "create and initialize a Document object" shows the count where the ' \
    'request has a referrer and "navigation TAO check given navigationParams\'s response and navigationParams\'s origin ' \
    'returns success", and Fetch\'s "navigation TAO check" has "If taoValues contains "*", then continue" — ' \
    'redirect-tao.html asserts as much. Chrome 159 and the driver count both, Firefox 162 none (measured 2026-12-25). ' \
    'Re-check when the test or the text changes.',
  'svg/types/scripted/SVGLength-px.html' =>
    'IN SCOPE, against the test: it asserts the `value` of a detached SVGLength in %, em and ex, as SVG 2 has it (a basis ' \
    'of 100, the initial font size). Chrome 159 and Firefox 162 both throw there, as the driver does; that one is ' \
    'converted to such a unit first, Chrome refuses too and the driver, by the text, does not (measured 2026-12-25).',
  'html/browsers/the-window-object/BarProp.window.js' =>
    'IN SCOPE, a justified gap (CLAUDE.md, rule 1): "BarProp objects of an auxiliary Window" asserts that the Document of ' \
    "a pop-up's initial about:blank is replaced as its navigation to a document of its origin commits " \
    '(`assert_not_equals(openee.tiedToGlobalObject, openee.document)`), the Window kept. The driver keeps the Window and ' \
    'renews the Document object in place (v8_runtime.rb `reuse_window_realm`): one document per realm. Its other subtest ' \
    'holds text whatwg/html #6530 withdrew and is out of scope (wpt_out_of_scope.yml).',
  'html/browsers/browsing-the-web/navigating-across-documents/javascript-url-referrer.window.js' =>
    'IN SCOPE, against the test: it asserts that a `javascript:` URL\'s document has the referrer of the one it replaces ' \
    '(`assert_equals(referrer, originalReferrer, ...)`). Current HTML "evaluate a javascript: URL" makes its navigation ' \
    'params with "request: null", and "create and initialize a Document object" sets a referrer only "If ' \
    'navigationParams\'s request is non-null"; the old referrer goes to the new entry\'s document state ("request ' \
    'referrer: oldDocState\'s request referrer"), what a reload sends. So the document\'s is the empty string, a thing the ' \
    'text itself asks: "this will cause the referrer of the resulting Document to be null; is that correct?". Chrome ' \
    'keeps it, Firefox has none (measured 2026-11-07). Its `no-referrer` subtest passes either way.',
  'css/css-flexbox/intrinsic-size/row-005.html' =>
    'IN SCOPE, subtest 4 (items of `flex: 1 0 200px` and `flex: 1 1 400px`, `width: 50px` each, 100px of content in them): ' \
    'CSS Flexbox 1 §9.9.3 makes an item\'s contribution "the larger of its outer min-content size and outer preferred size ' \
    'if that is not an automatic size", then "capped by the item\'s flex base size if the item is not growable, floored by ' \
    'the item\'s flex base size if the item is not shrinkable", 300 in all. The driver has 250, as Chrome 159, which leaves ' \
    '"the larger of" out; Firefox 162, which leaves the floor out too, 100. The two differ, so the text decides, and no ' \
    'browser follows it (measured 2026-12-24).',
  'service-workers/cache-storage/crashtests/cache-response-clone.https.html' =>
    'IN SCOPE, against the test: it takes `resp1.body`, clones `resp1`, and drops `test-wait` once the stream it took has ' \
    'been read. Current Fetch "clone a body" tees that stream — "Let « out1, out2 » be the result of teeing body\'s stream. ' \
    'Set body\'s stream to out1." — which locks it to the tee, so `readStream.getReader()` throws a TypeError. The driver ' \
    'and Chrome 159 throw it; Firefox keeps the same stream, unlocked (measured 2026-12-22). The text is not withdrawn. ' \
    'Re-check when the test or the text changes.',
  'html/semantics/forms/form-submission-0/form-double-submit-requestsubmit.html' =>
    'IN SCOPE, against the test: its four runTest2 cases with callSubmit and passSubmitter call `form.submit()` inside ' \
    'the `submit` event a `form.requestSubmit(submitter)` fired, and assert that the inner submission is the one that ' \
    'navigates (`assert_equals(getParamValue(iframe, \'n2\'), null)`). Current HTML has the outer one replace it: the ' \
    'inner `submit()` plans its navigation first, then the outer submission goes on past "Set form\'s firing submission ' \
    'events to false" to construct its entry list with the submitter and plan its own, and "plan to navigate" says "If ' \
    'the form has a non-null planned navigation, remove it from its task queue." — so n2 is "v3". Chrome 159 and Firefox ' \
    '162 both give "v3" (measured 2026-12-21). The text is not withdrawn. Re-check when the test or the text changes.',
  'intersection-observer/clip-path-animation.html' =>
    'IN SCOPE, against the test: it asserts that a target\'s own `clip-path: inset(30%)` clips its intersection. Current ' \
    'Intersection Observer §3.2.7 starts from "the result of getting the bounding box for target" with "container be the ' \
    'containing block of target", and only "If container has a content clip or a css clip-path property, update ' \
    'intersectionRect by applying container\'s clip" — nothing clips a target by its own. Chrome 159 does (an unclipped ' \
    '100px target of `inset(30%)`: ratio 0.16); Firefox 162 and the driver don\'t (1; measured 2026-12-22). Re-check when ' \
    'the test or the text changes.',
  'intersection-observer/scroll-margin-propagation.html' =>
    'IN SCOPE, against the test: it holds a target in a cross-origin frame to the scroll margin of the scrollers up to ' \
    'the first cross-origin boundary (an implementation note of w3c/IntersectionObserver#431). Current Intersection ' \
    'Observer §2.2 applies it "When calculating a scrollport intersection rectangle for a same-origin-domain target" — ' \
    'none for a cross-origin-domain one, as Chrome 159 and the driver have it; Firefox 162 does as the test asserts ' \
    '(measured 2026-12-22). Re-check when the test or the text changes.',
  'intersection-observer/target-in-detached-document.html' =>
    'IN SCOPE, against the test: it asserts "No initial notification while in detached document". Current Intersection ' \
    'Observer §3.2.8 skips no such target: its figures zeros, an entry is queued as its threshold index is not the ' \
    'previous one, initially -1. Firefox 162 and the driver queue it, an entry of zeros; Chrome 159 none (measured ' \
    '2026-12-22). Re-check when the test or the text changes.',
  **%w[003-cross-origin 003-same-origin 004-cross-origin 004-same-origin].to_h {|name| ["intersection-observer/transformed-iframe-#{name}.html", TARGET_IN_A_FRAME_ON_EDGE] },
  'clipboard-apis/async-navigator-clipboard-basics.https.html' =>
    'IN SCOPE, against the test: `write()` of two items fails there, and one of an image that is none is a TypeError. ' \
    'Current Clipboard APIs "write(data)": "If data\'s size is greater than 1, and the current operating system does ' \
    'not support multiple native clipboard items on the system clipboard, then add data[0] to dataList"; and "If ' \
    'sanitization was attempted and was not successfully completed, then … Reject p with "NotAllowedError"" ' \
    '(w3c/clipboard-apis#235, open: each engine has an error of its own). Measured 2026-12-24. Re-check when the test ' \
    'or the text changes.',
  'clipboard-apis/async-write-image-read-image.https.html' =>
    'IN SCOPE, against the test: a DataError for an image that does not decode, where Clipboard APIs "write(data)" ' \
    'says "If sanitization was attempted and was not successfully completed, then … Reject p with "NotAllowedError" ' \
    'DOMException in realm" (w3c/clipboard-apis#235, open). Re-check when the test or the text changes.',
  'clipboard-apis/clipboard-item.https.html' =>
    'IN SCOPE, against the test: it makes a ClipboardItem of the key "not a/real type". Current Clipboard APIs, the ' \
    'constructor steps: "Let mimeType be the result of parsing a MIME type given key. … If mimeType is failure, then ' \
    'throw a TypeError" — a space is no HTTP token code point. Firefox throws it, Chrome takes the key (measured ' \
    '2026-12-24). Re-check when the test or the text changes.',
  'html/semantics/forms/the-button-element/active-onblur.html' =>
    'IN SCOPE, against the test: it asserts that `document.querySelector(\':active\')` is the button Space is held on, ' \
    'and says of itself "This behavior is not explicitly specified". HTML has a button "in a formal activation state" ' \
    'be "being activated", and notes ":active also matches flat tree ancestors of elements that are being activated" ' \
    '— so the first match is the `html` element, as under a pointer. Re-check when the test or the text changes.',
  'html/semantics/forms/the-input-element/input-type-change-value.html' =>
    'IN SCOPE, against the test: it asserts that a color input\'s "#000000", never set, is "" as its type becomes ' \
    'text. Current HTML "update an input element\'s type" changes the value only where the old state\'s or the new ' \
    'one\'s `value` is in another mode than "value", and ends in "Invoke the value sanitization algorithm", which ' \
    'leaves "#000000" a text input\'s value: the color state\'s own sanitization had set it. Chrome keeps it, Firefox ' \
    'does not (measured 2026-12-24). Re-check when the test or the text changes.',
  'html/semantics/interactive-elements/the-dialog-element/dialog-showModal.html' =>
    'IN SCOPE, against the test: "the most recently opened is rendered on top" has a dialog whose `open` attribute was ' \
    'removed go on top as `showModal()` shows it again. Current HTML "show a modal dialog": "If subject\'s node document\'s ' \
    'top layer does not already contain subject, then add an element to the top layer given subject" — it is in it still, ' \
    'where it was. Chrome and Firefox keep it there too (measured 2026-12-24). Re-check when the test or the text changes.',
  'html/semantics/popovers/light-dismiss-remove-target.html' =>
    'IN SCOPE, against the test: it asserts that a popover stays open as the target of a `pointerdown` is removed by ' \
    'its listener. Current HTML "light dismiss open popovers" sets the "popover pointerdown target" at the ' \
    'pointerdown and, at the pointerup, "Let sameTarget be true if ancestor is document\'s popover pointerdown target" ' \
    '— null for both, outside every popover — then hides. Firefox hides it, Chrome does not (measured 2026-12-24). ' \
    'Re-check when the test or the text changes.',
  'html/semantics/popovers/popover-light-dismiss-contextmenu.html' =>
    'IN SCOPE, against the test: it asserts that a popover a `contextmenu` listener shows survives the `pointerup` of ' \
    'that press. Current HTML "light dismiss open popovers" has no word of a button: "set document\'s popover ' \
    'pointerdown target to the result of running topmost clicked popover" is skipped at the pointerdown, no popover ' \
    'being open yet, and the pointerup finds the same null target and hides it. Firefox hides it, Chrome does not ' \
    '(measured 2026-12-24). Re-check when the test or the text changes.',
  'html/semantics/popovers/popover-events.html' =>
    'IN SCOPE, against the test: "The toggle event is still fired if the popover is removed during focus/blur" ' \
    'expects two `toggle` events. Current HTML "queue a popover toggle event task" coalesces them: where the tracker ' \
    'is not null, "Set oldState to element\'s popover toggle task tracker\'s old state" and "Remove element\'s popover ' \
    'toggle task tracker\'s task from its task queue" — one event. Firefox fires one (measured 2026-12-24). Re-check ' \
    'when the test or the text changes.',
  'html/semantics/popovers/popover-remove-attribute-during-focusing-steps.html' =>
    'IN SCOPE, against the test: it expects two `toggle` events of a popover hidden in its own focusing steps, which ' \
    'current HTML "queue a popover toggle event task" coalesces into one (see popover-events.html). Re-check when the ' \
    'test or the text changes.'
}.freeze

files = WptRunner.test_files
warn "Running #{files.size} WPT files…"

# Existing out-of-scope classification: rel => queue of [name, reason] per name,
# consumed with multiplicity so a repeated name keeps the right count out-of-scope.
out_existing = WptRunner.out_of_scope.each_with_object({}) do |(rel, entries), h|
  by_name = Hash.new {|hh, k| hh[k] = [] }
  Array(entries).each {|e| by_name[e.is_a?(Hash) ? e['name'] : e] << (e.is_a?(Hash) ? e['reason'] : nil) }
  h[rel] = by_name
end

in_map  = {}   # rel => [name, …]  | HARNESS_ERROR
out_map = {}   # rel => [{ 'name' =>, 'reason' => }, …]
completed_count = 0
error_count = 0
in_subtests = 0
out_subtests = 0

# A file whose result DIFFERS from what is already recorded is run again, and the second run is
# the one recorded. The gate retries a mismatching file (WptGate::FILE_ATTEMPTS) precisely because
# a handful of service-worker files carry an order-dependent timing flake under full-suite load —
# but the regenerator had no such discipline, so a flake here BAKES a false failure into the
# roadmap, and the gate then reds forever on "allowlisted subtest now PASSes". Measured: one
# regen invented `register-same-scope-different-script-url.https.html`, which passes 3/3 alone.
# Costs one extra run per genuinely-changed file, and nothing at all for the corpus that matches.
def confirmed_run(rel)
  result   = WptRunner.run(rel)
  expected = WptRunner.expected[rel]
  same = if result[:completed]
    WptRunner.multiset_minus(result[:failing], Array(expected)).empty? &&
      WptRunner.multiset_minus(Array(expected), result[:failing]).empty?
  else
    expected == WptRunner::HARNESS_ERROR
  end
  same ? result : WptRunner.run(rel)
end

# Run phase, on every core. The corpus is ~10 CPU-minutes and every file is independent (the
# runner resets the session per file, which is what lets the gate shard it at all), so a single
# process was leaving 31 of 32 cores idle: `bin/flatware-rspec spec` covers the same 6000 files in
# ~85 s wall because it uses all of them. Measured on an idle box: 7m26s serial -> 1m23s at eight
# workers, with the same `confirmed_run` flake discipline inside each worker and the classification
# and YAML writing untouched below.
#
# Fork, not threads: a V8 isolate is thread-confined and the isolates have to be independent. The
# parent must not have booted an engine before forking (a forked V8 crashes loudly), which is why
# everything above this line is file and YAML reading only.
#
# A WORK QUEUE rather than a stripe. Index striping is what the gate shards with, and it is good
# enough there, but measured here the slowest stripe ran 21 % over the mean at eight workers (33 %
# at 24) and the tail of the run was mostly idle — per-file cost spans three orders of magnitude.
# Pulling the next index under an flock costs one lock per file against ~70 ms of work, and it
# makes the progress line a real fraction and the crash report name the file.
#
# Eight is a MEMORY choice, not a scaling ceiling: 16 workers finish in 52 s but peak at 15.7 GB
# (measured ~1.25 GB per worker over a ~3.3 GB floor), and contention grows with width — summed
# worker time is +9 % at 8 and +35 % at 16. The default is clamped by available memory too, since
# a box with the cores to want 8 does not necessarily have the RAM.
def worker_count
  raw = ENV['CSIM_REGEN_WORKERS']
  if raw
    parsed = begin
      Integer(raw, 10)
    rescue ArgumentError, TypeError
      abort "CSIM_REGEN_WORKERS must be an integer, got #{raw.inspect}"
    end
    return parsed.clamp(1, 32)
  end
  by_cpu = [Etc.nprocessors - 2, 8].min
  # `MemAvailable` is what the kernel thinks can be handed out without swapping. A worker measured
  # ~1.25 GB peak; leave the floor for the parent and whatever else the machine is doing.
  available_gb = (File.read('/proc/meminfo')[/^MemAvailable:\s+(\d+) kB/, 1].to_i / 1_048_576.0 rescue 0)
  by_mem = available_gb.positive? ? ((available_gb - 2) / 1.25).floor : by_cpu
  [by_cpu, by_mem].min.clamp(1, 32)
end
WORKERS = worker_count

# One shared cursor, taken under an exclusive lock: whichever worker is free next takes the next
# file, so a stripe of cheap files can't finish early while another is still on canvas.
def next_index(path)
  File.open(path, 'r+') do |f|
    f.flock(File::LOCK_EX)
    i = f.read.to_i
    f.rewind
    f.write(i + 1)
    f.flush
    f.truncate(f.pos)
    i
  end
end

# What a worker hands back of a run: the failing subtests, or the error.
def outcome(result)
  result[:completed] ? {failing: result[:failing]} : {error: result[:error]}
end

def drain_queue(files, cursor, out_path, progress_path)
  results = {}
  loop do
    i = next_index(cursor)
    break if i >= files.size
    rel = files[i]
    # The file this worker is ON, so a crash can name it — `run_stripe` used to write only at the
    # end, so a worker that died at file 700 discarded 700 results and identified none of them.
    File.binwrite(progress_path, rel)
    r = confirmed_run(rel)
    results[rel] = outcome(r)
    warn "\r  #{i + 1}/#{files.size}" if ((i + 1) % 50).zero?
  end
  File.binwrite(out_path, Marshal.dump(results))
end

def run_serially(files)
  files.each_with_object({}).with_index do |(rel, h), i|
    r = confirmed_run(rel)
    h[rel] = outcome(r)
    warn "\r  #{i + 1}/#{files.size}" if ((i + 1) % 50).zero?
  end
end

def run_in_parallel(files, workers)
  dir      = Dir.mktmpdir('csim-regen')
  cursor   = File.join(dir, 'cursor')
  parts    = (0...workers).map {|w| File.join(dir, "part-#{w}") }
  progress = (0...workers).map {|w| File.join(dir, "at-#{w}") }
  File.binwrite(cursor, '0')
  pids = (0...workers).map {|w|
    fork {
      # A NORMAL exit: the child owns everything its at_exit hooks touch — its own WPT stash (the
      # hook is pid-guarded), its own V8 isolates (the parent never booted one, which is the
      # precondition above), its own script-cache flush. `exit!` skipped all of it and leaked a
      # stash directory and a font tempfile per worker per run, for no speed at all (measured
      # slightly FASTER with a normal exit).
      drain_queue(files, cursor, parts[w], progress[w])
      Process.exit(0)
    }
  }
  begin
    pids.each_with_index do |pid, w|
      _, status = Process.waitpid2(pid)
      next if status.success? && File.exist?(parts[w])
      at = File.exist?(progress[w]) ? File.binread(progress[w]) : '(no file recorded)'
      # The child already printed its own backtrace to this stderr, so don't send anyone to a
      # serial rerun: for a crash you CAN'T see — an OOM kill under memory pressure — serial
      # removes the very condition that caused it, and costs 7 minutes to not reproduce.
      abort "regen worker #{w} died (#{status.inspect}) on #{at}"
    end
    parts.map {|path| Marshal.load(File.binread(path)) }.reduce({}, :merge)
  ensure
    # Whatever happens, no orphans: a worker outliving the parent keeps a ~1.2 GB isolate and a
    # core busy for the rest of its queue, which is the runaway-process shape this project has
    # been bitten by before.
    pids.each {|pid| Process.kill('TERM', pid) rescue nil }
    pids.each {|pid| Process.waitpid(pid) rescue nil }
    FileUtils.remove_entry(dir, true)
  end
end

# The whole-file sentinel, HARNESS_ERROR. Kept OUT-OF-SCOPE (with its reason) where it's already
# classified there as a non-goal — e.g. a target=_blank test that hangs without a real multi-window model — and put
# there for an unratified file, as its failing subtests are; otherwise it defaults in-scope.
def record_harness_error(rel, out_existing, in_map, out_map)
  kept   = out_existing.dig(rel, WptRunner::HARNESS_ERROR)
  reason = if kept && !kept.empty? then kept.shift.to_s
           elsif tentative_path?(rel) then TENTATIVE_REASON
           elsif print_path?(rel) then PRINT_REASON
           else WICG_OUT[rel] || proposal_reason(rel) || unshipped_reason(rel)
           end
  if reason
    out_map[rel] = [{ 'name' => WptRunner::HARNESS_ERROR, 'reason' => reason }]
  else
    in_map[rel] = WptRunner::HARNESS_ERROR
  end
end

warn "  #{WORKERS} worker#{'s' unless WORKERS == 1}"
# rel => {failing:} | {error:}. Keyed by path, so the merge order never matters.
results = WORKERS <= 1 ? run_serially(files) : run_in_parallel(files, WORKERS)

files.each do |rel|
  raw    = results.fetch(rel)
  result = raw.key?(:failing) ? {completed: true, failing: raw[:failing]} : {completed: false, error: raw[:error]}
  if result[:completed]
    completed_count += 1
    # Keep the full multiset (no uniq): a subtest name that fails more than once
    # must be recorded with its multiplicity, or the gate's multiset comparison
    # under-counts it and a later same-named regression slips through green.
    pool = out_existing[rel]
    # A later global's run of a subtest (`[dedicatedworker] X`) is out of scope for the reason X is — the reasons
    # taken before the loop below spends them.
    earned   = pool&.transform_values(&:first) || {}
    in_list  = []
    out_list = []
    result[:failing].sort.each do |name|
      global_twin = name[/\A\[[\w-]+\] (.*)\z/m, 1]
      if pool && pool[name] && !pool[name].empty?
        reason = pool[name].shift
        out_list << { 'name' => name, 'reason' => reason.to_s }
      elsif global_twin && earned[global_twin]
        out_list << { 'name' => name, 'reason' => earned[global_twin].to_s }
      elsif tentative_path?(rel)
        out_list << { 'name' => name, 'reason' => TENTATIVE_REASON }
      elsif print_path?(rel)
        out_list << { 'name' => name, 'reason' => PRINT_REASON }
      elsif WICG_OUT.key?(rel)
        out_list << { 'name' => name, 'reason' => WICG_OUT[rel] }
      elsif (reason = proposal_reason(rel))
        out_list << { 'name' => name, 'reason' => reason }
      elsif (reason = unshipped_reason(rel, name))
        out_list << { 'name' => name, 'reason' => reason }
      else
        in_list << name
      end
    end
    # An unratified file (`.tentative` / WICG / proposal) is out-of-scope WHOLE — a REFTEST of
    # it that happens to PASS on this machine (rasterization-sensitive, rendering differently on
    # the CI image) must keep its out-of-scope entry, or it re-enters in-scope and reds the gate
    # on the machine where it fails. Re-emit the prior entries the failing-loop above did not
    # consume. Only a reftest's: a testharness subtest passes or fails the same everywhere, and
    # keeping one that now passes reds the gate here (`allowlisted subtests now PASS`).
    if in_list.empty? && WptRunner.reftest?(rel) && (tentative_path?(rel) || WICG_OUT.key?(rel) || proposal_reason(rel))
      leftover = (out_existing[rel] || {}).flat_map {|name, reasons| reasons.map {|r| { 'name' => name, 'reason' => r.to_s } } }
      leftover.each {|e| out_list << e unless out_list.any? {|o| o['name'] == e['name'] && o['reason'] == e['reason'] } }
      (out_existing[rel] || {}).each_value(&:clear)
    end
    unless in_list.empty?
      in_map[rel] = in_list
      in_subtests += in_list.size
    end
    unless out_list.empty?
      out_map[rel] = out_list
      out_subtests += out_list.size
    end
  else
    error_count += 1
    record_harness_error(rel, out_existing, in_map, out_map)
  end
end
warn ''   # close the workers' \r progress line before the summary

in_hdr = <<~H
  # WPT IN-SCOPE backlog — subtests that currently fail but are real driver gaps
  # we intend to fix (the conformance roadmap). Earned out-of-scope failures live
  # in wpt_out_of_scope.yml. The gate (spec/support/wpt_gate.rb) loads BOTH and checks the
  # union symmetrically: a non-PASS subtest in NEITHER file -> RED; a listed subtest
  # that now PASSes -> RED. New failures default here (in-scope) until shown to be
  # an earned non-goal, then moved to wpt_out_of_scope.yml with a reason.
  #
  # Each entry is one file: a list of not-yet-passing subtest names, or the string
  # HARNESS_ERROR if the harness never completed. A harness status other than OK is a
  # pseudo-subtest of its own (`[harness] ERROR`, `[harness] no subtests`), and so is
  # what became of a crashtest that failed (`[crashtest] never dropped test-wait`).
  # Shrinking THIS file is the roadmap.
  #
  # Regenerate after a driver fix:  bundle exec ruby script/regen_wpt_expected_failures.rb
  #
H

out_hdr = <<~H
  # WPT OUT-OF-SCOPE failures — subtests that fail because they need a subsystem we
  # deliberately do NOT model (per CLAUDE.md rule 1): a RENDERING engine (glyph shaping
  # — kerning / ligatures — and the line-breaking algorithm; bidi is IN scope), a real async runtime,
  # legacy-multibyte / Unicode-version-tied
  # encoding tables, or a spec edge no real library/app depends on. NOT "layout" wholesale:
  # box layout IS modeled (CLAUDE.md lists it as already in scope), so a failing geometry
  # or resolved-value subtest is a coarse-model gap to diagnose, not an automatic exclusion.
  # …and this header is the rule's own best example, THREE times: it kept naming `flex / grid track sizing`
  # after that was retired on 2026-08-31, `display: contents` after CLAUDE.md moved it to "already in scope"
  # on 2026-09-20 (the oracle models it in ONE enumeration and matches Chrome on thirty-one shapes — see
  # `spec/display_contents_spec.rb`), and then it said both again: the corrections were made in the YAML by
  # hand and this TEMPLATE was not, so the next regen reverted them silently. No allowlist ENTRY cited any of
  # the three, so nothing was orphaned; only the header lied about why the list exists. Fix it HERE.
  # A REASON GOES STALE when the subsystem it names gets built, and the entry then has to move:
  # 1023 inset / used-value subtests came back on the first such sweep, and 1189 more on the
  # 2026-08-31 audit (innerText's rendered-text collection, elementFromPoint / caret-from-point,
  # pseudo-element computed style, the CSS animation and transition event families, IDNA,
  # render-blocking, and every entry that blamed "no layout engine" for what is really the
  # test_driver input shim discarding coordinates). Re-read the reasons here whenever an engine
  # lands. These are NOT a backlog; each carries the reason it is earned out-of-scope. The
  # in-scope roadmap is wpt_expected_failures.yml.
  # One more kind is earned: a test that holds text the spec has since WITHDRAWN, where the
  # current draft says the opposite (spec over a stale test, as over Blink — CLAUDE.md rule 1, case 3).
  # Its reason quotes both texts, so it can be re-checked the day the test is updated.
  # And a third: a test that holds the text where Chrome and Firefox both do the same other thing, which the driver does with
  # them (CLAUDE.md rule 1, case 4). Its reason quotes the text and both engines' answer with their versions; where the
  # two differ, the text decides and the subtest stays in scope.
  #
  # The gate (spec/support/wpt_gate.rb) merges this with the in-scope file and checks the union
  # symmetrically, so an out-of-scope subtest that starts PASSing still turns RED (move
  # it to the in-scope file / delete it). Format per file: a list of {name, reason} —
  # or a single {name: HARNESS_ERROR, reason} entry for a whole file whose harness
  # never completes as an earned non-goal (e.g. a target=_blank test that hangs
  # without a real multi-window model); if such a file later completes, the gate goes
  # RED so it gets reclassified.
  #
  # regen_wpt_expected_failures.rb PRESERVES these classifications + reasons across
  # runs; to reclassify, move a line between this file and wpt_expected_failures.yml.
  #
H

# Key-sorted hashes, emitted by Psych: real YAML escaping so every subtest name
# round-trips through YAML.safe_load_file byte-for-byte.
in_ordered  = in_map.keys.sort.each_with_object({})  {|rel, h| h[rel] = in_map[rel] }
out_ordered = out_map.keys.sort.each_with_object({}) {|rel, h| h[rel] = out_map[rel] }

# (…each file's entry emitted on its own — the form Psych gives its key whatever it is: plain, quoted, or `? key` past 128
# characters — and each IN_SCOPE_NOTES note, wrapped, a comment above its file's; one whose file passes now named, for its
# note to go)
in_yaml = "---\n" + in_ordered.map {|rel, entry|
  note = IN_SCOPE_NOTES[rel]
  comment = note ? note.scan(/\S.{0,114}(?=\s|\z)/).map {|line| "# #{line}\n" }.join : ''
  comment + {rel => entry}.to_yaml.delete_prefix("---\n")
}.join
(IN_SCOPE_NOTES.keys - in_map.keys).each {|rel| warn "IN_SCOPE_NOTES: #{rel} has no in-scope failure now — drop its note" }
File.write(WptRunner::EXPECTED_PATH, in_hdr + in_yaml)
File.write(WptRunner::OUT_OF_SCOPE_PATH, out_hdr + out_ordered.to_yaml)

warn "wrote #{WptRunner::EXPECTED_PATH}"
warn "  and  #{WptRunner::OUT_OF_SCOPE_PATH}"
warn "  files:          #{files.size}"
warn "  completed:      #{completed_count}"
warn "  harness errors: #{error_count}"
warn "  in-scope:       #{in_map.size} files / #{in_subtests} subtests"
warn "  out-of-scope:   #{out_map.size} files / #{out_subtests} subtests"
