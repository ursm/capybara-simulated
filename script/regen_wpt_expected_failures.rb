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
# What is written by hand in the two files stays: their headers, and the comment above an entry (why its failure is none
# to chase for now). An entry whose failures are the same is left as it is written, so a run with no change in results
# changes neither file (spec/support/wpt_allowlist_file.rb).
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
require_relative '../spec/support/wpt_allowlist_file'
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
  rel.match?(%r{\A(?:css/css-(?:anchor-position|break)|scroll-animations)/.*-print\.\w+\z})
end
PRINT_REASON = 'Needs a PAGED medium: the test is printed and its pages compared (the `-print` name flag of WPT). The driver ' \
  'renders to the screen alone, with no page boxes, and nothing a script or a session can ask reads a printed page. ' \
  'Fragmentation itself is in scope, over the columns of a multi-column container.'

STORAGE_BUCKETS = "#{WptRunner::WICG_REASON_TAG} Storage Buckets (wicg.github.io/storage-buckets, a WICG draft that only " \
                  'Chromium ships): `navigator.storageBuckets` and its per-bucket storage are not implemented.'

# WICG / pre-standard files that are morally `.tentative` (an idea-stage proposal no
# browser ships and no app depends on) but DON'T carry a `tentative` path. Listed
# explicitly — NOT auto-routed by "links to WICG", because a WICG-linked feature we DO
# support (e.g. ARIA reflection) must keep failing loudly, not get hidden out-of-scope.
# The reason carries WptRunner::WICG_REASON_TAG (the SAME constant the wpt_spec drift
# check scans for, so the writer and reader can't drift) — that check re-surfaces the
# entry when the test's <link rel=help> stops referencing WICG, i.e. it standardized,
# the signal a missing `.tentative` suffix can't give. (An `.any.js` has no <link>: it goes by the spec the META.yml of
# its directory names, or, where that is the whole suite's, a re-audit is manual, as for PROPOSAL_OUT below.) Map: rel,
# or a directory's with its `/`, => reason.
WICG_OUT = {
  # (…two that were `.tentative` until upstream took the label off what is "defined in a specification in incubation",
  # web-platform-tests/wpt#62873: no more ratified for it)
  'WebCryptoAPI/modern-algos/' =>
    "#{WptRunner::WICG_REASON_TAG} Modern Algorithms in the Web Cryptography API (wicg.github.io/webcrypto-modern-algos, a " \
    'WICG draft): ML-KEM, ML-DSA, SLH-DSA, SHA-3, Argon2, ChaCha20-Poly1305 and the like, key encapsulation, `getPublicKey()` and ' \
    '`SubtleCrypto.supports()`. Chrome 159 ships a part of it, Firefox 162 none but the names of its key formats and usages, which ' \
    'the driver has too (measured 2026-12-30). Re-audit when a second engine ships it.',
  'WebCryptoAPI/secure-curves/' =>
    "#{WptRunner::WICG_REASON_TAG} what is left of Secure Curves in the Web Cryptography API (wicg.github.io/webcrypto-secure-curves, a " \
    'WICG draft) once Ed25519 and X25519 went into Web Cryptography Level 2, which the driver has: Ed448 and X448, which neither ' \
    'Chrome 159 nor Firefox 162 ships (measured 2026-12-30). Re-audit when an engine does.',
  'IndexedDB/storage-buckets.https.any.js'                           => STORAGE_BUCKETS,
  'service-workers/cache-storage/cache-storage-buckets.https.any.js' => STORAGE_BUCKETS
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
VIEW_TRANSITIONS_CHROME = lambda {|what|
  "Unratified: #{what} of CSS View Transitions 2, an Editor's Draft still moving, which Chrome 159 ships and Firefox 162 " \
    'does not. Out of scope per CLAUDE.md rule 1 ("Unratified specs default OUT"): of level 2 the driver has what both ' \
    'ship, the types, the classes and the cross-document transitions; re-audit when a second engine ships it.'
}
ELEMENT_TRANSITIONS = VIEW_TRANSITIONS_CHROME.call('the element-scoped transitions (`Element.startViewTransition()`)')
GRID_LANES =
  "Unratified: grid-lanes (masonry) layout, CSS Grid Layout 3, an Editor's Draft whose syntax is still moving (the " \
  '`display: grid-lanes` form replaced `grid-template-*: masonry` in 2025). Out of scope per CLAUDE.md rule 1 ' \
  '("Unratified specs default OUT"); re-audit when Grid 3 reaches a stable draft both engines ship.'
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
  'css/css-grid/grid-lanes/' => GRID_LANES,
  'css/css-break/grid/grid-lanes/' => GRID_LANES,
  'shadow-dom/focus-navigation/reading-flow/grid-lanes-' => GRID_LANES,
  'css/css-masking/clip-path/animations/clip-path-animation-view-transition-mixed-change.html' => ELEMENT_TRANSITIONS,
  'css/css-view-transitions/scoped/' => ELEMENT_TRANSITIONS,
  'css/css-view-transitions/nested/' => VIEW_TRANSITIONS_CHROME.call('the nested groups (`view-transition-group`, `::view-transition-group-children()`)'),
  'css/css-view-transitions/view-transition-waituntil-finished-promise.html' => VIEW_TRANSITIONS_CHROME.call('`ViewTransition.waitUntil()`'),
  'intersection-observer/v2/' =>
    "Unratified: IntersectionObserver v2 (`trackVisibility` / `delay` / `isVisible`, occlusion), an Editor's Draft " \
    'from 2019 that only Chromium ships. Out of scope per CLAUDE.md rule 1 ("Unratified specs default OUT"); ' \
    're-audit if a second engine ships it.'
}.freeze
# The reason of the entry of either that names `rel`, a directory holding it or what its name starts with, if one does.
def proposal_reason(rel)
  [WICG_OUT, PROPOSAL_OUT].each do |reasons|
    reason = reasons[rel] || reasons.find {|key, _| key.end_with?('/', '-') && rel.start_with?(key) }&.last
    return reason if reason
  end
  nil
end

# What the user has ruled out of scope: a feature that no engine ships, or one alone, a test of which says nothing of what a
# page does in browsers, and a request a test has no use for. Routed by the name of the file or, in a file that asks about
# others too, of the subtest.
MASK_BORDER_REASON =
  'No engine ships it: `mask-border` and its longhands (CSS Masking 1 §7) are supported by neither Chrome 159 (which has ' \
  'its own `-webkit-mask-box-image` alone) nor Firefox 162 (`CSS.supports("mask-border", "initial")` is false in both; ' \
  'measured 2026-12-26). Ruled out of scope by the user (CLAUDE.md rule 1, 2026-12-26); re-audit when an engine ships it.'
MEDIA_TRACKS_REASON =
  'No engine ships it: `AudioTrack`, `AudioTrackList`, `VideoTrack`, `VideoTrackList` and the `audioTracks` and ' \
  '`videoTracks` of a media element (HTML §4.8.11.10), `DataCue`, and text tracks out of a media file (HTML §4.8.11.11.2) ' \
  'are there in neither Chrome 159 nor Firefox 162 (measured 2026-12-27). Ruled out of scope by the user (CLAUDE.md ' \
  'rule 1, 2026-12-27); re-audit when an engine ships it.'
MEDIA_TRACKS = /\b(?:AudioTrack|VideoTrack|audioTracks|videoTracks|DataCue)|-inband\.html\b/
ELEMENT_TRANSITION_MEMBERS_REASON = VIEW_TRANSITIONS_CHROME.call('the element-scoped transitions\' members and `waitUntil()`')
ELEMENT_TRANSITION_MEMBERS = /\bwaitUntil\(|"?\btransitionRoot\b|\AElement interface: /
WORKLETS_REASON =
  'Two engines do not ship it: `CSS.layoutWorklet` (CSS Layout API 1) and `CSS.animationWorklet` (CSS Animation Worklet 1) ' \
  'are there in neither Chrome 159 nor Firefox 162, `CSS.paintWorklet` (CSS Painting API 1) in Chrome alone (measured ' \
  '2026-12-30). Ruled out of scope by the user (CLAUDE.md rule 1, 2026-12-30); re-audit when a second engine ships it.'
# (…three of them ask of a worklet, whichever, by the paint worklet)
WORKLETS = %r{
  /worklet-(?:animation|layout|paint)(?:-import-data)?\.https\.html\z |
  /worklet-import-nested-cross-origin-blocked\.https\.sub\.html\z |
  \A(?:
    fetch/metadata/paint-worklet |
    resource-timing/worklet-rt-entries |
    html/semantics/scripting-1/the-script-element/module/dynamic-import/microtasks/worklet
  )\.https\.html\z
}x
ICONS_REASON =
  'The test asks for a fetch the spec does not: HTML has an icon be what "should be used by the user agent when ' \
  'representing the page in the user interface", and names no time to fetch it; the driver has no such interface. ' \
  'Chrome 159 and Firefox 162 both fetch it after `load`, for their tabs (measured 2026-12-30). Ruled out of scope by the ' \
  'user (CLAUDE.md rule 1, 2026-12-30). That no request is made: spec/link_manifest_spec.rb.'
ICONS = %r{\A(?:(?:content-security-policy/img-src/icon-blocked|fetch/metadata/generated/element-link-icon)\.|preload/link-url-encoding\.html .*\bfavicon\b)}
COLOUR_ALPHA_REASON =
  'No engine ships it: the `alpha` attribute of a colour input (HTML §4.10.5.1.14) is in neither Chrome 159 nor Firefox 162 ' \
  '(`"alpha" in input` is false in both, and the value of `<input type=color alpha value="#ffffff08">` is `#ffffff`; measured ' \
  '2026-12-30). Ruled out of scope by the user (CLAUDE.md rule 1, 2026-12-30); re-audit when either ships it.'
# (…each subtest that sets it: of those of a colour's value, the ones that write it by script set it first)
COLOUR_ALPHA = %r{
  \Ahtml/semantics/forms/the-input-element/color(?:-attributes)?\.window\.js\ (?:
    .*\band\ with\ alpha\ \( |
    .*\balpha\ \(value\)\z |
    (?:Setting|Adding)\ alpha\b |
    Display\ P3\ colors\ can\ be\ out-of-bounds\z |
    <input\ type=color>:\ alpha\ attribute\z
  ) |
  \Ahtml/dom/idlharness\.https\.html\ HTMLInputElement\ interface:\ .*\balpha\b
}x
# The features that neither engine has (`CSS.supports` false, the member or the interface missing), ruled out until one ships
# them — the newer drafts' together (2026-12-30), those of older tests after (2026-12-31): each by its spec (and the id
# there), and what the two answered. What the driver has of one stays, and is tested. Matched with a file's name and its
# subtest's, a space between — no file's error or timeout, which may come of something else.
NEITHER_SHIPS = {
  %r{\Acss/css-anchor-position/position-anchor-match-parent[.-]} =>
    ['`position-anchor: match-parent` (css-anchor-position-1 #position-anchor)', 'both have `CSS.supports("position-anchor", "match-parent")` false'],
  %r{\Acss/(?:css-masking/(?:clip-path/clip-path-halfBorderBox-|parsing/clip-path-half-border-box-)|css-shapes/.*/?shape-outside-half-border-box-)} =>
    ['the `half-border-box` of `<shape-box>` (css-shapes-1 #shapes-from-box-values)',
     'both have `CSS.supports("clip-path", "circle() half-border-box")` false, and that of `shape-outside`'],
  %r{\Acss/css-flexbox/parsing/flex-basis-(?:fit-content|stretch)-function\.html } =>
    ['`fit-content()` and `stretch()` as a `flex-basis` (css-sizing-4 #sizing-values)',
     'both have `CSS.supports("flex-basis", "fit-content(10px)")` and `"stretch(10px)"` false, for `width` too (the keywords they have)'],
  %r{\Acss/css-properties-values-api/at-property-shorthand\.html } =>
    ['the statement form of `@property`, `@property --p <length>: 3px;` (css-properties-values-api-1 #shorthand)',
     'both drop the rule'],
  %r{\Acss/filter-effects/(?:filter-function/|parsing/filter-function-valid\.html )} =>
    ['the `filter()` image function (filter-effects-1 #funcdef-filter)', 'both have `CSS.supports("background-image", "filter(url(a.png), blur(3px))")` false'],
  %r{\Acss/css-multicol/parsing/column-span-valid\.html .*"auto"} =>
    ['`column-span: auto` (css-multicol-2 #column-span)', 'both have `CSS.supports("column-span", "auto")` false (`none` and `all` they have)'],
  %r{\Acss/css-conditional/container-queries/idlharness\.html .*(?:ContainerQueryList|matchContainer)} =>
    ['`Element.matchContainer()` and `ContainerQueryList` (css-conditional-5 #the-matchContainer-method)', 'both have neither'],
  %r{
    \Ahtml/(?:rendering/widgets|semantics/forms/the-input-element|semantics/selectors/pseudo-classes)/(?:input-type-|input-)checkbox-switch[.-] |
    \Ahtml/dom/reflection-forms\.html\ input\.switch: |
    \Ahtml/dom/idlharness\.https\.html\ HTMLInputElement\ interface:\ .*\bswitch\b
  }x =>
    ['the `switch` checkbox (HTML #attr-input-switch)', 'both have `"switch" in input` false, and draw a checkbox'],
  %r{\Ahtml/semantics/embedded-content/media-elements/interfaces/HTMLElement/HTMLMediaElement/removeTextTrack\.html } =>
    ['`HTMLMediaElement.removeTextTrack()` (whatwg/html#12735, open: not in HTML yet)', 'both lack the method (`addTextTrack()` they have)'],
  %r{\Ahtml/canvas/element/manual/.* (?:link-parameters on |.*\bparam\(\))} =>
    ['`link-parameters` and `param()` (css-link-params-1)',
     'both have `CSS.supports("link-parameters", "param(--a, red)")` false, and draw as if a fragment had no `param()`'],
  %r{
    \Acustom-elements/registries/scoped-custom-element-registry-(?:
      serialization\.html\ (?!A\ literal\ attribute) |
      xml-serialization(?:-in-xhtml\.xhtml|\.html)\  |
      customelementregistry-attribute-keep-null.*\ (?:htmlCustomElementRegistry\ |.*\bnon-empty\ |Changing\ the\ attribute\ after\ parsing\ )
    )
  }x =>
    ['the serialization of an element\'s registry as a `customelementregistry` attribute, and its `htmlCustomElementRegistry` (HTML #attr-customelementregistry)',
     'both write a null-registry `<x-q>` as `<x-q></x-q>` and lack the IDL attribute (what a parser makes of the content attribute they have)'],
  %r{\Ahtml/canvas/element/.*(?:toneMapping: \{mode: 'extended'\}|toneMapping=extended|\bThe extended tone mapping mode\b)} =>
    ['the `extended` tone mapping of a canvas (HTML #dom-canvastonemapping-mode)',
     'Chrome answers `getContextAttributes().toneMapping.mode` with `standard` where asked for `extended`, Firefox has no `toneMapping`'],
  %r{\Acss/css-pseudo/first-(?:line-animate\.html |(?:line|letter)-allowed-properties\.html animation\w+ )} =>
    ['animations of `::first-line`, and the `animation-*` properties on it and on `::first-letter` (css-pseudo-4 #first-line-pseudo)',
     'both have an `animation-name` of `none` there and animate nothing; Firefox\'s `animate()` refuses both pseudo-elements, Chrome\'s ' \
     'takes `::first-letter`\'s alone, which stays in scope'],
  %r{\Ahr-time/(?:audioworklet|cross-origin-isolated-audioworklet)} =>
    ['`WorkletPerformance`, the `performance` of an `AudioWorkletGlobalScope` (hr-time-3 #sec-workletperformance)',
     '`typeof performance` is `undefined` in both\'s audio worklets'],
  %r{\Ahtml/semantics/forms/the-select-element/customizable-select-multiple-popup/selectedcontent-multiple-(?!updates\.html An unchecked option )} =>
    ['the `<selectedcontent>` of a `<select multiple>` (HTML, "clone a select\'s options into its descendant selectedcontent elements")', 'both leave it empty'],
  %r{\Awebsockets/constructor/(?:option-bag|target-address-space)\.any\.js } =>
    ['the options bag of the `WebSocket` constructor, `protocols` and `targetAddressSpace` (whatwg/websockets#76, open: not in the standard yet)',
     'both take `{}` for a subprotocol and throw a SyntaxError, reading no member of it; Chrome has `protocols` alone behind a flag, off by default',
     '2026-12-31'],
  %r{\Acss/css-font-loading/idlharness\.https\.html FontFace(?:Features|Variations|VariationAxis|Palettes?|(?= interface: .*\b(?:features|variations|palettes)\b)) } =>
    ['what a `FontFace` tells of its font: `features`, `variations` and `palettes`, and their interfaces (css-font-loading-3 #font-face-interface)',
     'both lack the three members and the five interfaces', '2026-12-31', '2026-12-31'],
  %r{\Acss/css-conditional/container-queries/idlharness\.html CSSSupportsConditionRule } =>
    ['`CSSSupportsConditionRule` (css-conditional-5 #the-csssupportscondition-interface)',
     'both lack the interface, and drop an `@supports-condition` rule', '2026-12-31', '2026-12-31'],
  %r{\Asvg/idlharness\.window\.js ShadowAnimation } =>
    ['`ShadowAnimation` (SVG 2 #InterfaceShadowAnimation)', 'both lack the interface', '2026-12-31', '2026-12-31'],
  %r{
    \Acss/css-typed-om/(?:
      stylevalue-subclasses/css(?:RGB|HSL|HWB|Lab|LCH|OKLab|OKLCH)\.html\  | historical\.html\ .*\bCSSColorValue\b |
      idlharness\.html\ CSS(?:Color(?:Value)?|RGB|HSL|HWB|Lab|LCH|OKLab|OKLCH)\ interface
    )
  }x =>
    ['the colour objects of the CSS Typed OM, `CSSColorValue` and its subclasses (css-typed-om-1 #colorvalue-objects)',
     'both lack all nine interfaces, and have a colour be a plain `CSSStyleValue`', '2027-01-01', '2026-12-31'],
  %r{\Aweb-animations/idlharness\.window\.js (?:GroupEffect|SequenceEffect|AnimationNodeList|AnimationEffect|AnimationTimeline) } =>
    ['the group effects of web-animations-2 (#grouping-and-synchronization): `GroupEffect`, `SequenceEffect` and `AnimationNodeList`, the ' \
     'members of `AnimationEffect` that tell and change its place in one, and `AnimationTimeline.play()`',
     'both lack the three interfaces and the members', '2027-01-01', '2026-12-31'],
  %r{\Aweb-animations/idlharness\.window\.js Animation interface: .*\btrigger\b} =>
    ['`Animation.trigger` (web-animations-2)', 'both have `"trigger" in Animation.prototype` false', '2027-01-01', '2026-12-31'],
  %r{\Acss/css-break/parsing/break-(?:after|before|inside)-(?:computed|valid)\.html .*\bregion\b} =>
    ['the `region` and `avoid-region` breaks (css-break-4 #break-between)',
     'both have `CSS.supports("break-after", "region")` and `CSS.supports("break-inside", "avoid-region")` false', '2027-01-01', '2026-12-31'],
  %r{\Acss/css-(?:masking/parsing|shapes/shape-functions)/.* (?:e\.style\['[\w-]+'\] = "|Property [\w-]+ value ')ellipse\((?:[\w.%]+(?: at [^)]*)?\)|(?:closest|farthest)-corner\b)} =>
    ['an `ellipse()` of one radius, or of a corner keyword (css-shapes-1 #funcdef-basic-shape-ellipse)',
     'both have `CSS.supports("clip-path", "ellipse(3%)")` and `"ellipse(closest-corner 20%)"` false', '2027-01-01', '2026-12-31'],
  %r{\Ahtml/dom/idlharness\.https\.html HTML(?:Input|Embed)Element interface: .*\b[hv]space\b} =>
    ['the `hspace` and `vspace` of an `<input>` and an `<embed>` (HTML #dom-input-hspace)',
     'both have `"hspace" in` the two prototypes false (an `<img>` has them)', '2027-01-01', '2026-12-31'],
  %r{\Ahtml/dom/idlharness\.https\.html (?:MathMLAnchorElement |HTMLElement interface: .*\bhtmlCustomElementRegistry\b)} =>
    ['`MathMLAnchorElement` and the `htmlCustomElementRegistry` of an element (HTML)', 'both lack them', '2027-01-01', '2026-12-31'],
  %r{\Aservice-workers/service-worker/windowclient-ancestorOrigins\.} =>
    ['`WindowClient.ancestorOrigins` (Service Workers #client-ancestororigins)', 'it is `undefined` in both', '2027-01-01', '2026-12-31'],
  %r{\Acss/css-typed-om/the-stylepropertymap/properties/(?:fill-color|font-presentation)\.html |\Acss/css-typed-om/the-stylepropertymap/properties/white-space\.html .*(?:white-space-trim|\bdiscard\b)} =>
    ['`fill-color` (fill-stroke-3), `font-presentation` and `white-space-trim`, and the `discard` of `white-space-collapse` (css-text-4)',
     'both have `CSS.supports()` false for each', '2027-01-01', '2026-12-31'],
  %r{\Acss/css-typed-om/the-stylepropertymap/properties/(?:stroke-linejoin\.html .*\b(?:crop|arcs)\b|text-overflow\.html .*\bfade\b|text-combine-upright\.html .*\bdigits\b)} =>
    ['the `crop` and `arcs` joins of `stroke-linejoin` (fill-stroke-3), the `fade()` of `text-overflow` (css-overflow-4) and the `digits` of ' \
     '`text-combine-upright` (css-writing-modes-4)', 'both have `CSS.supports()` false for each', '2027-01-01', '2026-12-31'],
  %r{\Ahtml/rendering/widgets/button-layout/display-other\.html display: run-in} =>
    ['`display: run-in` (css-display-4 #run-in-layout)', 'both have `CSS.supports("display", "run-in")` false', '2027-01-01', '2026-12-31'],
  %r{\Acookies/origin-bound-cookies/} =>
    ['cookies bound to the port and the scheme that set them (layered-cookies #origin-bound-cookies)',
     'both show a cookie to another port, and to http, by default', '2027-01-01', '2026-12-31'],
  %r{\Acss/css-animations/parsing/keyframe-selectors\.html 'calc\(} =>
    ['a math function as a keyframe selector (css-animations-2 #keyframes)', 'both drop the keyframe', '2027-01-01', '2026-12-31'],
  %r{\Acss/css-properties-values-api/custom-property-explicit-inherit-invalidation\.html } =>
    ['the `inherit()` function (css-values-5 #inherit-notation)', 'both have `CSS.supports("color", "inherit(--a)")` false', '2027-01-01', '2026-12-31'],
  %r{
    \Ascroll-animations/css/timeline-names-ident-function\.html\  | \Acss/css-properties-values-api/registered-property-ident-function\.html\  |
    \Acss/css-(?:anchor-position|conditional/container-queries)/(?:anchor|position-try|container)-ident-function\.html\ 
  }x =>
    ['the `ident()` function (css-values-5 #ident), here as the name of a timeline, an anchor, a container or the like',
     'both have `CSS.supports("scroll-timeline-name", "ident(\"--a\" 1)")` and `CSS.supports("anchor-name", "ident(\"--a\" 1)")` false', '2026-12-31', '2026-12-31']
}.transform_values {|what, answers, measured = '2026-12-30', ruled = '2026-12-30'|
  "No engine ships it: #{what} is in neither Chrome 159 nor Firefox 162 (#{answers}; measured #{measured}). Ruled out of scope " \
    "by the user #{ruled} (CLAUDE.md rule 1) until Chrome or Firefox ships it."
}.freeze
def ruled_out_reason(rel, name = '')
  if rel.start_with?('css/css-masking/') && "#{rel} #{name}".include?('mask-border')
    MASK_BORDER_REASON
  elsif rel.start_with?('html/') && "#{rel} #{name}".match?(MEDIA_TRACKS)
    MEDIA_TRACKS_REASON
  elsif rel == 'css/css-view-transitions/idlharness.html' && name.match?(ELEMENT_TRANSITION_MEMBERS)
    ELEMENT_TRANSITION_MEMBERS_REASON
  elsif rel.match?(WORKLETS)
    WORKLETS_REASON
  elsif "#{rel} #{name}".match?(ICONS)
    ICONS_REASON
  elsif "#{rel} #{name}".match?(COLOUR_ALPHA)
    COLOUR_ALPHA_REASON
  elsif !name.empty? && !name.start_with?('[harness]')
    NEITHER_SHIPS.find {|asks, _| "#{rel} #{name}".match?(asks) }&.last
  end
end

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
           else proposal_reason(rel) || ruled_out_reason(rel)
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
      elsif (reason = proposal_reason(rel))
        out_list << { 'name' => name, 'reason' => reason }
      elsif (reason = ruled_out_reason(rel, name))
        out_list << { 'name' => name, 'reason' => reason }
      else
        in_list << name
      end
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

{WptRunner::EXPECTED_PATH => in_map, WptRunner::OUT_OF_SCOPE_PATH => out_map}.each do |path, contents|
  file = WptAllowlistFile.new(File.read(path))
  file.noted_without(contents).each {|rel| warn "#{File.basename(path)}: #{rel} has nothing left there — its comment goes with it" }
  File.write path, file.update(contents)
end

warn "wrote #{WptRunner::EXPECTED_PATH}"
warn "  and  #{WptRunner::OUT_OF_SCOPE_PATH}"
warn "  files:          #{files.size}"
warn "  completed:      #{completed_count}"
warn "  harness errors: #{error_count}"
warn "  in-scope:       #{in_map.size} files / #{in_subtests} subtests"
warn "  out-of-scope:   #{out_map.size} files / #{out_subtests} subtests"
