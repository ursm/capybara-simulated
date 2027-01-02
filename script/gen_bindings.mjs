// Generate the JS bindings of the interfaces the driver implements from their Web IDL (@webref/idl, the curated IDL of
// every web platform spec): per interface a `define<Name>(impl)` that makes its interface object — its members' argument
// counts, the conversion of each argument to its IDL type, the brand check of `this`, its constants, its class string,
// its indexed getter, stringifier and iterator — and hands the converted values to the implementation, `impl`, whose
// functions take the object first. Per callback interface, its legacy callback interface object and the call of each of
// its operations on a user object. What an interface does is its implementation's; the binding is what IDL says of it.
//
//   node script/gen_bindings.mjs           # write lib/capybara/simulated/js/src/generated/bindings.js
//   node script/gen_bindings.mjs --check   # fail where the written file is not what the IDL makes now
//
// An interface is generated once listed in INTERFACES; a construct of IDL no binding here makes yet is an error, not a
// silent gap.

import { parseAll } from '@webref/idl';
import { listAll as listAllElements } from '@webref/elements';
import { parse as parseIdl } from 'webidl2';
import { readFileSync, readdirSync, writeFileSync, mkdirSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const OUT = join(ROOT, 'lib', 'capybara', 'simulated', 'js', 'src', 'generated', 'bindings.js');
// …and the engine's side of it: the keyword tables of the enumerated attributes reflected (reflect.rs `reflectEnum`).
const RUST_OUT = join(ROOT, 'ext', 'csim_native', 'src', 'reflect_keywords.rs');

// The interfaces generated, by spec — each one's interface object the realm's global's property of its name as its binding
// is made (`exposeInterface`) — but, `asAsked`, as the module it names is first asked for it (`LAZY_INTERFACES`:
// svg-values.js, typed-om.js, sanitizer.js, highlights.js, scroll-timelines.js, text-tracks.js), and, `objectAsAsked`, one whose interface object alone is made
// so (style-proxy.js).
// `install`: an interface whose objects a hand-written class makes, its members
// generated onto that class's prototype (`install<Name>(iface, impl)`) — the class, its constructor and the objects it
// makes stay the hand-written code's, which registers the test that tells its objects apart. `omit`: what another spec
// adds to it that no implementation here answers yet, and why — a mixin it includes, by name; a partial interface of
// it, or a partial of a mixin it includes, by the spec's name. Anything else added is merged. `omitMembers`: single
// members no implementation answers, by name (and why). An interface that supports indexed or named properties — its
// special operations' and its extended attributes' to say how — is a legacy platform object (`legacyKind`): its objects
// made by `legacy<Name>(impl)`, the binding's where it makes them, the installing class's otherwise. `nativeIndexed`:
// an interface the binding makes whose objects with an indexed getter are made natively (webidl.js
// `nativeIndexedObject`), not as a Proxy; `native`: one whose objects the engine makes, its interceptors answering its
// indices and names (and why). `notSpecial`: a member its IDL declares a special operation that is none (and why).
// `crossOrigin`: the interface's
// CrossOriginProperties (HTML §7.2.1.3.1), what an object of it answers to another origin's script — each member by its
// name, an operation `'method'`, an attribute what of it is exposed (`'get'`, `'set'`, `'get set'`, the table's
// [[NeedsGet]] / [[NeedsSet]]) — emitted as `CROSS_ORIGIN_<NAME>_PROPERTIES`, a Set of the names, and
// `CROSS_ORIGIN_<NAME>_KINDS`, each one's kind (platform-globals.js, the WindowProxy and the Location of another origin).
// `shell`: `install`, and an interface whose class the binding makes too, as an event interface's: a class that `extends` the
// interface it inherits (`define<Name>(Parent, impl)`), or Object, so that it makes no object before its body, with no
// `super`, so nothing of a page's put in that chain is ever called, with PLATFORM or at all.
// Its object's slots one record, with the brand of each interface of the chain that is a shell's; `impl.construct(slots, …)` fills
// it for a script's construction, with its IDL constructor's arguments converted: `shellClass`. `platform: N`: the platform's own
// construction takes N arguments (`new X(PLATFORM, …)`, by position), which `impl.init(slots, …)` is handed; without it the platform
// makes none but its slots, with no `init`. `impl` is checked against it as the bridge loads (webidl.js `checkPlatformSteps`), and
// each `new X(PLATFORM, …)` of the sources as this generates (`checkPlatformConstructions`). `record`, with `shell`: its slots a
// record `impl.record()` makes, empty — of a class of the implementation's, whose getters read what it holds of the engine
// (a Request's of its request) — rather than one of no members. `slots`: the attributes whose getter reads a slot of the object's and no more, needing no
// implementation — a slot of the attribute's name, or, in an object among them, of the name it gives it: a setter, where it
// has one, stays the implementation's. `event`: an event interface, whose class the binding makes too (`eventInterface`:
// `define<Name>(Parent, impl)`), its attributes slots of its state that its init fills — but what `event` says otherwise.
// `steps`: attributes whose getter and setter steps the implementation's (`impl.get_x(state)`), no slot of theirs filled.
// `slots`, in `event`: attributes that read another's slot, by the slot. `init`: attributes `impl.init(state, init)` fills instead, as
// the object is made — and it may fill
// any other state of the event's: [] for that alone. `initialized`: its legacy `init…` operation goes on with
// `impl.initialized(state)`, for what it resets that no argument names. `selfChecked`, with `install`: the attributes whose
// getter's implementation is handed `this` unchecked and checks it itself — a hot one whose own answer tells an object of
// the interface from anything else in the one step (Node's tree accessors: the engine's, from the node's handle).
// `descriptors`: an interface whose every attribute is the CSS descriptor (or property) its name spells dashed
// (`marginTop` and `margin-top` alike), answered by `impl.get_descriptor(self, name)` / `impl.set_descriptor(self, name, v)`.
// `classOnly`: `install`, and an interface with no constructor whose class the binding makes too — no object a script or
// the platform constructs (Illegal constructor, always), chained to the class of the interface it inherits
// (`define<Name>(Parent, impl)`, a root one's `define<Name>(impl)`) — whose objects the hand-written code makes another
// way (a worker's global, the window's Location behind its Proxy), the test that tells them
// apart that code's to register. `define<Name>` answers the class, or, where it leaves something to define on an object
// (`installInterface`: a [Global] interface's members, [LegacyUnforgeable] ones), `{ iface, members }`.
// `made`: `install`, and an interface whose class the binding makes too (chained as a `classOnly` one's), its object the
// implementation's to make of `new.target` — a node, a range or a pattern the engine makes: `impl.construct(newTarget, …)`,
// with the IDL constructor's arguments converted — and to tell, `impl.brand(o)`: `madeClass`. The platform makes one by the
// same steps of the implementation's, past the constructor. (An interface with no IDL constructor is `classOnly`.)
// An overloaded constructor's steps, a `made` interface's or a `shell`'s, are each overload's own, named for its arguments as
// an overloaded operation's are: `impl.construct_sw_sh_settings(…)`.
// `incumbent`: [LegacyUnforgeable] members whose steps the incumbent is handed — the global of the realm of the script
// that called them (HTML's incumbent settings object), its implementation's last argument: an attribute's setter, an
// operation (of required arguments alone). Each one's function the engine's native operation (webidl.js
// `unforgeableMembers`), which pushes no JavaScript frame of its own; a [PutForwards] attribute's write forwards the
// incumbent to the setter it writes (`putForward`). Location's navigations are made by the incumbent's document (HTML
// "Location-object navigate"), `window.location = …` and `document.location = …` theirs.
// `engine`, with `shell`: the slot of the object's that holds its engine — an object whose methods ARE the interface's
// steps, `get_x()` / `set_x(v)` an attribute's and an operation's (an overload's) its name, called with the converted
// arguments alone and no implementation between: the binding's `this` check reads the engine.
// `namespace`: a namespace (Web IDL §3.13), not an interface — its object made and exposed on the global by the binding
// (`define<Name>Namespace(impl)`), each operation handed to `impl` with its arguments converted, no object; `prototype`:
// what the namespace object's [[Prototype]] is where its spec says other than %Object.prototype% (`'empty object'`).
// `unconverted`, in a namespace: the arguments (`operation.argument`) handed to `impl` as they were passed, typed `any`
// whatever their IDL type — where every engine converts none of them, so a value the type would refuse throws nothing.
// `steps`, in a namespace: by the spec whose partial has them, operations that are all one step of `impl`, handed each's name
// first (`CSS.px(1)`, `impl.unit('px', 1)`).
// GlobalEventHandlers' touch handlers, which a desktop with no touch screen — headless Chrome's and Firefox's, measured —
// exposes on no object: feature detection reads them (flatpickr binds `touchstart` instead of `mousedown` where
// `window.ontouchstart` is defined).
const NO_TOUCH = { 'touch-events': 'ontouch*: no touch screen, whose handlers a desktop browser exposes nowhere' };
// (…WindowEventHandlers' partials of APIs not implemented: the Window's, and a <body>'s / <frameset>'s, which reflect it)
const NO_WINDOW_HANDLERS = {
  gamepad: 'ongamepad*: the Gamepad API is not implemented',
  portals: 'portalHost / onportalactivate: portals are not implemented'
};
// Whether the JS value `expr` is null or undefined, as Web IDL's conversions ask (a nullable type's, a dictionary's): by
// identity, not `== null`, which an [[IsHTMLDDA]] object — `document.all` — equals too, though it is an object.
const nullish = (expr) => `(${expr} === null || ${expr} === undefined)`;
const INTERFACES = [
  ['dom', 'DOMTokenList'],
  ['dom', 'NodeFilter'],
  ['dom', 'NodeIterator'],
  ['dom', 'TreeWalker'],
  ['dom', 'Node', { classOnly: true, selfChecked: ['nodeType', 'parentNode', 'parentElement', 'firstChild', 'lastChild', 'previousSibling', 'nextSibling', 'textContent'] }],
  ['dom', 'CharacterData', { classOnly: true }],
  ['dom', 'Text', { made: true, omit: { GeometryUtils: 'getBoxQuads / convert*FromNode (cssom-view) are not implemented' } }],
  ['dom', 'Comment', { made: true }],
  ['dom', 'CDATASection', { classOnly: true }],
  ['dom', 'ProcessingInstruction', { made: true }],
  ['dom', 'DocumentType', { classOnly: true }],
  ['dom', 'Attr', { classOnly: true }],
  ['dom', 'DocumentFragment', { made: true }],
  ['dom', 'Element', {
    classOnly: true,
    omit: {
      'css-nav': 'spatial navigation is not implemented',
      'css-pseudo': 'pseudo(): CSSPseudoElement is not implemented',
      'css-view-transitions': 'startViewTransition / activeViewTransition: element-scoped transitions, which Chrome alone has',
      'element-timing': 'elementTiming: Element Timing is not implemented',
      pointerlock: 'requestPointerLock: Pointer Lock is not implemented',
      Region: 'regionOverset / getRegionFlowRanges: CSS Regions are not implemented',
      GeometryUtils: 'getBoxQuads / convert*FromNode (cssom-view) are not implemented',
      ARIANotifyMixin: 'ariaNotify: no accessibility tree to announce to'
    }
  }],
  ['dom', 'Document', {
    made: true,
    incumbent: ['location'],
    omit: {
      ...NO_TOUCH,
      'css-regions': 'namedFlows: CSS Regions are not implemented',
      GeometryUtils: 'getBoxQuads / convert*FromNode (cssom-view) are not implemented',
      'font-metrics-api': 'measureElement / measureText: the Font Metrics API is not implemented',
      'permissions-policy': 'permissionsPolicy: Permissions Policy is not implemented',
      'scroll-to-text-fragment': 'fragmentDirective: text fragments are not implemented',
      'trust-token-api': 'hasPrivateToken / hasRedemptionRecord: Private State Tokens are not implemented',
      webmcp: 'modelContext: WebMCP is not implemented',
      ARIANotifyMixin: 'ariaNotify: no accessibility tree to announce to'
    },
    omitMembers: {
      wasDiscarded: 'no discarding is modelled (Page Lifecycle)',
      pictureInPictureEnabled: 'no Picture-in-Picture',
      prerendering: 'no prerendering'
    }
  }],
  // The element interfaces, each installed on the class dom-class-aliases.js makes of it — its [Reflect…] members the
  // binding's own, the rest an implementation's.
  ['html', 'HTMLHtmlElement', { install: true }],
  ['html', 'HTMLHeadElement', { install: true }],
  ['html', 'HTMLTitleElement', { install: true }],
  ['html', 'HTMLBaseElement', { install: true }],
  ['html', 'HTMLMetaElement', { install: true }],
  ['html', 'HTMLHeadingElement', { install: true }],
  ['html', 'HTMLParagraphElement', { install: true }],
  ['html', 'HTMLHRElement', { install: true }],
  ['html', 'HTMLPreElement', { install: true }],
  ['html', 'HTMLQuoteElement', { install: true }],
  ['html', 'HTMLOListElement', { install: true }],
  ['html', 'HTMLUListElement', { install: true }],
  ['html', 'HTMLMenuElement', { install: true }],
  ['html', 'HTMLLIElement', { install: true }],
  ['html', 'HTMLDListElement', { install: true }],
  ['html', 'HTMLUnknownElement', { install: true }],
  ['html', 'HTMLDivElement', { install: true }],
  ['html', 'HTMLDataElement', { install: true }],
  ['html', 'HTMLTimeElement', { install: true }],
  ['html', 'HTMLSpanElement', { install: true }],
  ['html', 'HTMLBRElement', { install: true }],
  ['html', 'HTMLModElement', { install: true }],
  ['html', 'HTMLPictureElement', { install: true }],
  ['html', 'HTMLSourceElement', { install: true }],
  ['html', 'HTMLAudioElement', { install: true }],
  ['html', 'HTMLOptGroupElement', { install: true }],
  ['html', 'HTMLDetailsElement', { install: true }],
  ['html', 'HTMLDirectoryElement', { install: true }],
  ['html', 'HTMLFontElement', { install: true }],
  ['html', 'HTMLParamElement', { install: true }],
  ['html', 'HTMLMapElement', { install: true }],
  ['html', 'HTMLLabelElement', { install: true }],
  ['html', 'HTMLLegendElement', { install: true }],
  ['html', 'HTMLDataListElement', { install: true }],
  ['html', 'HTMLEmbedElement', { install: true }],
  ['html', 'HTMLFrameElement', { install: true }],
  ['html', 'HTMLMarqueeElement', { install: true }],
  ['html', 'HTMLAnchorElement', {
    install: true,
    omit: { 'private-click-measurement': 'attributionSourceId: Private Click Measurement is not implemented (a WICG proposal)' }
  }],
  ['html', 'HTMLAreaElement', { install: true }],
  ['html', 'HTMLImageElement', { install: true }],
  ['html', 'HTMLIFrameElement', {
    install: true,
    omit: {
      'anonymous-iframe': 'credentialless: credentialless iframes are not implemented',
      'connection-allowlists': 'connectionAllowlist: Connection Allowlists are not implemented (a WICG proposal)',
      'csp-embedded-enforcement': 'csp: CSP Embedded Enforcement is not implemented',
      'permissions-policy': 'permissionsPolicy: the Permissions Policy API is not implemented',
      'trust-token-api': 'privateToken: Private State Tokens are not implemented (a WICG proposal)'
    }
  }],
  ['html', 'HTMLObjectElement', { install: true }],
  ['html', 'TimeRanges'],
  ['html', 'HTMLMediaElement', {
    install: true,
    omit: {
      'audio-output': 'sinkId / setSinkId: audio output devices are not modelled (no sound is played)',
      'encrypted-media': 'Encrypted Media Extensions are not implemented',
      'mediacapture-fromelement': 'captureStream: media capture from an element is not implemented',
      'remote-playback': 'the Remote Playback API is not implemented'
    },
    omitMembers: {
      srcObject: 'a media provider object (MediaStream, MediaSource, Blob) is not modelled',
      audioTracks: 'AudioTrackList is not implemented',
      videoTracks: 'VideoTrackList is not implemented'
    }
  }],
  ['html', 'HTMLVideoElement', {
    install: true,
    omit: {
      'media-playback-quality': 'getVideoPlaybackQuality: playback quality is not modelled (no frame is presented as it plays)',
      'picture-in-picture': 'Picture-in-Picture is not implemented',
      'video-rvfc': 'requestVideoFrameCallback: no frame is presented'
    }
  }],
  ['html', 'HTMLBodyElement', {
    install: true,
    omit: { ...NO_WINDOW_HANDLERS, compat: 'onorientationchange: a mobile-only legacy, which a desktop browser has not' }
  }],
  ['html', 'HTMLFrameSetElement', { install: true, omit: NO_WINDOW_HANDLERS }],
  ['html', 'HTMLOutputElement', { install: true }],
  ['html', 'HTMLFieldSetElement', { install: true }],
  ['html', 'HTMLButtonElement', { install: true }],
  ['html', 'HTMLOptionElement', { install: true }],
  ['html', 'HTMLTextAreaElement', { install: true }],
  ['html', 'HTMLSelectElement', { install: true }],
  ['html', 'HTMLFormElement', { install: true }],
  ['html', 'HTMLInputElement', {
    install: true,
    omitMembers: {
      alpha: 'neither Chrome nor Firefox has it (2026-12-30)',
      webkitEntries: 'the Entries API\'s file system entries are not implemented'
    }
  }],
  ['html', 'HTMLCanvasElement', {
    install: true,
    omit: { 'mediacapture-fromelement': 'captureStream: media capture from a canvas is not implemented' }
  }],
  ['html', 'HTMLLinkElement', { install: true }],
  ['html', 'HTMLScriptElement', { install: true }],
  ['html', 'HTMLDialogElement', { install: true }],
  ['html', 'HTMLMeterElement', { install: true }],
  ['html', 'HTMLProgressElement', { install: true }],
  ['html', 'HTMLTemplateElement', { install: true }],
  ['html', 'HTMLSlotElement', { install: true }],
  ['html', 'HTMLTrackElement', { install: true }],
  ['html', 'HTMLStyleElement', { install: true }],
  ['html', 'HTMLSelectedContentElement', { install: true }],
  ['html', 'HTMLTableElement', { install: true }],
  ['html', 'HTMLTableCaptionElement', { install: true }],
  ['html', 'HTMLTableColElement', { install: true }],
  ['html', 'HTMLTableSectionElement', { install: true }],
  ['html', 'HTMLTableRowElement', { install: true }],
  ['html', 'HTMLTableCellElement', { install: true }],
  ['html', 'HTMLElement', {
    install: true,
    omit: {
      ...NO_TOUCH,
      'container-timing': 'containerTiming / containerTimingIgnore: Container Timing is not implemented (a WICG proposal)',
      'edit-context': 'editContext: EditContext is not implemented'
    },
    omitMembers: {
      headingOffset: 'heading levels are not computed',
      headingReset: 'heading levels are not computed',
      scrollParent: 'the scroll container is not exposed'
    }
  }],
  ['SVG', 'SVGElement', { install: true, omit: NO_TOUCH }],
  ['SVG', 'SVGGraphicsElement', { install: true }],
  ['SVG', 'SVGGeometryElement', { install: true }],
  ['SVG', 'SVGSVGElement', { install: true }],
  ['SVG', 'SVGGElement', { install: true }],
  ['SVG', 'SVGDefsElement', { install: true }],
  ['SVG', 'SVGDescElement', { install: true }],
  ['SVG', 'SVGMetadataElement', { install: true }],
  ['SVG', 'SVGTitleElement', { install: true }],
  ['SVG', 'SVGSymbolElement', { install: true }],
  ['SVG', 'SVGUseElement', { install: true }],
  ['SVG', 'SVGSwitchElement', { install: true }],
  ['SVG', 'SVGStyleElement', { install: true }],
  ['SVG', 'SVGRectElement', { install: true }],
  ['SVG', 'SVGCircleElement', { install: true }],
  ['SVG', 'SVGEllipseElement', { install: true }],
  ['SVG', 'SVGLineElement', { install: true }],
  ['SVG', 'SVGPolylineElement', { install: true }],
  ['SVG', 'SVGPolygonElement', { install: true }],
  ['svg-paths', 'SVGPathElement', { install: true, omit: { SVGPathData: 'getPathData / setPathData: SVGPathSegment is not implemented' }, omitMembers: { getPathSegmentAtLength: 'SVGPathSegment is not implemented' } }],
  ['SVG', 'SVGTextContentElement', { install: true }],
  ['SVG', 'SVGTextPositioningElement', { install: true }],
  ['SVG', 'SVGTextElement', { install: true }],
  ['SVG', 'SVGTSpanElement', { install: true }],
  ['SVG', 'SVGTextPathElement', { install: true }],
  ['SVG', 'SVGImageElement', { install: true }],
  ['SVG', 'SVGForeignObjectElement', { install: true }],
  ['SVG', 'SVGMarkerElement', { install: true }],
  ['SVG', 'SVGGradientElement', { install: true }],
  ['SVG', 'SVGLinearGradientElement', { install: true }],
  ['SVG', 'SVGRadialGradientElement', { install: true }],
  ['SVG', 'SVGStopElement', { install: true }],
  ['SVG', 'SVGPatternElement', { install: true }],
  ['SVG', 'SVGScriptElement', { install: true }],
  // (…SVG's `<a>`: its link types, which no other SVG element has)
  ['SVG', 'SVGAElement', {
    install: true,
    omit: { HyperlinkElementUtils: "the URL decomposition members are HTML's <a>'s alone here" }
  }],
  ['SVG', 'SVGViewElement', { install: true }],
  ['css-masking', 'SVGClipPathElement', { install: true }],
  ['css-masking', 'SVGMaskElement', { install: true }],
  ['filter-effects', 'SVGFilterElement', { install: true }],
  ['filter-effects', 'SVGFEBlendElement', { install: true }],
  ['filter-effects', 'SVGFEColorMatrixElement', { install: true }],
  ['filter-effects', 'SVGFEComponentTransferElement', { install: true }],
  ['filter-effects', 'SVGComponentTransferFunctionElement', { install: true }],
  ['filter-effects', 'SVGFEFuncRElement', { install: true }],
  ['filter-effects', 'SVGFEFuncGElement', { install: true }],
  ['filter-effects', 'SVGFEFuncBElement', { install: true }],
  ['filter-effects', 'SVGFEFuncAElement', { install: true }],
  ['filter-effects', 'SVGFECompositeElement', { install: true }],
  ['filter-effects', 'SVGFEConvolveMatrixElement', { install: true }],
  ['filter-effects', 'SVGFEDiffuseLightingElement', { install: true }],
  ['filter-effects', 'SVGFEDistantLightElement', { install: true }],
  ['filter-effects', 'SVGFEPointLightElement', { install: true }],
  ['filter-effects', 'SVGFESpotLightElement', { install: true }],
  ['filter-effects', 'SVGFEDisplacementMapElement', { install: true }],
  ['filter-effects', 'SVGFEDropShadowElement', { install: true }],
  ['filter-effects', 'SVGFEFloodElement', { install: true }],
  ['filter-effects', 'SVGFEGaussianBlurElement', { install: true }],
  ['filter-effects', 'SVGFEImageElement', { install: true }],
  ['filter-effects', 'SVGFEMergeElement', { install: true }],
  ['filter-effects', 'SVGFEMergeNodeElement', { install: true }],
  ['filter-effects', 'SVGFEMorphologyElement', { install: true }],
  ['filter-effects', 'SVGFEOffsetElement', { install: true }],
  ['filter-effects', 'SVGFESpecularLightingElement', { install: true }],
  ['filter-effects', 'SVGFETileElement', { install: true }],
  ['filter-effects', 'SVGFETurbulenceElement', { install: true }],
  ['svg-animations', 'SVGAnimationElement', { install: true }],
  ['svg-animations', 'SVGAnimateElement', { install: true }],
  ['svg-animations', 'SVGSetElement', { install: true }],
  ['svg-animations', 'SVGAnimateMotionElement', { install: true }],
  ['svg-animations', 'SVGAnimateTransformElement', { install: true }],
  ['svg-animations', 'SVGMPathElement', { install: true }],
  // (…the Console Standard's namespace object requirements: its [[Prototype]] an empty object, as if by
  // ObjectCreate(%Object.prototype%))
  ['console', 'console', {
    namespace: true,
    prototype: 'empty object',
    // (…whose two non-label conversions no engine makes: `console.table(data, 'a')`, `console.table(data, [x])` with an
    // `x` whose toString throws, `console.dir(item, 5)` — each a TypeError or the error by the IDL, and each throwing
    // nothing in Chrome or Firefox (measured 2026-12-10), the open whatwg/console#21 and #249 over the text. A logging
    // call that throws breaks the page that made it. The labels stay DOMStrings: count / countReset / time / timeLog /
    // timeEnd with a Symbol, or an object whose toString throws, throw in both engines as the IDL says)
    unconverted: {
      'table.properties': 'no engine converts a table\'s column list',
      'dir.options': 'no engine converts dir\'s options'
    }
  }],
  ['cssom', 'CSS', {
    namespace: true,
    asAsked: 'cssNamespace',
    steps: { 'css-typed-om': 'unit' },
    omit: {
      'css-animation-worklet': 'animationWorklet: Animation Worklet is not implemented',
      'css-layout-api': 'layoutWorklet: the CSS Layout API is not implemented',
      'css-paint-api': 'paintWorklet: the CSS Painting API is not implemented',
      'css-images-4': 'elementSources: element() images are not implemented',
      'css-parser-api': 'parseStylesheet and the rest: the CSS Parser API is not implemented (a WICG proposal)'
    }
  }],
  ['mathml-core', 'MathMLElement', { install: true, omit: NO_TOUCH }],
  ['html', 'Sanitizer', { shell: true, asAsked: 'sanitizer' }],
  ['trusted-types', 'TrustedHTML', { classOnly: true, asAsked: 'trustedTypes' }],
  ['trusted-types', 'TrustedScript', { classOnly: true, asAsked: 'trustedTypes' }],
  ['trusted-types', 'TrustedScriptURL', { classOnly: true, asAsked: 'trustedTypes' }],
  ['trusted-types-ed', 'TrustedHTMLParserOptions', { classOnly: true, asAsked: 'trustedTypes' }],
  ['trusted-types', 'TrustedTypePolicyFactory', { shell: true, platform: 0, asAsked: 'trustedTypes' }],
  ['trusted-types', 'TrustedTypePolicy', { shell: true, platform: 2, asAsked: 'trustedTypes', slots: ['name'] }],
  ['scroll-animations', 'ScrollTimeline', { shell: true, platform: 1, asAsked: 'scrollTimelines' }],
  ['scroll-animations', 'ViewTimeline', { shell: true, platform: 2, asAsked: 'scrollTimelines', slots: ['subject'] }],
  ['css-highlight-api', 'Highlight', { shell: true, asAsked: 'highlights' }],
  ['css-highlight-api', 'HighlightRegistry', { shell: true, platform: 0, asAsked: 'highlights' }],
  ['html', 'TextTrackList', { shell: true, platform: 1, asAsked: 'textTracks' }],
  ['html', 'TextTrack', {
    shell: true, platform: 1, asAsked: 'textTracks',
    omit: { 'media-source': 'sourceBuffer: Media Source Extensions are not implemented' }
  }],
  ['html', 'TextTrackCueList', { asAsked: 'textTracks' }],
  ['html', 'TextTrackCue', { shell: true, asAsked: 'textTracks' }],
  ['html', 'TrackEvent', { event: {}, asAsked: 'textTracks' }],
  ['webvtt', 'VTTCue', { shell: true, platform: 1, asAsked: 'textTracks' }],
  ['webvtt', 'VTTRegion', { shell: true, platform: 1, asAsked: 'textTracks', slots: ['id', 'width', 'lines', 'regionAnchorX', 'regionAnchorY', 'viewportAnchorX', 'viewportAnchorY', 'scroll'] }],
  ['html', 'Window', {
    classOnly: true,
    incumbent: ['location'],
    omit: {
      ...NO_TOUCH,
      ...NO_WINDOW_HANDLERS,
      'anonymous-iframe': 'credentialless: credentialless iframes are not implemented',
      compat: 'orientation / onorientationchange: a mobile-only legacy, which a desktop browser has not',
      cookiestore: 'cookieStore: the Cookie Store API is not implemented',
      'crash-reporting': 'crashReport: crash reporting is not implemented',
      'css-nav': 'navigate: spatial navigation is not implemented',
      'css-sizing-4': 'requestResize: not implemented',
      'css-viewport': 'viewport: the Viewport segments API is not implemented',
      'digital-goods': 'getDigitalGoodsService: the Digital Goods API is not implemented',
      'document-picture-in-picture': 'documentPictureInPicture: Document Picture-in-Picture is not implemented',
      'fenced-frame': 'fence: fenced frames are not implemented',
      fetch: 'fetch / fetchLater: the Fetch polyfill converts its own arguments; fetchLater is not implemented',
      'file-system-access': 'show*Picker: the File System Access pickers are not implemented',
      'local-font-access': 'queryLocalFonts: Local Font Access is not implemented',
      'manifest-incubations': 'onappinstalled / onbeforeinstallprompt: app installation is not implemented',
      'orientation-event': 'ondevice*: device orientation and motion are not implemented',
      PushManagerAttribute: 'pushManager: the Push API is not implemented',
      'scheduling-apis': 'scheduler: the Prioritized Task Scheduling API is not implemented',
      'speech-api': 'speechSynthesis: the Web Speech API is not implemented',
      'web-app-launch': 'launchQueue: app launch handling is not implemented',
      'window-management': 'getScreenDetails: multi-screen window placement is not implemented'
    },
    crossOrigin: {
      window:      'get',
      self:        'get',
      location:    'get set',
      close:       'method',
      closed:      'get',
      focus:       'method',
      blur:        'method',
      frames:      'get',
      length:      'get',
      top:         'get',
      opener:      'get',
      parent:      'get',
      postMessage: 'method'
    }
  }],
  // (…a Window's too: none of them exposed across origins, and so each asked whether its `this` is one of another origin's, a
  // SecurityError, before its arguments are counted)
  ['dom', 'EventTarget', { install: true, crossOrigin: {}, omit: { observable: 'when: Observables are not implemented' } }],
  ['dom', 'Event', {
    event: {
      steps: ['cancelBubble', 'returnValue'],
      slots: { srcElement: 'target', defaultPrevented: 'canceled', timeStamp: 'ts' }
    }
  }],
  ['dom', 'CustomEvent', { event: {} }],
  ['uievents', 'UIEvent', {
    event: { steps: ['which'] },
    omit: { 'input-device-capabilities': 'sourceCapabilities: InputDeviceCapabilities is not implemented (a WICG proposal; Firefox has none)' }
  }],
  ['uievents', 'FocusEvent', { event: {} }],
  ['pointerevents', 'MouseEvent', {
    event: {
      steps: ['layerX', 'layerY', 'pageX', 'pageY', 'offsetX', 'offsetY'],
      slots: { x: 'clientX', y: 'clientY' },
      init: ['screenX', 'screenY', 'clientX', 'clientY'],
      initialized: true
    }
  }],
  ['pointerevents', 'WheelEvent', { event: {}, omitMembers: { momentum: 'a draft of Pointer Events neither Chrome nor Firefox has' } }],
  ['uievents', 'TextEvent', { event: { initialized: true } }],
  ['uievents', 'InputEvent', { event: { init: [] } }],
  ['uievents', 'KeyboardEvent', { event: { init: [], initialized: true } }],
  ['uievents', 'CompositionEvent', { event: { initialized: true } }],
  ['svg-animations', 'TimeEvent', { event: {} }],
  ['pointerevents', 'PointerEvent', { event: { init: ['tiltX', 'tiltY', 'altitudeAngle', 'azimuthAngle'] } }],
  ['touch-events', 'Touch', {
    shell: true,
    slots: ['identifier', 'target', 'screenX', 'screenY', 'clientX', 'clientY', 'pageX', 'pageY', 'radiusX', 'radiusY', 'rotationAngle', 'force', 'altitudeAngle', 'azimuthAngle', 'touchType']
  }],
  ['touch-events', 'TouchList'],
  ['touch-events', 'TouchEvent', {
    event: { init: ['touches', 'targetTouches', 'changedTouches'] },
    notSpecial: { getModifierState: 'the plain operation Chrome and Firefox have, no named property of the event' }
  }],
  ['html', 'DataTransfer', { shell: true, slots: [{ items: 'list', files: 'filesView' }] }],
  ['html', 'DataTransferItemList'],
  ['html', 'DataTransferItem', {
    omit: {
      'entries-api': 'webkitGetAsEntry: the File and Directory Entries API is not implemented',
      'file-system-access': 'getAsFileSystemHandle: the File System Access API is not implemented'
    }
  }],
  ['css-font-loading', 'FontFace', {
    shell: true,
    omitMembers: {
      features: 'FontFaceFeatures is empty in the draft ("the CSSWG is still discussing what goes in here")',
      variations: 'a face\'s variation axes are not read from its file',
      palettes: 'a face\'s color palettes are not read from its file'
    }
  }],
  ['css-font-loading', 'FontFaceSet', { shell: true, platform: 1 }],
  ['html', 'MediaError', { slots: ['code', 'message'] }],
  ['html', 'ImageData', { shell: true, platform: 5, slots: ['width', 'height', 'data', 'pixelFormat', 'colorSpace'] }],
  ['html', 'ImageBitmap'],
  ['html', 'BarProp'],
  // (…`document.all`, an object the engine makes (legacy.rs `allCollectionObject`), whose interceptors answer its indices and
  // names)
  ['html', 'HTMLAllCollection', {
    shell: true,
    native: "the undetectable object's interceptors (legacy.rs)"
  }],
  // (…the PDF viewer plugins and their MIME types, HTML §8.9.1.6's fixed lists where the user agent views PDFs inline —
  // this one, whose `pdfViewerEnabled` is true: each named by its name or type, [LegacyUnenumerableNamedProperties])
  ['html', 'PluginArray'],
  ['html', 'MimeTypeArray'],
  ['html', 'Plugin', { slots: ['name'] }],
  ['html', 'MimeType', { slots: ['type'] }],
  ['html', 'External'],
  ['html', 'CustomElementRegistry', { shell: true }],
  ['html', 'ValidityState'],
  ['html', 'CustomStateSet', { shell: true, platform: 1 }],
  ['html', 'ElementInternals', { shell: true, platform: 1, slots: ['states'] }],
  ['html', 'DOMStringMap', { shell: true }],
  ['dom', 'HTMLCollection', { classOnly: true }],
  ['html', 'HTMLOptionsCollection', { classOnly: true }],
  ['html', 'HTMLFormControlsCollection', { classOnly: true }],
  ['dom', 'NodeList', { classOnly: true }],
  ['html', 'RadioNodeList', { classOnly: true }],
  ['dom', 'NamedNodeMap', { shell: true }],
  ['html', 'CanvasGradient'],
  ['html', 'TextMetrics'],
  ['html', 'CanvasPattern'],
  ['html', 'Path2D', { shell: true }],
  ['html', 'CanvasRenderingContext2D', { shell: true, platform: 1, engine: 'engine' }],
  ['html', 'OffscreenCanvasRenderingContext2D', { shell: true, platform: 1, engine: 'engine' }],
  ['html', 'ImageBitmapRenderingContext', { shell: true, platform: 1, engine: 'engine' }],
  ['html', 'OffscreenCanvas', { shell: true }],
  ['SVG', 'SVGAnimatedString'],
  ['engines', 'SVGPoint', { asAsked: 'svgValues' }],
  ['engines', 'SVGRect', { asAsked: 'svgValues' }],
  ['engines', 'SVGMatrix', { asAsked: 'svgValues' }],
  ['SVG', 'SVGNumber', { asAsked: 'svgValues' }],
  ['SVG', 'SVGLength', { asAsked: 'svgValues' }],
  ['SVG', 'SVGAngle', { asAsked: 'svgValues' }],
  ['SVG', 'SVGPreserveAspectRatio', { asAsked: 'svgValues' }],
  ['SVG', 'SVGTransform', { asAsked: 'svgValues' }],
  ['SVG', 'SVGNumberList', { asAsked: 'svgValues' }],
  ['SVG', 'SVGLengthList', { asAsked: 'svgValues' }],
  ['SVG', 'SVGPointList', { asAsked: 'svgValues' }],
  ['SVG', 'SVGTransformList', { asAsked: 'svgValues' }],
  ['SVG', 'SVGStringList', { asAsked: 'svgValues' }],
  ['SVG', 'SVGAnimatedBoolean', { asAsked: 'svgValues' }],
  ['SVG', 'SVGAnimatedEnumeration', { asAsked: 'svgValues' }],
  ['SVG', 'SVGAnimatedInteger', { asAsked: 'svgValues' }],
  ['SVG', 'SVGAnimatedNumber', { asAsked: 'svgValues' }],
  ['SVG', 'SVGAnimatedLength', { asAsked: 'svgValues', slots: ['baseVal', 'animVal'] }],
  ['SVG', 'SVGAnimatedAngle', { asAsked: 'svgValues', slots: ['baseVal', 'animVal'] }],
  ['SVG', 'SVGAnimatedRect', { asAsked: 'svgValues', slots: ['baseVal', 'animVal'] }],
  ['SVG', 'SVGAnimatedPreserveAspectRatio', { asAsked: 'svgValues', slots: ['baseVal', 'animVal'] }],
  ['SVG', 'SVGAnimatedNumberList', { asAsked: 'svgValues', slots: ['baseVal', 'animVal'] }],
  ['SVG', 'SVGAnimatedLengthList', { asAsked: 'svgValues', slots: ['baseVal', 'animVal'] }],
  ['SVG', 'SVGAnimatedTransformList', { asAsked: 'svgValues', slots: ['baseVal', 'animVal'] }],
  ['SVG', 'SVGUnitTypes', { shell: true }],
  ['clipboard-apis', 'ClipboardItem', { shell: true, platform: 1, slots: ['presentationStyle', 'types'] }],
  ['clipboard-apis', 'Clipboard', { shell: true }],
  ['screen-orientation', 'ScreenOrientation', { shell: true }],
  ['html', 'UserActivation', { shell: true }],
  ['netinfo', 'NetworkInformation', {
    shell: true,
    omitMembers: {
      type: 'Chrome answers no connection type on a desktop, nor Firefox any NetworkInformation (measured)',
      downlinkMax: 'Chrome answers no maximum downlink on a desktop, nor Firefox any NetworkInformation (measured)'
    }
  }],
  ['mediacapture-streams', 'MediaDevices', {
    shell: true,
    omit: {
      'audio-output': 'selectAudioOutput: audio output devices are not implemented',
      'capture-handle-identity': 'setCaptureHandleConfig: Capture Handle is not implemented',
      'mediacapture-viewport': 'getViewportMedia: viewport capture is not implemented',
      'mediacapture-extensions': 'defaultSemantics: not implemented',
      'mediacapture-handle-actions': 'setSupportedCaptureActions / oncaptureaction: not implemented',
      'screen-capture': 'getDisplayMedia: screen capture is not implemented (its options name a CaptureController)'
    }
  }],
  ['media-capabilities', 'MediaCapabilities', { shell: true }],
  ['html', 'MessageChannel', { shell: true, slots: ['port1', 'port2'] }],
  ['html', 'MessagePort', {
    shell: true, platform: 0,
    omitMembers: { onclose: 'withdrawn from the HTML Standard — no close event is fired at a port; Chrome and Firefox have none' }
  }],
  ['html', 'BroadcastChannel', { shell: true, slots: ['name'] }],
  ['html', 'CloseWatcher', { shell: true }],
  ['html', 'EventSource', { shell: true }],
  ['websockets', 'WebSocket', { shell: true }],
  ['html', 'DragEvent', { event: {} }],
  ['html', 'PopStateEvent', { event: {} }],
  ['html', 'HashChangeEvent', { event: {} }],
  ['html', 'PageTransitionEvent', { event: {} }],
  ['html', 'PageRevealEvent', { event: {} }],
  ['html', 'PageSwapEvent', { event: {}, asAsked: 'navigationAPI' }],
  ['html', 'Navigation', { shell: true, platform: 0, asAsked: 'navigationAPI' }],
  ['html', 'NavigationHistoryEntry', { shell: true, platform: 1, asAsked: 'navigationAPI' }],
  ['html', 'NavigationTransition', { asAsked: 'navigationAPI' }],
  ['html', 'NavigationActivation', { asAsked: 'navigationAPI' }],
  ['html', 'NavigationDestination', { asAsked: 'navigationAPI' }],
  ['html', 'NavigationPrecommitController', { asAsked: 'navigationAPI' }],
  ['html', 'NavigateEvent', { event: {}, asAsked: 'navigationAPI' }],
  ['html', 'NavigationCurrentEntryChangeEvent', { event: {}, asAsked: 'navigationAPI' }],
  ['CSP', 'SecurityPolicyViolationEvent', { event: {} }],
  ['html', 'BeforeUnloadEvent', { event: {} }],
  ['html', 'ErrorEvent', { event: {} }],
  ['html', 'PromiseRejectionEvent', { event: {} }],
  ['html', 'SubmitEvent', { event: {} }],
  ['html', 'FormDataEvent', { event: {} }],
  ['html', 'ToggleEvent', { event: { steps: ['source'], init: [] } }],
  ['html', 'CommandEvent', { event: { steps: ['source'], init: [] } }],
  ['html', 'StorageEvent', { event: {} }],
  ['html', 'MessageEvent', { event: {} }],
  ['xhr', 'ProgressEvent', { event: {} }],
  ['websockets', 'CloseEvent', { event: {} }],
  ['css-animations', 'AnimationEvent', { event: {} }],
  ['css-transitions', 'TransitionEvent', { event: {} }],
  ['css-contain', 'ContentVisibilityAutoStateChangeEvent', { event: {} }],
  ['web-animations-2', 'AnimationPlaybackEvent', { event: {} }],
  ['clipboard-apis', 'ClipboardEvent', { event: {} }],
  ['cssom-view', 'MediaQueryListEvent', { event: {} }],
  ['IndexedDB', 'IDBVersionChangeEvent', { event: {} }],
  ['IndexedDB', 'IDBRequest', { shell: true, platform: 2, slots: ['source', 'transaction'] }],
  ['IndexedDB', 'IDBOpenDBRequest', { shell: true, platform: 0 }],
  ['IndexedDB', 'IDBFactory', { shell: true, platform: 0 }],
  ['IndexedDB', 'IDBDatabase', { shell: true, platform: 1 }],
  ['IndexedDB', 'IDBTransaction', { shell: true, platform: 5, slots: ['mode', 'durability', 'error', { db: 'connection' }] }],
  ['IndexedDB', 'IDBObjectStore', { shell: true, platform: 2, slots: ['name', 'keyPath', 'transaction'] }],
  ['IndexedDB', 'IDBIndex', { shell: true, platform: 2, slots: ['name', 'keyPath', { objectStore: 'storeHandle' }] }],
  ['IndexedDB', 'IDBKeyRange', { shell: true, platform: 4, slots: ['lowerOpen', 'upperOpen'] }],
  ['IndexedDB', 'IDBRecord', { shell: true, platform: 3, slots: ['key', 'primaryKey', 'value'] }],
  ['IndexedDB', 'IDBCursor', { shell: true, platform: 1, slots: ['source', 'direction', 'request', { key: 'keyValue', primaryKey: 'primaryKeyValue' }] }],
  ['IndexedDB', 'IDBCursorWithValue', { shell: true, platform: 1 }],
  ['html', 'DOMStringList'],
  ['html', 'Location', {
    classOnly: true,
    crossOrigin: { href: 'set', replace: 'method' },
    // (…a Location with no document answers whoever asks: its steps make the check)
    checksItself: ['ancestorOrigins'],
    incumbent: ['href', 'protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'assign', 'replace']
  }],
  ['html', 'History', { shell: true, platform: 0 }],
  ['css-font-loading', 'FontFaceSetLoadEvent', { event: {} }],
  ['gamepad', 'GamepadEvent', { event: {} }],
  ['orientation-event', 'DeviceMotionEventAcceleration', { slots: ['x', 'y', 'z'] }],
  ['orientation-event', 'DeviceMotionEventRotationRate', { slots: ['alpha', 'beta', 'gamma'] }],
  ['orientation-event', 'DeviceMotionEvent', { event: { init: ['acceleration', 'accelerationIncludingGravity', 'rotationRate'] } }],
  ['orientation-event', 'DeviceOrientationEvent', { event: {} }],
  ['webidl', 'DOMException', { install: true, slots: ['name', 'message', 'code'] }],
  ['webidl', 'QuotaExceededError', { install: true, slots: ['quota', 'requested'] }],
  ['dom', 'DOMImplementation', { shell: true, platform: 1 }],
  ['geometry', 'DOMPointReadOnly', { shell: true }],
  ['geometry', 'DOMPoint', { shell: true }],
  ['geometry', 'DOMRectReadOnly', { shell: true }],
  ['geometry', 'DOMRect', { shell: true }],
  ['geometry', 'DOMRectList'],
  ['geometry', 'DOMQuad', { shell: true }],
  ['geometry', 'DOMMatrixReadOnly', { shell: true, slots: ['is2D'] }],
  ['geometry', 'DOMMatrix', { shell: true }],
  ['html', 'Origin', { shell: true }],
  ['url', 'URL', { shell: true }],
  ['url', 'URLSearchParams', { shell: true }],
  ['urlpattern', 'URLPattern', { made: true }],
  ['fetch', 'Headers', { shell: true }],
  ['xhr', 'FormData', { shell: true }],
  ['html', 'Storage', { shell: true }],
  ['dom', 'XMLDocument', { classOnly: true }],
  ['engines', 'HTMLDocument', { classOnly: true }],
  ['webcrypto', 'CryptoKey', { shell: true, platform: 1 }],
  ['webcrypto', 'SubtleCrypto', { shell: true }],
  ['webcrypto', 'Crypto', { shell: true, platform: 0, slots: ['subtle'] }],
  ['service-workers', 'Cache', { shell: true, platform: 1 }],
  ['service-workers', 'CacheStorage', { shell: true }],
  ['requestidlecallback', 'IdleDeadline', { shell: true, platform: 1, slots: ['didTimeout'] }],
  ['web-locks', 'LockManager', { shell: true }],
  ['storage', 'StorageManager', { shell: true, omit: { fs: 'getDirectory: the origin private file system is not implemented' } }],
  ['web-locks', 'Lock', { shell: true, platform: 2, slots: ['name', 'mode'] }],
  ['service-workers', 'ServiceWorker', { shell: true, platform: 3, slots: ['scriptURL', 'state'] }],
  ['service-workers', 'ServiceWorkerRegistration', {
    slots: ['scope'],
    shell: true, platform: 2,
    omit: {
      'background-fetch': 'backgroundFetch: Background Fetch is not implemented',
      'background-sync': 'sync: Background Sync is not implemented',
      'content-index': 'index: the Content Index API is not implemented',
      cookiestore: 'cookies: the Cookie Store API is not implemented',
      notifications: 'showNotification / getNotifications: notifications are not implemented',
      'periodic-background-sync': 'periodicSync: Periodic Background Sync is not implemented',
      'web-based-payment-handler': 'paymentManager: payment handlers are not implemented',
      PushManagerAttribute: 'pushManager: the Push API is not implemented'
    }
  }],
  ['service-workers', 'ServiceWorkerContainer', { shell: true, platform: 0 }],
  ['service-workers', 'NavigationPreloadManager', { shell: true, platform: 1 }],
  ['html', 'Worker', { shell: true }],
  ['html', 'SharedWorker', { shell: true, slots: ['port'] }],
  ['credential-management', 'Credential', { shell: true, slots: ['id', 'type'] }],
  ['credential-management', 'CredentialsContainer', { shell: true }],
  ['webauthn', 'PublicKeyCredential', { shell: true, platform: 2, slots: ['rawId', 'response', 'authenticatorAttachment'] }],
  ['webauthn', 'AuthenticatorResponse', { shell: true, slots: ['clientDataJSON'] }],
  ['webauthn', 'AuthenticatorAttestationResponse', { shell: true, platform: 1, slots: ['attestationObject'] }],
  ['webauthn', 'AuthenticatorAssertionResponse', { shell: true, platform: 1, slots: ['authenticatorData', 'signature', 'userHandle'] }],
  ['service-workers', 'Client', {
    slots: ['url', 'frameType', 'id', 'type'],
    shell: true, platform: 5,
    omit: { 'page-lifecycle': 'lifecycleState: the Page Lifecycle API is not implemented (a WICG proposal)' }
  }],
  ['service-workers', 'WindowClient', {
    slots: ['focused'],
    shell: true, platform: 5,
    omitMembers: {
      ancestorOrigins: "the ancestor origins of a client: Location's ancestorOrigins, which it mirrors, is not implemented (Firefox has neither)"
    }
  }],
  ['service-workers', 'Clients', { shell: true }],
  ['service-workers', 'ExtendableEvent', { event: { init: [] } }],
  ['service-workers', 'ExtendableMessageEvent', { event: {} }],
  ['service-workers', 'FetchEvent', { event: { steps: ['handled'], init: ['preloadResponse'] } }],
  ['service-workers', 'InstallEvent', { event: {} }],
  ['web-animations', 'AnimationTimeline', {
    shell: true,
    omitMembers: { play: 'AnimationTimeline.play(): a level-2 shorthand no engine ships (Chrome and Firefox have none)' }
  }],
  ['web-animations', 'DocumentTimeline', { shell: true }],
  ['web-animations', 'AnimationEffect', {
    shell: true,
    omit: {
      'web-animations-2': 'the timing hierarchy (parent, siblings, before / after / replace / remove): group effects, which ' +
        'no engine ships'
    }
  }],
  ['web-animations', 'KeyframeEffect', { made: true, slots: ['target'] }],
  ['web-animations', 'Animation', {
    slots: ['id', 'effect'],
    shell: true,
    omitMembers: { trigger: 'Animation Triggers are not implemented (an unratified draft only Chrome ships)' }
  }],
  ['css-animations-2', 'CSSAnimation', { classOnly: true, slots: ['animationName'] }],
  ['css-transitions-2', 'CSSTransition', { classOnly: true, slots: ['transitionProperty'] }],
  ['html', 'DOMParser', { shell: true }],
  ['html', 'XMLSerializer', { shell: true }],
  ['intersection-observer', 'IntersectionObserver', { shell: true, slots: ['root', 'rootMargin', 'scrollMargin', 'thresholds', 'delay', 'trackVisibility'] }],
  ['intersection-observer', 'IntersectionObserverEntry', { shell: true, slots: ['time', 'rootBounds', 'boundingClientRect', 'intersectionRect', 'isIntersecting', 'isVisible', 'intersectionRatio', 'target'] }],
  ['hr-time', 'Performance', {
    shell: true, platform: 0,
    omit: {
      'event-timing': 'eventCounts, interactionCount: Event Timing is not implemented',
      'performance-measure-memory': 'measureUserAgentSpecificMemory: memory measurement is not implemented'
    }
  }],
  ['performance-timeline', 'PerformanceEntry', { shell: true, platform: 4, slots: ['id', 'name', 'entryType', 'startTime', 'navigationId'] }],
  ['user-timing', 'PerformanceMark', { shell: true, platform: 1, slots: ['detail'] }],
  ['user-timing', 'PerformanceMeasure', { shell: true, platform: 4, slots: ['detail'] }],
  ['server-timing', 'PerformanceServerTiming', { shell: true, platform: 3, slots: ['name', 'duration', 'description'] }],
  ['resource-timing', 'PerformanceResourceTiming', { shell: true, platform: 1 }],
  ['navigation-timing', 'PerformanceNavigationTiming', {
    shell: true, platform: 2,
    omit: { 'prerendering-revamped': 'activationStart: prerendering is not implemented (only Chrome ships it)' }
  }],
  ['paint-timing', 'PerformancePaintTiming', { shell: true, platform: 4, slots: ['paintTime', 'presentationTime'] }],
  ['html', 'VisibilityStateEntry', { shell: true, platform: 4 }],
  ['html', 'NotRestoredReasonDetails', { shell: true, platform: 1, slots: ['reason'] }],
  ['html', 'NotRestoredReasons', { shell: true, platform: 6, slots: ['src', 'id', 'name', 'url', 'reasons', 'children'] }],
  ['navigation-timing', 'PerformanceTimingConfidence', { shell: true, platform: 2, slots: ['randomizedTriggerRate', 'value'] }],
  ['navigation-timing', 'PerformanceTiming', { shell: true, platform: 1 }],
  ['navigation-timing', 'PerformanceNavigation', { shell: true, platform: 1 }],
  ['performance-timeline', 'PerformanceObserver', { shell: true }],
  ['performance-timeline', 'PerformanceObserverEntryList', { shell: true, platform: 1 }],
  ['resize-observer', 'ResizeObserver', { shell: true }],
  ['reporting', 'ReportingObserver', { shell: true }],
  ['resize-observer', 'ResizeObserverEntry', { shell: true, platform: 5, slots: ['target', 'contentRect', 'borderBoxSize', 'contentBoxSize', 'devicePixelContentBoxSize'] }],
  ['resize-observer', 'ResizeObserverSize', { shell: true, platform: 2, slots: ['inlineSize', 'blockSize'] }],
  ['xhr', 'XMLHttpRequestEventTarget', { shell: true }],
  ['xhr', 'XMLHttpRequestUpload', { shell: true }],
  ['xhr', 'XMLHttpRequest', { shell: true, omit: { 'trust-token-api': 'setPrivateToken: Private State Tokens are not implemented (a WICG proposal)' } }],
  ['fetch', 'Request', {
    slots: ['method', 'url', 'headers', 'destination', 'referrer', 'referrerPolicy', 'mode', 'credentials', 'cache', 'redirect', 'integrity', 'keepalive', 'isReloadNavigation', 'isHistoryNavigation', 'signal'],
    shell: true,
    record: true,
    omit: { 'local-network-access': 'targetAddressSpace: Local Network Access is not implemented (a WICG proposal)' }
  }],
  ['fetch', 'Response', { shell: true, record: true, slots: ['type', 'url', 'redirected', 'status', 'ok', 'statusText', 'headers'] }],
  ['encoding', 'TextEncoder', { shell: true }],
  ['encoding', 'TextDecoder', { shell: true, slots: ['fatal', 'ignoreBOM'] }],
  ['encoding', 'TextDecoderStream', { shell: true, slots: ['fatal', 'ignoreBOM'] }],
  ['encoding', 'TextEncoderStream', { shell: true }],
  ['compression', 'CompressionStream', { shell: true }],
  ['compression', 'DecompressionStream', { shell: true }],
  ['FileAPI', 'Blob', { shell: true, slots: ['size', 'type'] }],
  ['FileAPI', 'File', { shell: true, slots: ['name', 'lastModified'] }],
  // (…made natively: a FileList is [Serializable], and V8's serializer takes no Proxy)
  ['FileAPI', 'FileList', { nativeIndexed: true }],
  ['FileAPI', 'FileReader', { shell: true, slots: ['readyState', 'result', 'error'] }],
  ['FileAPI', 'FileReaderSync', { shell: true }],
  ['dom', 'XPathResult', { shell: true, platform: 2, slots: [{ resultType: 'type' }] }],
  ['dom', 'XPathExpression', { shell: true, platform: 1 }],
  ['dom', 'XPathEvaluator', { shell: true }],
  ['dom', 'AbstractRange', { classOnly: true }],
  ['dom-ed', 'NodeRange', { classOnly: true }],
  ['dom', 'StaticRange', { shell: true }],
  ['dom', 'Range', { made: true }],
  ['selection-api', 'Selection', { shell: true, platform: 1 }],
  ['cssom', 'CSSStyleDeclaration', { classOnly: true }],
  ['cssom', 'CSSStyleProperties', { classOnly: true, objectAsAsked: true }],
  ['cssom', 'CSSPageDescriptors', { classOnly: true, descriptors: true }],
  ['css-fonts-5', 'CSSFontFaceDescriptors', { classOnly: true, descriptors: true }],
  ['css-anchor-position', 'CSSPositionTryDescriptors', { classOnly: true, descriptors: true }],
  ['css-typed-om', 'CSSStyleValue', { shell: true, platform: 2, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSUnparsedValue', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSVariableReferenceValue', { shell: true, platform: 2, asAsked: 'typedOM', slots: ['fallback'] }],
  ['css-typed-om', 'CSSKeywordValue', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSNumericValue', { shell: true, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSUnitValue', { shell: true, platform: 2, asAsked: 'typedOM', slots: ['unit'] }],
  ['css-typed-om', 'CSSMathValue', { shell: true, asAsked: 'typedOM', slots: ['operator'] }],
  ['css-typed-om', 'CSSMathSum', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSMathProduct', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSMathNegate', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSMathInvert', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSMathMin', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSMathMax', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSMathClamp', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSNumericArray', { asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSTransformValue', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSTransformComponent', { shell: true, asAsked: 'typedOM' }],
  ['css-typed-om', 'CSSTranslate', { shell: true, platform: 4, asAsked: 'typedOM', slots: ['x', 'y', 'z'] }],
  ['css-typed-om', 'CSSRotate', { shell: true, platform: 5, asAsked: 'typedOM', slots: ['x', 'y', 'z', 'angle'] }],
  ['css-typed-om', 'CSSScale', { shell: true, platform: 4, asAsked: 'typedOM', slots: ['x', 'y', 'z'] }],
  ['css-typed-om', 'CSSSkew', { shell: true, platform: 2, asAsked: 'typedOM', slots: ['ax', 'ay'] }],
  ['css-typed-om', 'CSSSkewX', { shell: true, platform: 1, asAsked: 'typedOM', slots: ['ax'] }],
  ['css-typed-om', 'CSSSkewY', { shell: true, platform: 1, asAsked: 'typedOM', slots: ['ay'] }],
  ['css-typed-om', 'CSSPerspective', { shell: true, platform: 1, asAsked: 'typedOM', slots: ['length'] }],
  ['css-typed-om', 'CSSMatrixComponent', { shell: true, platform: 2, asAsked: 'typedOM', slots: ['matrix'] }],
  ['css-typed-om', 'CSSImageValue', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'StylePropertyMapReadOnly', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['css-typed-om', 'StylePropertyMap', { shell: true, platform: 1, asAsked: 'typedOM' }],
  ['cssom', 'MediaList'],
  ['cssom', 'StyleSheetList'],
  ['cssom', 'CSSRuleList'],
  ['cssom', 'StyleSheet', { shell: true, slots: ['href', 'parentStyleSheet', 'title', 'media'] }],
  ['cssom', 'CSSStyleSheet', { shell: true, platform: 2, slots: ['ownerRule'] }],
  ['cssom', 'CSSRule', { shell: true, platform: 4 }],
  ['cssom', 'CSSGroupingRule', { shell: true, platform: 4 }],
  ['cssom', 'CSSStyleRule', { shell: true, platform: 4 }],
  ['cssom', 'CSSImportRule', { shell: true, platform: 4 }],
  ['cssom', 'CSSPageRule', { shell: true, platform: 4 }],
  ['cssom', 'CSSMarginRule', { shell: true, platform: 4 }],
  ['cssom', 'CSSNamespaceRule', { shell: true, platform: 4 }],
  ['css-conditional', 'CSSConditionRule', { shell: true, platform: 4 }],
  ['css-conditional', 'CSSMediaRule', { shell: true, platform: 4 }],
  ['css-conditional', 'CSSSupportsRule', { shell: true, platform: 4 }],
  ['css-conditional-5', 'CSSContainerRule', { shell: true, platform: 4 }],
  ['css-cascade', 'CSSLayerBlockRule', { shell: true, platform: 4 }],
  ['css-cascade', 'CSSLayerStatementRule', { shell: true, platform: 4 }],
  ['css-cascade-6', 'CSSScopeRule', { shell: true, platform: 4 }],
  ['css-transitions-2', 'CSSStartingStyleRule', { shell: true, platform: 4 }],
  ['css-fonts-5', 'CSSFontFaceRule', { shell: true, platform: 4 }],
  ['css-fonts', 'CSSFontFeatureValuesRule', { shell: true, platform: 4 }],
  ['css-fonts', 'CSSFontFeatureValuesMap', { shell: true, platform: 2 }],
  ['css-fonts', 'CSSFontPaletteValuesRule', { shell: true, platform: 4 }],
  ['css-animations', 'CSSKeyframeRule', { shell: true, platform: 4 }],
  ['css-animations', 'CSSKeyframesRule', { shell: true, platform: 4 }],
  ['css-counter-styles', 'CSSCounterStyleRule', { shell: true, platform: 4, descriptors: true }],
  ['css-properties-values-api', 'CSSPropertyRule', { shell: true, platform: 4 }],
  ['css-nesting', 'CSSNestedDeclarations', { shell: true, platform: 4 }],
  ['css-anchor-position', 'CSSPositionTryRule', { shell: true, platform: 4 }],
  ['css-view-transitions', 'CSSViewTransitionRule', { shell: true, platform: 4 }],
  ['css-view-transitions', 'ViewTransition', {
    shell: true, platform: 2, slots: ['updateCallbackDone', 'ready', 'finished', 'types'],
    omitMembers: {
      transitionRoot: 'element-scoped transitions, which Chrome alone has',
      waitUntil: "Chrome's alone"
    }
  }],
  ['css-view-transitions', 'ViewTransitionTypeSet', { shell: true, platform: 2 }],
  ['dom', 'MutationObserver', { shell: true }],
  ['cssom-view', 'MediaQueryList', { shell: true, platform: 1, slots: ['media'] }],
  ['geolocation', 'Geolocation'],
  ['geolocation', 'GeolocationPosition', { slots: ['coords', 'timestamp'] }],
  ['geolocation', 'GeolocationCoordinates'],
  ['geolocation', 'GeolocationPositionError', { slots: ['code'] }],
  ['permissions', 'Permissions', {
    omit: {
      'permissions-request': 'request: Requesting Permissions is a WICG proposal (headless Chrome exposes none)',
      'permissions-revoke': 'revoke: Relinquishing Permissions is a WICG proposal (headless Chrome exposes none)'
    }
  }],
  ['permissions', 'PermissionStatus', { shell: true, platform: 3, slots: ['state', 'name'] }],
  ['cssom-view', 'CaretPosition', { shell: true, platform: 2, slots: ['offsetNode', 'offset'] }],
  ['cssom-view', 'Screen', {
    shell: true, platform: 0, slots: ['orientation'],
    omit: { 'window-management': 'isExtended / onchange: the Window Management API is not implemented (Firefox has none)' }
  }],
  ['cssom-view', 'VisualViewport', { shell: true }],
  ['dom', 'MutationRecord', { shell: true, slots: ['type', 'target', 'previousSibling', 'nextSibling', 'attributeName', 'attributeNamespace', 'oldValue'] }],
  ['dom', 'AbortController', { shell: true, slots: ['signal'] }],
  ['dom', 'AbortSignal', { shell: true, platform: 1 }],
  ['dom', 'ShadowRoot', { classOnly: true }],
  ['html', 'WorkerGlobalScope', {
    classOnly: true,
    omit: {
      fetch: 'fetch: the Fetch polyfill converts its own arguments',
      'scheduling-apis': 'scheduler: the Prioritized Task Scheduling API is not implemented'
    }
  }],
  ['html', 'DedicatedWorkerGlobalScope', { classOnly: true, omit: { 'webrtc-encoded-transform': 'onrtctransform: WebRTC encoded transforms are not implemented' } }],
  ['html', 'SharedWorkerGlobalScope', { classOnly: true }],
  ['html', 'Navigator', {
    shell: true, platform: 0,
    omit: {
      attribution: 'attribution: the Attribution Reporting API is not implemented',
      'audio-session': 'audioSession: the Audio Session API is not implemented',
      'autoplay-detection': 'getAutoplayPolicy: autoplay detection is not implemented',
      NavigatorBadge: 'setAppBadge / clearAppBadge: the Badging API is not implemented',
      'battery-status': 'getBattery: the Battery Status API is not implemented',
      'contact-picker': 'contacts: the Contact Picker API is not implemented',
      NavigatorCrossOriginStorage: 'crossOriginStorage: Cross-Origin Storage is not implemented (a WICG proposal)',
      'cpu-performance': 'cpuPerformance: the CPU Performance API is not implemented (a WICG proposal)',
      'device-posture': 'devicePosture: not implemented',
      'encrypted-media': 'requestMediaKeySystemAccess: Encrypted Media Extensions are not implemented',
      'fenced-frame': 'deprecatedReplaceInURN / adAuctionComponents: fenced frames are not implemented',
      'get-installed-related-apps': 'getInstalledRelatedApps: not implemented',
      'handwriting-recognition': 'createHandwritingRecognizer: not implemented',
      'ink-enhancement': 'ink: not implemented',
      'install-element': 'install: Web Install is not implemented (a WICG proposal)',
      'is-input-pending': 'scheduling: not implemented',
      'keyboard-lock': 'keyboard: the Keyboard Lock API is not implemented',
      'login-status': 'login: not implemented',
      'managed-configuration': 'managed: not implemented',
      'mediaqueries-5': 'preferences: not implemented',
      mediasession: 'mediaSession: the Media Session API is not implemented',
      'presentation-api': 'presentation: the Presentation API is not implemented',
      'screen-wake-lock': 'wakeLock: the Screen Wake Lock API is not implemented',
      serial: 'serial: Web Serial is not implemented',
      NavigatorStorageBuckets: 'storageBuckets: not implemented',
      NavigatorUA: 'userAgentData: User-Agent Client Hints are not implemented',
      'virtual-keyboard': 'virtualKeyboard: not implemented',
      bluetooth: 'bluetooth: Web Bluetooth is not implemented',
      NavigatorAutomationInformation: 'webdriver: no WebDriver drives the page',
      NavigatorGPU: 'gpu: WebGPU is not implemented',
      hid: 'hid: WebHID is not implemented',
      webmidi: 'requestMIDIAccess: Web MIDI is not implemented',
      NavigatorML: 'ml: WebNN is not implemented',
      'web-share': 'share / canShare: Web Share is not implemented',
      usb: 'usb: WebUSB is not implemented',
      webxr: 'xr: WebXR is not implemented',
      'window-controls-overlay': 'windowControlsOverlay: not implemented'
    },
    omitMembers: {
      oscpu: "NavigatorID's Gecko compatibility mode: the navigator answers in Chrome's (HTML §8.9.1.1)",
      taintEnabled: "NavigatorID's Gecko compatibility mode: the navigator answers in Chrome's (HTML §8.9.1.1)"
    }
  }],
  ['service-workers', 'ServiceWorkerGlobalScope', {
    classOnly: true,
    omit: {
      'background-fetch': 'onbackgroundfetch*: Background Fetch is not implemented',
      'background-sync': 'onsync: Background Sync is not implemented',
      'content-index': 'oncontentdelete: the Content Index API is not implemented',
      cookiestore: 'cookieStore / oncookiechange: the Cookie Store API is not implemented',
      notifications: 'onnotification*: notifications are not implemented',
      'periodic-background-sync': 'onperiodicsync: Periodic Background Sync is not implemented',
      'push-api': 'onpush*: the Push API is not implemented',
      'web-based-payment-handler': 'oncanmakepayment / onpaymentrequest: payment handlers are not implemented'
    }
  }],
  ['html', 'WorkerNavigator', {
    shell: true,
    omit: {
      NavigatorBadge: 'setAppBadge / clearAppBadge: the Badging API is not implemented',
      NavigatorCrossOriginStorage: 'crossOriginStorage: Cross-Origin Storage is not implemented (a WICG proposal)',
      serial: 'serial: Web Serial is not implemented',
      NavigatorStorageBuckets: 'storageBuckets: not implemented',
      NavigatorUA: 'userAgentData: User-Agent Client Hints are not implemented',
      NavigatorGPU: 'gpu: WebGPU is not implemented',
      hid: 'hid: WebHID is not implemented',
      NavigatorML: 'ml: WebNN is not implemented',
      usb: 'usb: WebUSB is not implemented'
    }
  }],
  ['html', 'WorkerLocation', { shell: true }]
];

// …and from reflect.js, the [Reflect…] attributes' steps.
const REFLECTION = [
  'reflectString', 'reflectNullableString', 'setReflectedString', 'reflectBoolean', 'setReflectedBoolean', 'reflectURL',
  'reflectEnum', 'reflectNullableEnum', 'reflectNumber', 'setReflectedNumber', 'LONG', 'LONG_NON_NEGATIVE', 'UNSIGNED',
  'UNSIGNED_POSITIVE', 'UNSIGNED_RANGE', 'DOUBLE', 'DOUBLE_POSITIVE', 'UNSIGNED_POSITIVE_FALLBACK'
];
// What the generated code imports from the runtime (webidl.js).
const RUNTIME = [
  'PLATFORM', 'createObject', 'rootInterface', 'checkPlatformSteps', 'Dictionary', 'EMPTY_DICTIONARY', 'freeze', 'frozenCopy', 'rejectedPromise', 'promiseResolvedWith', 'brandKey', 'makeSlots', 'stampSlots', 'slotsOf', 'thisOf', 'thisIs', 'required', 'constructedBy', 'registerInterface', 'interfaceCheck', 'accessibleCheck',
  'isBufferOf', 'toBuffer', 'checkBuffer', 'toDOMString', 'toUSVString', 'toByteString', 'toEnum', 'enumValue', 'toBoolean', 'toUnsignedShort', 'toUnsignedLong', 'toShort', 'toLong', 'toUnsignedLongLong', 'toLongLong', 'toEnforcedInteger', 'toClampedInteger', 'toDouble', 'toFloat', 'toUnrestrictedFloat',
  'toUnrestrictedDouble', 'toSequence', 'toRecord', 'isIterable', 'isObject', 'isCallable', 'toObject', 'toInterface', 'toCallbackInterface', 'toCallbackFunction', 'restOf', 'callUserObjectOperation', 'legacyCallbackInterfaceObject',
  'NO_ARGUMENTS', 'pageList', 'listAt', 'defineConstants', 'defineLegacyFactoryFunction', 'legacyPlatformObject', 'namedPropertiesObject', 'observableArray', 'observableArrayOf', 'replaceObservableArray', 'requireSteps', 'nativeIndexedObject', 'defineValueIterator', 'defineIndexedIterator', 'definePairIterator', 'makeIterableSlots', 'defineClassString', 'enumerable', 'installMembers', 'enumerableMembers',
  'defineLength', 'defineName', 'defineUnscopables', 'unforgeableMembers', 'putForward', 'defaultJSONOf', 'defineSetlike', 'defineMaplike',
  'ceEnter', 'ceLeave', 'exposeInterface', 'exposeNamespace', 'makeNamespace'
];

const all = await parseAll();
// The specs whose IDL is not loaded at all — an unratified proposal that redefines what a standard defines (an enum's
// values, not only partials an `omit` could leave out), whose members no implementation here answers; each with why.
const UNADOPTED_SPECS = {
  'webcrypto-modern-algos': '[WICG] Modern Algorithms in the Web Cryptography API: a WICG proposal — its KeyFormat ' +
    'enum redefines the standard one, its encapsulate / decapsulate / getPublicKey members are unimplemented'
};
// (…one @webref/idl no longer has — renamed, merged, adopted — is an error: the entry is re-checked)
for (const spec of Object.keys(UNADOPTED_SPECS)) {
  if (!(spec in all)) throw new Error(`${spec}: @webref/idl has no such spec now — re-check it in UNADOPTED_SPECS`);
  delete all[spec];
}
// …and what such a file carries of the standard it extends — definitions @webref/idl moved there, out of the standard's
// own — the standard's text, word for word, with where it is.
const STANDARD_TEXT_MOVED = {
  // https://w3c.github.io/webcrypto/#dfn-KeyFormat, https://w3c.github.io/webcrypto/#dfn-KeyUsage
  // (…and what Chrome 159 and Firefox 162 both know of the proposal's beside the standard's own: three formats — webcrypto.rs
  // `key_format`, `raw-seed` one of no standard algorithm, a NotSupportedError — and the usages of a key encapsulation, so that
  // a key of a standard algorithm asked for one is a SyntaxError, not a TypeError)
  'webcrypto-standard': `
    enum KeyFormat { "raw", "spki", "pkcs8", "jwk", "raw-secret", "raw-public", "raw-seed" };
    enum KeyUsage { "encrypt", "decrypt", "sign", "verify", "deriveKey", "deriveBits", "wrapKey", "unwrapKey",
                    "encapsulateKey", "encapsulateBits", "decapsulateKey", "decapsulateBits" };`
};
// (…a definition @webref/idl gives again, in any spec, is an error: the entry goes)
for (const [spec, text] of Object.entries(STANDARD_TEXT_MOVED)) {
  const moved = parseIdl(text);
  for (const d of moved) {
    if (Object.values(all).some((defs) => defs.some((o) => o.name === d.name && !o.partial))) {
      throw new Error(`${d.name}: @webref/idl defines it again — remove it from STANDARD_TEXT_MOVED`);
    }
  }
  all[spec] = moved;
}
// What an editor's draft says that @webref/idl's snapshot of it does not yet — each its draft's IDL, word for word, with
// the draft it is from; one a later @webref/idl has too is an error (below), and the entry goes.
const EDITORS_DRAFT_ADDITIONS = {
  // https://drafts.csswg.org/css-font-loading-3/#fontface-interface (and the WPT's fontface-size-adjust-descriptor)
  'css-font-loading-ed': `
    partial dictionary FontFaceDescriptors { CSSOMString width; CSSOMString sizeAdjust = "100%"; };
    partial interface FontFace {
      attribute CSSOMString width;
      attribute CSSOMString variant;
      attribute CSSOMString sizeAdjust;
    };`,
  // https://drafts.csswg.org/web-animations-2/#the-animation-interface
  'web-animations-2-ed': `
    partial interface Animation {
      attribute (TimelineRangeOffset or CSSNumericValue or CSSKeywordValue or DOMString) rangeStart;
      attribute (TimelineRangeOffset or CSSNumericValue or CSSKeywordValue or DOMString) rangeEnd;
    };`,
  // https://html.spec.whatwg.org/multipage/scripting.html#htmlscriptelement: over HTMLElement's and Node's
  'html-script-ed': `
    partial interface HTMLScriptElement {
      [CEReactions] attribute (TrustedScript or [LegacyNullToEmptyString] DOMString) innerText;
      [CEReactions] attribute (TrustedScript or DOMString)? textContent;
    };`,
  // https://svgwg.org/svg2-draft/embedded.html#InterfaceSVGImageElement and
  // https://svgwg.org/svg2-draft/interact.html#InterfaceSVGScriptElement
  'svg-referrer-policy-ed': `
    partial interface SVGImageElement { attribute DOMString referrerPolicy; };
    partial interface SVGScriptElement { attribute DOMString referrerPolicy; };`,
  // https://html.spec.whatwg.org/multipage/dynamic-markup-insertion.html#dom-parsing-and-serialization: a member of Element's is
  // ShadowRoot's too
  'html-insertion-ed': ['Element', 'ShadowRoot'].map((target) => `
    partial interface ${target} {
      [CEReactions] undefined appendHTML(DOMString html, optional SetHTMLOptions options = {});
      [CEReactions] undefined prependHTML(DOMString html, optional SetHTMLOptions options = {});
      [CEReactions, NewObject] WritableStream streamHTML(optional SetHTMLOptions options = {});
      [NewObject] WritableStream streamAppendHTML(optional SetHTMLOptions options = {});
      [NewObject] WritableStream streamPrependHTML(optional SetHTMLOptions options = {});
      [CEReactions] undefined appendHTMLUnsafe((TrustedHTML or DOMString) html, optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
      [CEReactions] undefined prependHTMLUnsafe((TrustedHTML or DOMString) html, optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
      [CEReactions, NewObject] WritableStream streamHTMLUnsafe(optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
      [NewObject] WritableStream streamAppendHTMLUnsafe(optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
      [NewObject] WritableStream streamPrependHTMLUnsafe(optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
    };`).join('') + `
    partial interface mixin NonDocumentTypeChildNode {
      [CEReactions] undefined beforeHTML(DOMString html, optional SetHTMLOptions options = {});
      [CEReactions] undefined afterHTML(DOMString html, optional SetHTMLOptions options = {});
      [CEReactions] undefined replaceWithHTML(DOMString html, optional SetHTMLOptions options = {});
      [NewObject] WritableStream streamBeforeHTML(optional SetHTMLOptions options = {});
      [NewObject] WritableStream streamAfterHTML(optional SetHTMLOptions options = {});
      [CEReactions, NewObject] WritableStream streamReplaceWithHTML(optional SetHTMLOptions options = {});
      [CEReactions] undefined beforeHTMLUnsafe((TrustedHTML or DOMString) html, optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
      [CEReactions] undefined afterHTMLUnsafe((TrustedHTML or DOMString) html, optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
      [CEReactions] undefined replaceWithHTMLUnsafe((TrustedHTML or DOMString) html, optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
      [NewObject] WritableStream streamBeforeHTMLUnsafe(optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
      [NewObject] WritableStream streamAfterHTMLUnsafe(optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
      [CEReactions, NewObject] WritableStream streamReplaceWithHTMLUnsafe(optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
    };`,
  // https://w3c.github.io/trusted-types/dist/spec/#trusted-html-parser-options
  'trusted-types-ed': `
    [Exposed=Window] interface TrustedHTMLParserOptions {};
    partial interface TrustedTypePolicy {
      [Exposed=Window] TrustedHTMLParserOptions createParserOptions(optional SetHTMLUnsafeOptions options = {}, any... arguments);
    };
    partial dictionary TrustedTypePolicyOptions { CreateParserOptionsCallback createParserOptions; };
    callback CreateParserOptionsCallback = SetHTMLUnsafeOptions? (SetHTMLUnsafeOptions options, any... arguments);`
};
for (const [spec, text] of Object.entries(EDITORS_DRAFT_ADDITIONS)) all[spec] = parseIdl(text);
// …and the members no spec has that Chrome and pages built on it call (Blink's IDL; Firefox has
// `scrollIntoViewIfNeeded` too): a box scrolled into view where it is not (CSSOM View's `scrollIntoView` centred, or at
// the nearest edge), and a shadow root's own hit test and selection, as a document has them.
all['chrome-legacy'] = parseIdl(`
  partial interface Element { undefined scrollIntoViewIfNeeded(optional boolean centerIfNeeded = true); };
  partial interface ShadowRoot {
    Element? elementFromPoint(double x, double y);
    sequence<Element> elementsFromPoint(double x, double y);
    Selection? getSelection();
  };`);
// …and an interface HTML §3.1.1 has as another name of Document's alone ("for historical reasons", in prose), which Chrome
// and Firefox make one of its own: an HTML document's; the range at a point, which CSSOM View made
// `caretPositionFromPoint()` of and both have beside it; and what SVG's specs left out of their IDL as they gave an element
// an attribute, or a value of one: a `<textPath>`'s `side`, which both engines reflect, and the number of a
// `<feComposite>`'s `lighter`, which Firefox and the WPT have; a `<filter>`'s `href`, and the `hreflang` and `type` SVG 2 no longer
// gives an `<a>`, which both engines do; and the
// handler of the event css-contain-2 fires at an `auto` element, which both have where the others are. And SVG
// 1.1's point, rectangle and matrix, which the Geometry Interfaces make other names of DOMPoint, DOMRect and DOMMatrix
// ([LegacyWindowAlias]) and both engines keep as interfaces of their own: their numbers `float`s, but a matrix's, whose are
// DOMMatrix's `double`s (Chrome; Firefox's `float`s), and a matrix taken as SVG 2's methods take one (Firefox; an SVGMatrix
// alone in Chrome).
const SVG_INTERFACES_OF_THEIR_OWN = { DOMPoint: 'SVGPoint', DOMRect: 'SVGRect', DOMMatrix: 'SVGMatrix' };
all.engines = parseIdl(`
  [Exposed=Window] interface HTMLDocument : Document {};
  partial interface mixin GlobalEventHandlers { attribute EventHandler oncontentvisibilityautostatechange; };
  partial interface Document { [NewObject] Range? caretRangeFromPoint(optional long x = 0, optional long y = 0); };
  partial interface SVGTextPathElement {
    const unsigned short TEXTPATH_SIDETYPE_UNKNOWN = 0;
    const unsigned short TEXTPATH_SIDETYPE_LEFT = 1;
    const unsigned short TEXTPATH_SIDETYPE_RIGHT = 2;
    [SameObject] readonly attribute SVGAnimatedEnumeration side;
  };
  SVGFilterElement includes SVGURIReference;
  partial interface SVGAElement {
    [Reflect] attribute DOMString hreflang;
    [Reflect] attribute DOMString type;
  };
  [Exposed=Window] interface SVGPoint {
    attribute float x;
    attribute float y;
    [NewObject] SVGPoint matrixTransform(optional DOMMatrix2DInit matrix = {});
  };
  [Exposed=Window] interface SVGRect {
    attribute float x;
    attribute float y;
    attribute float width;
    attribute float height;
  };
  [Exposed=Window] interface SVGMatrix {
    attribute double a;
    attribute double b;
    attribute double c;
    attribute double d;
    attribute double e;
    attribute double f;
    [NewObject] SVGMatrix multiply(optional DOMMatrix2DInit secondMatrix = {});
    [NewObject] SVGMatrix inverse();
    [NewObject] SVGMatrix translate(float x, float y);
    [NewObject] SVGMatrix scale(float scaleFactor);
    [NewObject] SVGMatrix scaleNonUniform(float scaleFactorX, float scaleFactorY);
    [NewObject] SVGMatrix rotate(float angle);
    [NewObject] SVGMatrix rotateFromVector(float x, float y);
    [NewObject] SVGMatrix flipX();
    [NewObject] SVGMatrix flipY();
    [NewObject] SVGMatrix skewX(float angle);
    [NewObject] SVGMatrix skewY(float angle);
  };
  partial interface SVGFECompositeElement { const unsigned short SVG_FECOMPOSITE_OPERATOR_LIGHTER = 7; };`);
// …and what a draft redefines of another spec's, which @webref/idl still gives as that spec has it — each its draft's IDL,
// word for word, with the draft it is from — or both engines have otherwise than the spec; each member takes the other's
// place. One @webref/idl has come to agree with is an error (below), and the entry goes.
const REDEFINITIONS = {
  // https://dom.spec.whatwg.org/#interface-noderange: an AbstractRange has its offsets, a NodeRange its containers too
  'dom-ed': `
    [Exposed=Window] interface AbstractRange {
      readonly attribute unsigned long startOffset;
      readonly attribute unsigned long endOffset;
      readonly attribute boolean collapsed;
    };
    [Exposed=Window] interface NodeRange : AbstractRange {
      readonly attribute Node startContainer;
      readonly attribute Node endContainer;
    };`,
  // https://drafts.csswg.org/cssom-view/#extensions-to-the-mouseevent-interface: of Pointer Events' `long`s, as Chrome and
  // Firefox convert them (a non-finite one a TypeError; what the attributes then answer: events.js `MouseEvent`)
  'cssom-view-ed': `
    partial dictionary MouseEventInit {
      double screenX = 0.0;
      double screenY = 0.0;
      double clientX = 0.0;
      double clientY = 0.0;
    };`,
  // Chrome and Firefox require `inherits`, which the draft came to default to true
  'css-properties-values-api-engines': `
    partial dictionary PropertyDefinition { required boolean inherits; };`,
  // https://html.spec.whatwg.org/multipage/scripting.html#htmlscriptelement
  'html-script-ed': `
    partial interface HTMLScriptElement {
      [CEReactions] attribute (TrustedScriptURL or USVString) src;
      [CEReactions] attribute (TrustedScript or DOMString) text;
    };`,
  // https://html.spec.whatwg.org/multipage/dynamic-markup-insertion.html#dom-parsing-and-serialization
  'html-insertion-ed': ['Element', 'ShadowRoot'].map((target) => `
    partial interface ${target} {
      [CEReactions] undefined setHTMLUnsafe((TrustedHTML or DOMString) html, optional (SetHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
    };`).join('') + `
    partial dictionary SetHTMLUnsafeOptions { (Sanitizer or SanitizerConfig or SanitizerPresets) sanitizer; };
    partial dictionary ParseHTMLUnsafeOptions { (Sanitizer or SanitizerConfig or SanitizerPresets) sanitizer; };
    partial interface Document {
      static Document parseHTMLUnsafe((TrustedHTML or DOMString) html, optional (ParseHTMLUnsafeOptions or TrustedHTMLParserOptions) options = {});
    };`,
  // (…a list's `auto` written as a string, which the draft's IDL leaves out and Chrome and Firefox take)
  'scroll-animations-engines': `
    partial dictionary ViewTimelineOptions {
      (DOMString or sequence<(CSSNumericValue or CSSKeywordish)>) inset = "auto";
    };`,
  // (…"There used to be a "none" enum value. It was renamed to "from-image"." Chrome and Firefox take both)
  'image-bitmap-engines': `
    enum ImageOrientation { "from-image", "flipY", "none" };`,
  // (…what `insertHTML` inserts a TrustedHTML too in Chrome and Firefox, which HTML's IDL has not come to say)
  'exec-command-engines': `
    partial interface Document {
      [CEReactions] boolean execCommand(DOMString commandId, optional boolean showUI = false, optional (TrustedHTML or DOMString) value = "");
    };`
};
// …and the members a draft has renamed since, by interface, which a later @webref/idl that has too is an error.
const RENAMED_MEMBERS = {
  // https://w3c.github.io/resource-timing/#sec-performanceresourcetiming
  PerformanceResourceTiming: { workerMatchedRouterSource: 'workerMatchedSourceType', workerFinalRouterSource: 'workerFinalSourceType' }
};
// (…and what such an interface comes between: the one a later one inherits from now)
const REDEFINED_PARENTS = { StaticRange: 'NodeRange', Range: 'NodeRange' };
// Every interface, callback interface, mixin and dictionary of every spec, by name: what an interface type, an
// `includes` or a dictionary type names. And what adds to one beside its definition — a mixin it includes, a partial
// of it — by the name of the mixin, or the spec of the partial.
const definitions = new Map(), mixins = new Map(), dictionaries = new Map(), typedefs = new Map(), enums = new Map();
const additions = new Map();
const add = (to, addition) => additions.set(to, [...(additions.get(to) || []), addition]);
for (const [spec, defs] of Object.entries(all)) {
  for (const d of defs) {
    if ((d.type === 'interface' || d.type === 'callback interface' || d.type === 'callback' || d.type === 'namespace') && !d.partial) definitions.set(d.name, d);
    if (d.type === 'interface mixin' && !d.partial) mixins.set(d.name, d);
    if (d.type === 'dictionary' && !d.partial) dictionaries.set(d.name, d);
    if (d.type === 'typedef') typedefs.set(d.name, d.idlType);
    if (d.type === 'enum') enums.set(d.name, d.values.map((v) => v.value));
    if (d.type === 'includes') add(d.target, { mixin: d.includes });
    if ((d.type === 'interface' || d.type === 'interface mixin' || d.type === 'dictionary' || d.type === 'namespace') && d.partial) add(d.name, { partial: spec, def: d });
  }
}
// (…an editor's-draft addition @webref/idl has caught up with is an error: the entry goes)
for (const spec of Object.keys(EDITORS_DRAFT_ADDITIONS)) {
  for (const d of all[spec]) {
    if (!d.partial) {
      if (Object.entries(all).some(([other, defs]) => other !== spec && defs.some((o) => o.name === d.name && !o.partial))) {
        throw new Error(`${d.name}: @webref/idl has it now — remove it from EDITORS_DRAFT_ADDITIONS`);
      }
      continue;
    }
    const others = [definitions.get(d.name) || dictionaries.get(d.name), ...(additions.get(d.name) || []).filter((a) => a.partial && a.partial !== spec).map((a) => a.def)];
    for (const m of d.members) {
      if (others.some((o) => o && o.members.some((x) => x.name === m.name))) {
        throw new Error(`${d.name}.${m.name}: @webref/idl has it now — remove it from EDITORS_DRAFT_ADDITIONS`);
      }
    }
  }
}

for (const [spec, text] of Object.entries(REDEFINITIONS)) {
  for (const d of parseIdl(text)) {
    if (d.type === 'enum') {
      const values = d.values.map((v) => v.value);
      if (values.join() === enums.get(d.name).join()) throw new Error(`${d.name}: nothing for ${spec} to redefine now — remove it from REDEFINITIONS`);
      enums.set(d.name, values);
      continue;
    }
    // (…an interface given whole: a new one, or in the place of the one of its name)
    if (d.type === 'interface' && !d.partial) {
      const names = (o) => [o.inheritance, ...o.members.map((m) => m.name)].join();
      const stale = definitions.get(d.name);
      if (stale && names(stale) === names(d)) throw new Error(`${d.name}: nothing for ${spec} to redefine now — remove it from REDEFINITIONS`);
      if (stale) Object.defineProperties(stale, { members: { value: d.members }, inheritance: { value: d.inheritance } });
      else {
        definitions.set(d.name, d);
        all[spec] = [...(all[spec] ?? []), d];
      }
      continue;
    }
    const defined = [dictionaries.get(d.name) ?? definitions.get(d.name), ...(additions.get(d.name) || []).filter((a) => a.partial).map((a) => a.def)];
    for (const m of d.members) {
      const { members } = defined.find((o) => o.members.some((x) => x.name === m.name)) ?? defined[0];
      const at = members.findIndex((o) => o.name === m.name);
      const types = (o) => [o, ...(o.arguments ?? [])].map((t) => typeName(t.idlType)).join();
      const same = (o) => types(o) === types(m) && o.required === m.required && JSON.stringify(o.default) === JSON.stringify(m.default);
      if (at === -1 || same(members[at])) throw new Error(`${d.name}.${m.name}: nothing for ${spec} to redefine now — remove it from REDEFINITIONS`);
      members[at] = m;
    }
  }
}

for (const [name, renamed] of Object.entries(RENAMED_MEMBERS)) {
  const defined = [definitions.get(name), ...(additions.get(name) || []).filter((a) => a.partial).map((a) => a.def)];
  for (const [from, to] of Object.entries(renamed)) {
    const member = defined.flatMap((d) => d.members).find((m) => m.name === from);
    if (!member) throw new Error(`${name}.${from}: @webref/idl has it no more — remove it from RENAMED_MEMBERS`);
    Object.defineProperty(member, 'name', { value: to });
  }
}

for (const [name, parent] of Object.entries(REDEFINED_PARENTS)) {
  const def = definitions.get(name);
  if (def.inheritance === parent) throw new Error(`${name}: it inherits from ${parent} now — remove it from REDEFINED_PARENTS`);
  Object.defineProperty(def, 'inheritance', { value: parent });
}

// The extended attributes a binding here makes what IDL says of, by where they stand; any other is an error.
// [CEReactions]: the custom element reactions its steps enqueue run as it returns — an element queue pushed as it
// begins and popped as it returns (`withCEReactions`: webidl.js `ceEnter` / `ceLeave`). [Reflect]: the implementation reflects
// the content attribute. [SameObject] / [NewObject]: what the implementation returns. [Exposed]: the global the
// interface object is put on — and, of a member, whether its interface's has it at all (membersOf). [SecureContext]: listed
// (`SECURE_CONTEXT_INTERFACES`, `SECURE_CONTEXT_MEMBERS`), which a realm that is no secure context takes away: secure-context.js.
// The rest the generator makes as Web IDL says.
const HANDLED = {
  // ([Serializable] / [Transferable]: the structured clone's to honour — platform-globals.js `cloneInto` — no member's;
  // [LegacyWindowAlias]: the Window's other names for the interface object, its implementation's to put there;
  // [LegacyOverrideBuiltIns] / [LegacyUnenumerableNamedProperties]: how a legacy platform object's names are seen —
  // `legacyKind`; [LegacyFactoryFunction]: `Audio` / `Image` / `Option`, defined with the interface object —
  // `legacyFactories`)
  interface: [
    'Exposed', 'SecureContext', 'Global', 'LegacyUnenumerableNamedProperties', 'Serializable', 'Transferable', 'LegacyWindowAlias',
    'LegacyOverrideBuiltIns', 'LegacyFactoryFunction'
  ],
  member: [
    'SameObject', 'NewObject', 'CEReactions', 'Unscopable', 'PutForwards', 'Reflect', 'SecureContext', 'LegacyLenientSetter',
    'LegacyUnforgeable', 'LegacyLenientThis', 'Replaceable', 'HTMLConstructor', 'ReflectSetter', 'ReflectURL', 'ReflectNonNegative',
    'ReflectRange', 'ReflectDefault', 'ReflectPositive', 'ReflectPositiveWithFallback', 'Exposed', 'Default'
  ],
  type: ['LegacyNullToEmptyString', 'EnforceRange', 'Clamp', 'AllowShared', 'AllowResizable']
};
// The globals a definition or member is [Exposed] in — a worker's three where it names Worker — or null where it names
// none (a member then exposed wherever its interface is).
const WORKER_GLOBALS = ['DedicatedWorker', 'SharedWorker', 'ServiceWorker'];
function exposureOf(d) {
  const e = (d.extAttrs || []).find((x) => x.name === 'Exposed');
  if (!e) return null;
  const names = e.rhs.type === '*' ? ['*'] : e.rhs.type === 'identifier' ? [e.rhs.value] : e.rhs.value.map((v) => v.value);
  const set = new Set(names.flatMap((n) => (n === 'Worker' ? WORKER_GLOBALS : n === '*' ? ['Window', ...WORKER_GLOBALS] : [n])));
  return set;
}
function checkExtAttrs(extAttrs, where, label) {
  for (const e of extAttrs || []) {
    if (!HANDLED[where].includes(e.name)) throw new Error(`${label}: no binding makes [${e.name}] yet`);
  }
}

// [Reflect…] (HTML §2.6.1): an attribute that reflects a content attribute — named by its value, else its own name
// lowercased — whose getter and setter steps the generated binding takes itself, from reflect.js: a DOMString's (or a
// USVString's), a [ReflectURL] one's, an enumerated one's (its keywords and defaults REFLECT_ENUMS's, the HTML prose
// that defines them being no IDL), a boolean's and a number's — by its type and [ReflectNonNegative] / [ReflectPositive]
// / [ReflectPositiveWithFallback] / [ReflectRange] / [ReflectDefault]. [ReflectSetter]: its setter alone, its getter
// the implementation's. A type no rule here covers (a DOMTokenList, an element reference, an SVGAnimated*) is the
// implementation's both ways. The getter and setter as `{ get, set }` — expressions of `self` (and `v`, converted) —
// or null.
// (…a number whose kind the HTML prose gives and its IDL does not — input.size, "limited to only positive numbers" with
// a default of 20, an IDL [Reflect] alone: the table's entry is its kind and default)
const REFLECT_NUMBERS = {
  'HTMLInputElement.size': { kind: 'UNSIGNED_POSITIVE', fallback: 20 }
};
// (…an enumerated one the HTML prose makes reflect, limited to only known values, its IDL saying no [Reflect] — the
// table's entry makes it one)
// (…a referrer policy attribute's keywords: Referrer Policy §8.1's, the empty string the no-referrer-given state's)
const REFERRER_POLICIES = [
  '', 'no-referrer', 'no-referrer-when-downgrade', 'same-origin', 'origin', 'strict-origin', 'origin-when-cross-origin',
  'strict-origin-when-cross-origin', 'unsafe-url'
];
// (…a CORS settings attribute's: anonymous — its empty value too — and use-credentials, a missing one none, an invalid
// one anonymous)
const CORS_SETTINGS = { keywords: ['anonymous', 'use-credentials'], aliases: { '': 'anonymous' }, invalid: 'anonymous' };
// (…a fetch priority attribute's: high, low and auto, auto its missing and invalid value default)
const FETCH_PRIORITY = { keywords: ['high', 'low', 'auto'], missing: 'auto', invalid: 'auto' };
// (…a lazy loading attribute's: lazy and eager, eager its missing and invalid value default)
const LAZY_LOADING = { keywords: ['lazy', 'eager'], missing: 'eager', invalid: 'eager' };
// (…a form's encoding type override's: the three enctypes, '' where it is missing, urlencoded where invalid)
const FORM_ENCTYPE = {
  keywords: ['application/x-www-form-urlencoded', 'multipart/form-data', 'text/plain'],
  missing: '', invalid: 'application/x-www-form-urlencoded'
};
// (…a popover invoker's action: toggle, show and hide, toggle its missing and invalid value default)
const POPOVER_TARGET_ACTION = { keywords: ['toggle', 'show', 'hide'], missing: 'toggle', invalid: 'toggle' };
const REFLECT_ENUMS = {
  'HTMLElement.dir': { keywords: ['ltr', 'rtl', 'auto'] },
  'HTMLElement.popover': { keywords: ['auto', 'manual', 'hint'], aliases: { '': 'auto' }, invalid: 'manual' },
  'HTMLElement.enterKeyHint': { keywords: ['enter', 'done', 'go', 'next', 'previous', 'search', 'send'] },
  'HTMLElement.inputMode': { keywords: ['none', 'text', 'tel', 'url', 'email', 'numeric', 'decimal', 'search'] },
  'HTMLElement.virtualKeyboardPolicy': { keywords: ['auto', 'manual'] },
  'HTMLTableCellElement.scope': { keywords: ['row', 'col', 'rowgroup', 'colgroup'] },
  'HTMLAnchorElement.referrerPolicy': { keywords: REFERRER_POLICIES },
  'HTMLAreaElement.referrerPolicy': { keywords: REFERRER_POLICIES },
  'SVGAElement.referrerPolicy': { keywords: REFERRER_POLICIES },
  'HTMLLinkElement.referrerPolicy': { keywords: REFERRER_POLICIES },
  'HTMLScriptElement.referrerPolicy': { keywords: REFERRER_POLICIES },
  'HTMLLinkElement.crossOrigin': CORS_SETTINGS,
  'HTMLScriptElement.crossOrigin': CORS_SETTINGS,
  'HTMLFormElement.autocomplete': { keywords: ['on', 'off'], missing: 'on', invalid: 'on' },
  'HTMLLinkElement.fetchPriority': FETCH_PRIORITY,
  'HTMLScriptElement.fetchPriority': FETCH_PRIORITY,
  'HTMLImageElement.referrerPolicy': { keywords: REFERRER_POLICIES },
  'HTMLImageElement.crossOrigin': CORS_SETTINGS,
  'HTMLMediaElement.crossOrigin': CORS_SETTINGS,
  'SVGImageElement.referrerPolicy': { keywords: REFERRER_POLICIES },
  'SVGImageElement.crossOrigin': CORS_SETTINGS,
  'SVGScriptElement.referrerPolicy': { keywords: REFERRER_POLICIES },
  'SVGScriptElement.crossOrigin': CORS_SETTINGS,
  'SVGFEImageElement.crossOrigin': CORS_SETTINGS,
  // (…a media element's preload: its missing and invalid value default the UA's, Metadata the one the spec suggests)
  'HTMLMediaElement.preload': { keywords: ['none', 'metadata', 'auto'], aliases: { '': 'auto' }, missing: 'metadata', invalid: 'metadata' },
  'HTMLMediaElement.loading': LAZY_LOADING,
  'HTMLImageElement.fetchPriority': FETCH_PRIORITY,
  'HTMLImageElement.decoding': { keywords: ['sync', 'async', 'auto'], missing: 'auto', invalid: 'auto' },
  'HTMLImageElement.loading': LAZY_LOADING,
  'HTMLIFrameElement.referrerPolicy': { keywords: REFERRER_POLICIES },
  'HTMLIFrameElement.loading': LAZY_LOADING,
  'HTMLButtonElement.formEnctype': FORM_ENCTYPE,
  'HTMLButtonElement.formMethod': { keywords: ['get', 'post', 'dialog'], missing: '', invalid: 'get' },
  'HTMLButtonElement.popoverTargetAction': POPOVER_TARGET_ACTION,
  'HTMLInputElement.popoverTargetAction': POPOVER_TARGET_ACTION,
  'HTMLInputElement.formEnctype': FORM_ENCTYPE,
  'HTMLInputElement.formMethod': { keywords: ['get', 'post'], missing: '', invalid: 'get' },
  'HTMLInputElement.colorSpace': { keywords: ['limited-srgb', 'display-p3'], missing: 'limited-srgb', invalid: 'limited-srgb' },
  // (…the preload destinations and the module preload destinations but a worker's or a worklet's — HTML: "Each of the union
  // of preload destinations and module preload destinations is a keyword for this attribute"; Chrome 159 and Firefox 162
  // both read those as '')
  'HTMLLinkElement.as': { keywords: ['fetch', 'font', 'image', 'script', 'style', 'track', 'json', 'text'] },
  'HTMLTemplateElement.shadowRootMode': { keywords: ['open', 'closed'] },
  'HTMLTemplateElement.shadowRootSlotAssignment': { keywords: ['named', 'manual'], missing: 'named', invalid: 'named' },
  'HTMLTrackElement.kind': {
    keywords: ['subtitles', 'captions', 'descriptions', 'chapters', 'metadata'], missing: 'subtitles', invalid: 'metadata'
  }
};
// (…and one whose number kind its IDL names alone — HTMLProgressElement's `max`, [ReflectPositive]; HTMLTextAreaElement's
// `cols`, [ReflectPositiveWithFallback] — which the kind's definition makes one that reflects its own name)
const REFLECT_IMPLIED_BY = ['ReflectNonNegative', 'ReflectPositive', 'ReflectPositiveWithFallback', 'ReflectRange'];
// (…one the prose makes reflect, its IDL saying no [Reflect] — DOM's `id`, `className` and `slot` ("must reflect the …
// content attribute"), HTML Media Capture's
// `capture` and the Entries API's `webkitdirectory` — by the content attribute it reflects)
const REFLECT_PROSE = {
  'Element.id': 'id',
  'Element.className': 'class',
  'Element.slot': 'slot',
  'HTMLInputElement.capture': 'capture',
  'HTMLInputElement.webkitdirectory': 'webkitdirectory'
};
// (…but the members a mixin's reflection gives one interface and not another the implementation's: ARIAMixin's, which
// ElementInternals includes as state of its own, no content attribute)
const REFLECTED_BY_IMPLEMENTATION = new Set(['ElementInternals.ARIAMixin']);
// (…an enumerated one's keywords a table of the engine's, by its index: each canonical keyword by its ASCII-lowercase
// form, and its missing and invalid value defaults — one table for each distinct one)
const reflectKeywordTables = [];
function keywordTable(keywords) {
  const table = JSON.stringify([
    [...keywords.keywords.map((k) => [k.toLowerCase(), k]), ...Object.entries(keywords.aliases ?? {})],
    keywords.missing ?? null,
    keywords.invalid ?? null
  ]);
  if (!reflectKeywordTables.includes(table)) reflectKeywordTables.push(table);
  return reflectKeywordTables.indexOf(table);
}
// (…and those the hand-written members read, whose prose the IDL reflects none of — exported by name)
const REFLECT_ENUM_SETS = {
  BUTTON_TYPE: { keywords: ['submit', 'reset', 'button'] },
  FORM_METHOD: { keywords: ['get', 'post', 'dialog'], missing: 'get', invalid: 'get' },
  FORM_ENCTYPE: {
    keywords: ['application/x-www-form-urlencoded', 'multipart/form-data', 'text/plain'],
    missing: 'application/x-www-form-urlencoded', invalid: 'application/x-www-form-urlencoded'
  },
  CONTENT_EDITABLE: { keywords: ['true', 'false', 'plaintext-only'], aliases: { '': 'true' }, missing: 'inherit', invalid: 'inherit' },
  DIR: { keywords: ['ltr', 'rtl', 'auto'] }
};
function reflectionOf(iface, m, where) {
  if (REFLECTED_BY_IMPLEMENTATION.has(`${iface}.${m.parent?.name}`)) return null;
  const ext = new Map((m.extAttrs || []).map((e) => [e.name, e]));
  const proseAttribute = REFLECT_PROSE[`${iface}.${m.name}`];
  const named = ext.get('Reflect') ?? ext.get('ReflectURL') ?? ext.get('ReflectSetter') ??
    (REFLECT_IMPLIED_BY.some((name) => ext.has(name)) || REFLECT_ENUMS[`${iface}.${m.name}`] || proseAttribute ? { name: 'Reflect' } : null);
  if (!named) return null;
  const attr = JSON.stringify(named.rhs ? JSON.parse(named.rhs.value) : proseAttribute ?? m.name.toLowerCase());
  const type = m.idlType.idlType;
  const nullable = m.idlType.nullable;
  let get, set;
  if (type === 'DOMString' || type === 'USVString') {
    const keywords = REFLECT_ENUMS[`${iface}.${m.name}`];
    if (ext.has('ReflectURL')) get = `reflectURL(self, ${attr})`;
    else if (keywords) get = `${nullable ? 'reflectNullableEnum' : 'reflectEnum'}(self, ${attr}, ${keywordTable(keywords)})`;
    else get = `${nullable ? 'reflectNullableString' : 'reflectString'}(self, ${attr})`;
    set = `setReflectedString(self, ${attr}, v)`;
  } else if (type === 'boolean' && !nullable) {
    get = `reflectBoolean(self, ${attr})`;
    set = `setReflectedBoolean(self, ${attr}, v)`;
  } else if ((type === 'long' || type === 'unsigned long' || type === 'double') && !nullable) {
    const range = ext.get('ReflectRange');
    const [min, max] = range ? range.rhs.value.map((v) => Number(v.value)) : [0, 0];
    const prose = REFLECT_NUMBERS[`${iface}.${m.name}`];
    const kind = prose ? prose.kind : type === 'long'
      ? (ext.has('ReflectNonNegative') ? 'LONG_NON_NEGATIVE' : 'LONG')
      : type === 'double'
        ? (ext.has('ReflectPositive') ? 'DOUBLE_POSITIVE' : 'DOUBLE')
        : range ? 'UNSIGNED_RANGE'
        : ext.has('ReflectPositive') ? 'UNSIGNED_POSITIVE'
        : ext.has('ReflectPositiveWithFallback') ? 'UNSIGNED_POSITIVE_FALLBACK'
        : 'UNSIGNED';
    const positive = kind === 'UNSIGNED_POSITIVE' || kind === 'UNSIGNED_POSITIVE_FALLBACK';
    const fallback = prose ? prose.fallback : ext.has('ReflectDefault') ? Number(JSON.parse(`${ext.get('ReflectDefault').rhs.value}`))
      : kind === 'LONG_NON_NEGATIVE' ? -1 : positive ? 1 : 0;
    const getKind = kind === 'UNSIGNED_POSITIVE_FALLBACK' ? 'UNSIGNED_POSITIVE' : kind;
    get = `reflectNumber(self, ${attr}, ${getKind}, ${fallback}, ${min}, ${max})`;
    set = `setReflectedNumber(self, ${attr}, ${kind}, ${fallback}, v, ${failure(where)})`;
  } else {
    return null;
  }
  if (ext.has('ReflectSetter')) get = null;
  return { get, set };
}
// A conversion's TypeError message, as the JS expression of a string — Chrome's: the member's prefix, and in a
// dictionary's member, the dictionary member's after the prefix of what converts the dictionary (`prefix`, at run
// time) — then `text`.
function failure(where, text = '') {
  if (where.dictionary) return `prefix + ${JSON.stringify(`Failed to read the '${where.member}' property from '${where.dictionary}': ${text}`)}`;
  // (…a value a special operation's setter is given, whose name or index is `name` / `i` where it is converted: Chrome's)
  if (where.special === 'named') return `${JSON.stringify("Failed to set a named property '")} + name + ${JSON.stringify(`' on '${where.iface}': ${text}`)}`;
  // (…and an observable array's value, set at an index: Chrome's, no member's)
  if (where.special === 'observed') return JSON.stringify(text);
  if (where.special === 'indexed') return `${JSON.stringify('Failed to set an indexed property [')} + i + ${JSON.stringify(`] on '${where.iface}': ${text}`)}`;
  return JSON.stringify((where.index === undefined
    ? `Failed to set the '${where.member}' property on '${where.iface}': `
    : where.member === undefined
      ? `Failed to construct '${where.iface}': `
      : `Failed to execute '${where.member}' on '${where.iface}': `) + text);
}
// An IDL type written out: `sequence<sequence<ByteString>>`, `(Blob or USVString)?`.
function typeName(t) {
  const name = t.union ? `(${t.idlType.map(typeName).join(' or ')})`
    : t.generic ? `${t.generic}<${t.idlType.map(typeName).join(', ')}>`
    : t.idlType;
  return t.nullable ? `${name}?` : name;
}
// What a conversion's TypeError says, by where the value comes from (Chrome's messages): an operation's argument
// (`index`, from 0), or an attribute's value.
function conversionError(where, what) {
  if (where.special === 'observed') return failure(where, `Failed to convert value to '${what}'.`);
  if (where.special) return failure(where, `The provided value is not of type '${what}'.`);
  return failure(where, where.index === undefined
    ? `Failed to convert value to '${what}'.`
    : `parameter ${where.index + 1} is not of type '${what}'.`);
}

// The interfaces' [LegacyWindowAlias] names, by interface, but those the engines keep an interface of their own by
// (`SVG_INTERFACES_OF_THEIR_OWN`) — each a name of the interface as a type too.
const legacyWindowAliases = Object.fromEntries([...definitions.values()].flatMap((d) => {
  const alias = d.type === 'interface' && (d.extAttrs || []).find((e) => e.name === 'LegacyWindowAlias');
  const names = (alias ? (alias.rhs.type === 'identifier' ? [alias.rhs.value] : alias.rhs.value.map((v) => v.value)) : [])
    .filter((name) => name !== SVG_INTERFACES_OF_THEIR_OWN[d.name]);
  return names.length ? [[d.name, names]] : [];
}).sort(([a], [b]) => (a < b ? -1 : 1)));
for (const [name, aliases] of Object.entries(legacyWindowAliases)) for (const alias of aliases) typedefs.set(alias, { idlType: name, union: false, generic: '', extAttrs: [], nullable: false });

// The JS of converting `expr` to the IDL type `t` (an argument's, an attribute's), and the interfaces whose objects it
// takes, into `checks`.
// `extAttrs` are those on the type and, for an argument, the argument's own (where webidl2 puts `[EnforceRange] long x`'s).
function conversion(t, expr, where, checks, argExtAttrs = []) {
  const label = `${where.iface ?? where.dictionary}.${where.member}`;
  if (t.union) return unionConversion(t, expr, where, checks, argExtAttrs);
  const typedef = !t.generic && typedefs.get(t.idlType);
  if (typedef) return conversion(typeOf(typedef, t), expr, where, checks, argExtAttrs);
  if (t.generic === 'sequence' || t.generic === 'FrozenArray' || t.generic === 'ObservableArray') {
    // (Web IDL §3.2.21, §3.2.27, §3.2.28: the values its iterator gives, each converted; a frozen array frozen; an
    // observable array's setter given them, which its implementation's backing list is set to)
    const each = conversion(t.idlType[0], 'x', where, checks);
    const c = `toSequence(${expr}, (x) => ${each}, ${failure(where)})`;
    const value = t.generic === 'FrozenArray' ? `freeze(${c})` : c;
    return t.nullable ? `(${nullish(expr)} ? null : ${value})` : value;
  }
  if (t.generic === 'record') {
    // (Web IDL §3.2.24: the object's own enumerable keys, each converted — a symbol one a TypeError — with its value,
    // an ordered map of them: the implementation's an array of [key, value] pairs)
    const k = conversion(t.idlType[0], 'k', where, checks);
    const v = conversion(t.idlType[1], 'x', where, checks);
    const c = `toRecord(${expr}, (k) => ${k}, (x) => ${v}, ${failure(where)})`;
    return t.nullable ? `(${nullish(expr)} ? null : ${c})` : c;
  }
  if (t.generic === 'Promise') {
    // (Web IDL §3.2.23: a new promise of %Promise% resolved with the value — its resolution converted to T where the
    // implementation reacts to it, not here)
    return `promiseResolvedWith(${expr})`;
  }
  if (t.generic) throw new Error(`${label}: no binding converts ${JSON.stringify(t.idlType)} yet`);
  const extAttrs = [...(t.extAttrs || []), ...argExtAttrs];
  checkExtAttrs(extAttrs, 'type', label);
  const legacyNull = extAttrs.some((e) => e.name === 'LegacyNullToEmptyString');
  const enforceRange = extAttrs.some((e) => e.name === 'EnforceRange');
  const clamp = extAttrs.some((e) => e.name === 'Clamp');
  const ranged = ['octet', 'unsigned short', 'unsigned long', 'long', 'unsigned long long', 'long long'];
  if ((enforceRange || clamp) && !ranged.includes(t.idlType)) throw new Error(`${label}: no binding enforces or clamps the range of ${t.idlType} yet`);
  let c;
  // (…a buffer source type (Web IDL §3.2.26): an object of the type, its buffer not shared but where [AllowShared], not
  // resizable but where [AllowResizable])
  if (BUFFER_TYPES.has(t.idlType)) {
    const allowShared = extAttrs.some((e) => e.name === 'AllowShared');
    const allowResizable = extAttrs.some((e) => e.name === 'AllowResizable');
    // (…`checked`: a union's step has found it of the type)
    c = t.checked
      ? `checkBuffer(${expr}, ${JSON.stringify(t.idlType)}, ${allowShared}, ${allowResizable}, ${failure(where)})`
      : `toBuffer(${expr}, ${JSON.stringify(t.idlType)}, ${allowShared}, ${allowResizable}, ${conversionError(where, t.idlType)}, ${failure(where)})`;
    return t.nullable ? `(${nullish(expr)} ? null : ${c})` : c;
  }
  switch (enforceRange ? 'EnforceRange' : clamp ? 'Clamp' : t.idlType) {
    case 'EnforceRange': c = `toEnforcedInteger(${expr}, ${JSON.stringify(t.idlType)}, ${failure(where)})`; break;
    case 'Clamp': c = `toClampedInteger(${expr}, ${JSON.stringify(t.idlType)}, ${failure(where)})`; break;
    // (…CSSOMString, which CSSOM lets an implementation make either string type, DOMString — as Chrome does)
    case 'CSSOMString':
    case 'DOMString': c = `toDOMString(${expr}, ${legacyNull}, ${failure(where)})`; break;
    case 'USVString': c = `toUSVString(${expr}, ${failure(where)})`; break;
    case 'ByteString': c = `toByteString(${expr}, ${failure(where)})`; break;
    case 'boolean': c = `toBoolean(${expr})`; break;
    case 'unsigned short': c = `toUnsignedShort(${expr}, ${failure(where)})`; break;
    case 'unsigned long': c = `toUnsignedLong(${expr}, ${failure(where)})`; break;
    case 'short': c = `toShort(${expr}, ${failure(where)})`; break;
    case 'long': c = `toLong(${expr}, ${failure(where)})`; break;
    case 'unsigned long long': c = `toUnsignedLongLong(${expr}, ${failure(where)})`; break;
    case 'long long': c = `toLongLong(${expr}, ${failure(where)})`; break;
    case 'double': c = `toDouble(${expr}, ${failure(where)})`; break;
    case 'unrestricted double': c = `toUnrestrictedDouble(${expr}, ${failure(where)})`; break;
    case 'float': c = `toFloat(${expr}, ${failure(where)})`; break;
    case 'unrestricted float': c = `toUnrestrictedFloat(${expr}, ${failure(where)})`; break;
    case 'any': c = expr; break;
    case 'object': c = `toObject(${expr}, ${conversionError(where, 'object')})`; break;
    // (…WindowProxy, which no IDL defines: HTML's name for what a Window is reached through — Window's test)
    case 'WindowProxy':
      checks.add('Window');
      c = `toInterface(${expr}, IS_Window, ${conversionError(where, 'Window')})`;
      break;
    default: {
      const def = definitions.get(t.idlType);
      if (ABSENT_INTERFACES.has(t.idlType)) {
        c = `(() => { throw new TypeError(${conversionError(where, t.idlType)}); })()`;
      } else if (def && def.type === 'interface') {
        checks.add(t.idlType);
        c = `toInterface(${expr}, IS_${t.idlType}, ${conversionError(where, t.idlType)})`;
      } else if (def && def.type === 'callback') {
        // (…a callback function type: a callable object, kept as it is — Web IDL §3.2.20; not one a 'Function', Chrome)
        c = `toCallbackFunction(${expr}, ${conversionError(where, 'Function')})`;
      } else if (def && def.type === 'callback interface') {
        c = `toCallbackInterface(${expr}, ${conversionError(where, 'Object')})`;
      } else if (enums.has(t.idlType)) {
        // (…a string the enumeration has: Chrome's message for one it has not)
        const values = enums.get(t.idlType);
        c = `toEnum(${expr}, ${JSON.stringify(values)}, ${JSON.stringify(t.idlType)}, ${failure(where)})`;
      } else if (dictionaries.has(t.idlType)) {
        c = `${dictionaryConverter(t.idlType)}(${expr}, ${failure(where)})`;
      } else {
        throw new Error(`${label}: no binding converts ${t.idlType} yet`);
      }
    }
  }
  return t.nullable ? `(${nullish(expr)} ? null : ${c})` : c;
}

// Interfaces of specs no implementation here answers, which no value is an object of — a union member of one is
// none, a dictionary member of one no member, and anything else converted to one no such object: Animation Triggers', WebCodecs'
// VideoFrame, a media element's audio and video tracks, InputDeviceCapabilities (a UI event init's `sourceCapabilities` no member, as in Firefox) and
// Media Source Extensions' MediaSource (`URL.createObjectURL` takes a Blob alone).
const ABSENT_INTERFACES = new Set([
  'AnimationTrigger', 'VideoFrame',
  'InputDeviceCapabilities', 'MediaSource', 'AudioTrack', 'VideoTrack'
]);
// …and the dictionaries and enums of an API none answers, which a member names beside its interface: two WICG
// proposals' a RequestInit names — Private State Tokens' `privateToken`, Local Network Access's `targetAddressSpace`.
const ABSENT_TYPES = new Set(['PrivateToken', 'IPAddressSpace']);

// The type `t` names `u` as: `u`, with `t`'s extended attributes besides its own and nullable if either is. (Its
// fields read off it: webidl2's types answer them by getters, which a spread would drop.)
function typeOf(u, t) {
  return { idlType: u.idlType, union: u.union, generic: u.generic, extAttrs: [...(u.extAttrs || []), ...(t.extAttrs || [])], nullable: u.nullable || t.nullable };
}

// A union's flattened member types (Web IDL §2.13.32), its typedefs expanded and its absent interfaces dropped, none
// nullable — and whether it includes a nullable type, which one of them, or a union among them, was.
function flattenUnion(t) {
  let includesNullable = !!t.nullable;
  const flatten = (u) => {
    const def = !u.union && typedefs.get(u.idlType);
    const type = def ? typeOf(def, u) : u;
    if (type.nullable) includesNullable = true;
    // (…a union's extended attributes each member's: `[AllowShared] ArrayBufferView` is each typed array's)
    return type.union ? type.idlType.flatMap((m) => flatten(typeOf(m, { extAttrs: type.extAttrs }))) : [{ ...typeOf(type, {}), nullable: false }];
  };
  const members = t.idlType.flatMap(flatten).filter((u) => !ABSENT_INTERFACES.has(u.idlType));
  return { members, includesNullable };
}

// A union's conversion (Web IDL §3.2.25), for unions of interfaces, a callback function, a dictionary, a string (or an
// enumeration), a numeric type and boolean (a callable value the callback function's):
// null or undefined null where it includes a nullable type, else the dictionary's; an object of one of its interfaces
// as it is; any other object the dictionary's; a boolean or a number as itself where its type is a member; then the
// string type's conversion, else the numeric type's, else boolean's — and with none of them, a TypeError. A union
// that is one type once its absent interfaces are dropped is that type's conversion. Its extended attributes, and the
// argument's, are each member's.
const BUFFER_TYPES = new Set([
  'ArrayBuffer', 'SharedArrayBuffer', 'DataView', 'Int8Array', 'Int16Array', 'Int32Array', 'Uint8Array', 'Uint16Array',
  'Uint32Array', 'Uint8ClampedArray', 'BigInt64Array', 'BigUint64Array', 'Float16Array', 'Float32Array', 'Float64Array'
]);
const STRING_TYPES = new Set(['DOMString', 'USVString', 'ByteString', 'CSSOMString']);
const NUMERIC_TYPES = new Set(['unsigned short', 'short', 'unsigned long', 'long', 'unsigned long long', 'long long', 'double', 'unrestricted double', 'float', 'unrestricted float']);
// The members of a union with a string and an ArrayBuffer that take a SharedArrayBuffer, which the union has not, as the
// string it converts to — the text's step for any object left over — where every other refuses it as Chrome and Firefox do
// (a TypeError): Chrome takes one for a Request's or a Response's body, Firefox does not, so the text stands there.
const SHARED_BUFFER_STRINGIFIED = new Set(['RequestInit.body', 'Response.undefined']);
function unionConversion(t, expr, where, checks, argExtAttrs) {
  const label = `${where.iface ?? where.dictionary}.${where.member}`;
  const { members, includesNullable } = flattenUnion(t);
  const extAttrs = [...(t.extAttrs || []), ...argExtAttrs];
  if (members.length === 1) return conversion({ ...typeOf(members[0], { extAttrs }), nullable: includesNullable }, expr, where, checks);
  // (…its name as Chrome writes it: each member's type in full, in alphabetical order)
  const name = `(${members.map(typeName).sort().join(' or ')})`;
  const unsupported = () => new Error(`${label}: no binding converts ${name} yet`);
  if (members.some((u) => u.generic && u.generic !== 'sequence' && u.generic !== 'record')) throw unsupported();
  const of = (test) => members.filter(test);
  // (…a WindowProxy among them the Window it is a proxy of: the Window's test, as for one alone)
  const ifaces = of((u) => u.idlType === 'WindowProxy' || definitions.get(u.idlType)?.type === 'interface');
  const dicts = of((u) => dictionaries.has(u.idlType));
  // (…an enumeration among the string types, as Web IDL's distinguishability has it: RouterSourceEnum)
  const strings = of((u) => STRING_TYPES.has(u.idlType) || enums.has(u.idlType));
  const numerics = of((u) => NUMERIC_TYPES.has(u.idlType));
  const booleans = of((u) => u.idlType === 'boolean');
  const callbacks = of((u) => definitions.get(u.idlType)?.type === 'callback');
  const buffers = of((u) => BUFFER_TYPES.has(u.idlType));
  const sequences = of((u) => u.generic === 'sequence');
  const records = of((u) => u.generic === 'record');
  const objects = of((u) => u.idlType === 'object');
  if (dicts.length > 1 || strings.length > 1 || numerics.length > 1 || callbacks.length > 1 || sequences.length > 1 || records.length > 1 ||
      (records.length && dicts.length) || (objects.length && (dicts.length || records.length)) ||
      ifaces.length + buffers.length + sequences.length + records.length + dicts.length + strings.length + numerics.length + booleans.length +
        callbacks.length + objects.length !== members.length) throw unsupported();
  const [dict] = dicts, [string] = strings, [numeric] = numerics, [boolean] = booleans, [record] = records;
  const convert = (u) => conversion(u, expr, where, checks, extAttrs);
  // (…the last conversion, which takes what no step before it did — so no step of its own)
  const last = string || numeric || boolean;
  const steps = [];
  if (includesNullable) steps.push([nullish(expr), 'null']);
  // (…a string the string type's at once — every test before its would fail on one: the common BlobPart, the common
  // string-or-options argument, asks nothing else)
  if (string && ifaces.length + buffers.length + sequences.length + records.length + callbacks.length + dicts.length + objects.length) {
    steps.push([`typeof ${expr} === 'string'`, string.idlType === 'DOMString' ? expr : convert(string)]);
  }
  if (dict) steps.push([nullish(expr), convert(dict)]);
  for (const u of ifaces) {
    const check = u.idlType === 'WindowProxy' ? 'Window' : u.idlType;
    checks.add(check);
    steps.push([`IS_${check}(${expr})`, expr]);
  }
  // (…a buffer source of one of its types its conversion: an ArrayBuffer, a SharedArrayBuffer, a DataView, a typed
  // array — whose sharing and resizing that refuses)
  for (const u of buffers) steps.push([`isBufferOf(${expr}, ${JSON.stringify(u.idlType)})`, convert({ ...u, checked: true })]);
  const [unshared] = of((u) => u.idlType === 'ArrayBuffer');
  if (string && unshared && !buffers.some((u) => u.idlType === 'SharedArrayBuffer') && !SHARED_BUFFER_STRINGIFIED.has(label)) {
    steps.push([`isBufferOf(${expr}, "SharedArrayBuffer")`, convert(unshared)]);
  }
  // (…an object with an @@iterator the sequence's)
  for (const u of sequences) {
    steps.push([`isIterable(${expr}, ${failure(where)})`, convert(u)]);
  }
  // (…any other object the record type's — Web IDL's union step after the sequence's)
  if (record) steps.push([`isObject(${expr})`, convert(record)]);
  // (…a callable one the callback function type's, before a dictionary would take it)
  if (callbacks.length) steps.push([`isCallable(${expr})`, expr]);
  if (dict) steps.push([`isObject(${expr})`, convert(dict)]);
  // (…any other object the `object` type's, as it is — Web IDL's union step after a dictionary's: AlgorithmIdentifier)
  if (objects.length) steps.push([`isObject(${expr})`, expr]);
  if (boolean && boolean !== last) steps.push([`typeof ${expr} === 'boolean'`, expr]);
  if (numeric && numeric !== last) steps.push([`typeof ${expr} === 'number'`, convert(numeric)]);
  const otherwise = last ? convert(last) : `(() => { throw new TypeError(${failure(where, `The provided value is not of type '${name}'.`)}); })()`;
  return `(${steps.map(([test, value]) => `${test} ? ${value} : `).join('')}${otherwise})`;
}

// Dictionary members a spec adds that no implementation here answers, by `Dictionary.member`, and why — no member
// here, so a page's value is never read: web-animations-2's effect `playbackRate`, of the timing model whose group
// effects no engine ships (Chrome and Firefox read no such member).
const OMITTED_DICTIONARY_MEMBERS = {
  'FullscreenOptions.screen': 'the Window Management API is not implemented: one screen',
  'EffectTiming.playbackRate': 'web-animations-2 effect playback rates: no engine ships them',
  'OptionalEffectTiming.playbackRate': 'web-animations-2 effect playback rates: no engine ships them'
};
// (…one no dictionary has — renamed, dropped — is an error: the entry goes)
for (const key of Object.keys(OMITTED_DICTIONARY_MEMBERS)) {
  const [dict, member] = key.split('.');
  const d = dictionaries.get(dict);
  const members = d ? [...d.members, ...(additions.get(dict) || []).flatMap((a) => a.def.members)] : [];
  if (!members.some((m) => m.name === member)) throw new Error(`${key}: no dictionary has it now — remove it from OMITTED_DICTIONARY_MEMBERS`);
}

// A dictionary's own members: its partials' among them — but one whose type is of an API no implementation here answers,
// every one of a union's, which is no member here: `{trigger: x}` ignored, as in a browser without Animation Triggers.
function dictionaryMembers(d) {
  const absent = (t) => (t.union ? t.idlType.every(absent) : ABSENT_INTERFACES.has(t.idlType) || ABSENT_TYPES.has(t.idlType));
  return [...d.members, ...(additions.get(d.name) || []).flatMap((a) => a.def.members)]
    .filter((m) => !absent(m.idlType) && !Object.hasOwn(OMITTED_DICTIONARY_MEMBERS, `${d.name}.${m.name}`));
}

// A dictionary's conversion (Web IDL §3.2.17): a function of its own, written once beside the interfaces — undefined
// or null an empty dictionary, any other non-object a TypeError; each member, its inherited dictionaries' first and
// each's (its partials' included) in lexicographic order, got from the object, converted, or its default where it is
// undefined (a required one missing a TypeError). Its messages follow `prefix`, what converts the dictionary's.
// (`after`: a dictionary it inherits whose members — and its own inherited ones' — the caller has converted already, the
// function `to<name>MembersAfter<after>` converting the rest)
// (…the dictionary a `Dictionary`, webidl.js: no object of `Object.prototype`'s, whose page properties a member meets)
const dictionaryConverters = new Map();
function dictionaryConverter(name, after = null) {
  const fn = after ? `to${name}MembersAfter${after}` : `to${name}`;
  if (dictionaryConverters.has(fn)) return fn;
  dictionaryConverters.set(fn, null);
  const chain = [];
  for (let d = dictionaries.get(name); d && d.name !== after; d = d.inheritance && dictionaries.get(d.inheritance)) {
    if (d.inheritance && !dictionaries.has(d.inheritance)) throw new Error(`${d.name}: inherits ${d.inheritance}, which no spec defines`);
    chain.unshift(d);
  }
  const lines = [];
  let defaults = false;
  lines.push(`export function ${fn}(v, prefix) {`);
  lines.push(`  if (!${nullish('v')} && !isObject(v)) throw new TypeError(prefix + ${JSON.stringify(`The provided value is not of type '${name}'.`)});`);
  const head = lines.length;
  lines.push(`  const dict = new Dictionary();`);
  for (const d of chain) {
    for (const m of dictionaryMembers(d).sort((a, b) => (a.name < b.name ? -1 : 1))) {
      const where = { dictionary: d.name, member: m.name };
      lines.push(`  {`);
      lines.push(`    const x = ${nullish('v')} ? undefined : v.${m.name};`);
      const missing = m.required ? `(() => { throw new TypeError(${failure(where, 'Required member is undefined.')}); })()`
        : m.default ? defaultValue(m.default, `${d.name}.${m.name}`) : null;
      if (missing !== null) defaults = true;
      const checks = new Set();
      const converted = conversion(m.idlType, 'x', where, checks, m.extAttrs);
      if (checks.size) {
        // (…the tests of the interfaces it takes looked up only when it is given — registered by then — so the common
        // call that leaves it out looks nothing up)
        lines.push(`    if (x !== undefined) {`);
        for (const c of checks) lines.push(`      const IS_${c} = interfaceCheck('${c}');`);
        lines.push(`      dict.${m.name} = ${converted};`);
        lines.push(missing === null ? `    }` : `    } else dict.${m.name} = ${missing};`);
      } else {
        lines.push(missing === null
          ? `    if (x !== undefined) dict.${m.name} = ${converted};`
          : `    dict.${m.name} = x !== undefined ? ${converted} : ${missing};`);
      }
      lines.push(`  }`);
    }
  }
  // (…and, for a dictionary none of whose members has a default or is required, null or undefined the one empty
  // dictionary: the common call with no options allocates nothing)
  if (!defaults) lines.splice(head, 0, `  if (${nullish('v')}) return EMPTY_DICTIONARY;`);
  lines.push(`  return dict;`);
  lines.push(`}`);
  dictionaryConverters.set(fn, lines.join('\n'));
  return fn;
}

function constantValue(m, where) {
  if (m.value.type !== 'number') throw new Error(`${where}: no binding gives a constant of ${m.value.type} yet`);
  return m.value.value;
}

// An interface's members: its own, those of the mixins it includes, and those of the partials of either — but what
// `omit` and `omitMembers` name (and why). What no binding here makes of a definition yet, beside its members, is an
// error, as is an omission of something nothing adds.
// The members, of an interface a worker has too, exposed in a Window alone — which a worker's realm takes off its
// prototype (worker-globals.js): DOMMatrixReadOnly's stringifier, which parses CSS.
const windowOnlyMembers = {};
// What is [SecureContext] of what the interfaces generated have (Web IDL "exposed"): an interface's object where
// the interface itself is — its members go with it — else its members, each marked itself or by the partial or mixin that
// adds it.
const secureContextInterfaces = [], secureContextMembers = {};
const isSecureContextOnly = (d) => (d.extAttrs || []).some((e) => e.name === 'SecureContext');
function listSecureContext(def, memberList, addedSecure) {
  if (isSecureContextOnly(def)) {
    secureContextInterfaces.push(def.name);
    return;
  }
  const names = new Set();
  for (const m of memberList) {
    if (!isSecureContextOnly(m) && !addedSecure.has(m)) continue;
    if (m.special === 'static' || !m.name) throw new Error(`${def.name}.${m.name || m.type}: a [SecureContext] ${m.special || m.type} is not generated yet`);
    names.add(m.name);
  }
  // (…a name one overload of which is exposed everywhere no name to take away)
  for (const m of memberList) {
    if (names.has(m.name) && !isSecureContextOnly(m) && !addedSecure.has(m)) throw new Error(`${def.name}.${m.name}: an overload of a [SecureContext] operation that is not is not generated yet`);
  }
  if (names.size) secureContextMembers[def.name] = [...names];
}

// The options the table gives an interface ({} for one it does not list).
// (…a shell an `install` too, for all that reads one)
for (const [, , options] of INTERFACES) if (options?.shell || options?.classOnly || options?.made) options.install = true;

// What a `new X(PLATFORM, …)` of the sources passes a shell, past what its `platform` says it takes, would be dropped — and an
// interface the platform makes no object of by its constructor (`classOnly`, `made`) takes none.
function checkPlatformConstructions(dir) {
  for (const file of readdirSync(dir).filter((f) => f.endsWith('.js'))) {
    const source = readFileSync(join(dir, file), 'utf8');
    for (const match of source.matchAll(/\bnew (\w+)\(PLATFORM\b/g)) {
      const options = interfaceOptions(match[1]);
      if (options.classOnly || options.made) throw new Error(`${file}: new ${match[1]}(PLATFORM, …): the platform makes no ${match[1]} by its constructor`);
      if (!options.shell) continue;
      let depth = 0, given = 0;
      for (let i = match.index + match[0].length; depth >= 0; i++) {
        const c = source[i];
        if ('([{'.includes(c)) depth++;
        else if (')]}'.includes(c)) depth--;
        else if (c === ',' && depth === 0) given++;
      }
      if (given > (options.platform ?? 0)) throw new Error(`${file}: new ${match[1]}(PLATFORM, …) passes ${given}, its platform takes ${options.platform ?? 0}`);
    }
  }
}

function interfaceOptions(name) {
  const entry = INTERFACES.find(([, n]) => n === name);
  return (entry && entry[2]) || {};
}

function membersOf(def, omit = {}, omitMembers = {}, addedSecure = new Set()) {
  const omitted = new Set();
  // (…the members a partial exposed in a Window alone adds — one a service worker alone has none of, `URL`'s object URLs,
  // taken off there by hand: workers.js)
  const windowPartials = new Map();
  const gather = (d) => {
    checkExtAttrs(d.extAttrs, 'interface', d.name);
    const found = [...d.members];
    for (const a of additions.get(d.name) || []) {
      const key = a.mixin || a.partial;
      if (Object.hasOwn(omit, key)) { omitted.add(key); continue; }
      if (a.partial) {
        found.push(...a.def.members);
        if (isSecureContextOnly(a.def)) for (const m of a.def.members) addedSecure.add(m);
        const exposed = exposureOf(a.def);
        if (exposed?.size === 1 && exposed.has('Window')) for (const m of a.def.members) windowPartials.set(m, exposed);
        continue;
      }
      const mixin = mixins.get(a.mixin);
      if (!mixin) throw new Error(`${def.name}: includes ${a.mixin}, which no spec defines`);
      const added = gather(mixin);
      found.push(...added);
      if (isSecureContextOnly(mixin)) for (const m of added) addedSecure.add(m);
    }
    return found;
  };
  // (…but a member exposed only where the interface is not — a WorkerNavigator's NavigatorID members of a Window's)
  const exposedIn = exposureOf(def) && [...exposureOf(def)];
  const members = gather(def).filter((m) => {
    const own = exposureOf(m) ?? windowPartials.get(m);
    if (own && exposedIn && !exposedIn.some((g) => own.has(g))) return false;
    if (own && exposedIn && exposedIn.some((g) => !own.has(g))) {
      if (own.size !== 1 || !own.has('Window')) throw new Error(`${def.name}.${m.name}: a member exposed in fewer of its interface's globals is not generated yet`);
      // (…once: the members of an interface are listed every time a binding asks for them)
      const list = (windowOnlyMembers[def.name] ||= []), member = m.special === 'stringifier' && !m.name ? 'toString' : m.name;
      if (!list.includes(member)) list.push(member);
    }
    if (Object.hasOwn(omitMembers, m.name)) {
      omitted.add(m.name);
      return false;
    }
    return true;
  });
  const unknown = [...Object.keys(omit), ...Object.keys(omitMembers)].filter((k) => !omitted.has(k));
  if (unknown.length) throw new Error(`${def.name}: omits ${unknown.join(', ')}, which nothing adds to it`);
  for (const m of members) checkExtAttrs(m.extAttrs, 'member', `${def.name}.${m.name || m.type}`);
  return members;
}

// An interface's `slots` as a Map of each attribute to its slot — a name that is no attribute of it, or an event handler's,
// an error.
function attributeSlots(name, slots = [], memberList) {
  const map = new Map(slots.flatMap((entry) => (typeof entry === 'string' ? [[entry, entry]] : Object.entries(entry))));
  for (const attribute of map.keys()) {
    const m = memberList.find((x) => x.type === 'attribute' && x.name === attribute && x.special !== 'static');
    if (!m || EVENT_HANDLER_TYPES.has(m.idlType.idlType)) throw new Error(`${name}: \`slots\` names ${attribute}, which is no attribute of it`);
  }
  return map;
}

// The CrossOriginProperties of the interfaces that have them (their `crossOrigin` option), by interface — each member it
// names checked against the IDL: an operation's kind `'method'`, an attribute's what of it is exposed, `'set'` only of
// one whose set does something: a writable attribute, or one whose puts go to another ([PutForwards]) — not a
// [Replaceable] one's, which shadows the attribute on the object it is set on, nor a [LegacyLenientSetter] one's, which
// does nothing, neither the attribute's to expose across origins.
const crossOriginTables = [];
const CROSS_ORIGIN_ATTRIBUTE_KINDS = new Set(['get', 'set', 'get set']);
function crossOriginTable(name, members, table) {
  for (const [prop, kind] of Object.entries(table)) {
    const m = members.find((x) => x.name === prop && x.special !== 'static');
    const label = `${name}.${prop}`;
    if (!m) throw new Error(`${label}: a cross-origin property its IDL has no member of`);
    if (m.type === 'operation') {
      if (kind !== 'method') throw new Error(`${label}: an operation is a 'method' cross-origin, not '${kind}'`);
      continue;
    }
    if (m.type !== 'attribute') throw new Error(`${label}: a ${m.type} is no cross-origin property`);
    if (!CROSS_ORIGIN_ATTRIBUTE_KINDS.has(kind)) throw new Error(`${label}: an attribute is 'get', 'set' or 'get set' cross-origin, not '${kind}'`);
    const forwarded = (m.extAttrs || []).some((e) => e.name === 'PutForwards');
    if (kind !== 'get' && m.readonly && !forwarded) throw new Error(`${label}: a readonly attribute has no setter to expose cross-origin`);
  }
  return table;
}

// Operations returning a promise whose security check throws all the same, where Web IDL's rejects the promise: both
// engines' (Chrome 159 and Firefox 162, 2026-12-31: `scroll.call(otherOriginWindow)`, Firefox's returning none yet) —
// not `fetch()`'s, where the two part.
const THROWS_SECURITY_ERROR = new Set(['Window.scroll', 'Window.scrollTo', 'Window.scrollBy']);

// The test of a member's `this` (Web IDL's "perform a security check" with it, before any argument is looked at): of an
// interface with CrossOriginProperties, the one that throws a SecurityError for an object of another origin's
// (`IS_ACCESSIBLE`), but where the member `name` is one of them for `use` ('get', 'set' or 'method') or makes the check
// itself (`checksItself`); of any other its own.
const selfTest = ({ crossOrigin, checksItself }, name, use) =>
  crossOrigin && !checksItself?.includes(name) && !(Object.hasOwn(crossOrigin, name) && crossOrigin[name].split(' ').includes(use)) ? 'IS_ACCESSIBLE' : 'IS_SELF';

// The named properties object of a [Global] interface that supports named properties (Web IDL §3.7.4) — the function its
// install answers that makes it, of the prototype it is given (webidl.js `namedPropertiesObject`)
// — or null.
function globalNamedProperties(def) {
  if (!(def.extAttrs || []).some((e) => e.name === 'Global')) return null;
  const { specials, extAttrs } = specialsOf(def);
  if (!specials['named getter']) return null;
  if (specials['named setter'] || specials['named deleter'] || specials['indexed getter']) throw new Error(`${def.name}: a [Global] interface's indexed properties or named setter / deleter are not generated yet`);
  if (!extAttrs.has('LegacyUnenumerableNamedProperties')) throw new Error(`${def.name}: a [Global] interface's enumerable named properties are not generated yet`);
  return `(proto) => namedPropertiesObject(proto, (name) => impl.${specialStep(specials['named getter'], 'named getter')}(globalThis, name), '${def.name}Properties')`;
}
// A legacy platform object (Web IDL §3.9): an interface that supports indexed or named properties — an indexed or
// named property getter of its own or of an interface it inherits, the derived-most one of each kind the one there is,
// and its setters and deleter likewise — and the extended attributes that say how its names are seen, on it or on an
// interface it inherits, a partial among them ([LegacyOverrideBuiltIns], [LegacyUnenumerableNamedProperties]). Null for
// an interface that supports neither, or whose objects answer their indices and names otherwise: `nativeIndexed` (made
// natively), `native` (an object of the engine's own, why), [Global] (its named properties object answers its names —
// `namedPropertiesObject`). Each special operation's steps the implementation's `impl.<its name>` — an anonymous one's
// `getter` / `setter` (indexed), `namedGetter` / `namedSetter` / `namedDeleter` — and a named getter's supported
// property names `impl.supportedNames`. `notSpecial` names a member its IDL declares a special operation that is none
// (TouchEvent's getModifierState: a plain operation in Chrome and Firefox), with why.
function specialsOf(def) {
  const specials = {};
  const extAttrs = new Set(), unforgeable = new Set();
  for (let d = def; d; d = definitions.get(d.inheritance)) {
    const o = interfaceOptions(d.name);
    const added = (additions.get(d.name) || []).filter((a) => a.partial && !Object.hasOwn(o.omit || {}, a.partial));
    for (const x of [d, ...added.map((a) => a.def)]) for (const e of x.extAttrs || []) extAttrs.add(e.name);
    for (const m of membersOf(d, o.omit, o.omitMembers)) {
      if ((m.extAttrs || []).some((e) => e.name === 'LegacyUnforgeable') && m.name) unforgeable.add(m.name);
      if (m.type !== 'operation' || !['getter', 'setter', 'deleter'].includes(m.special)) continue;
      if (Object.hasOwn(o.notSpecial || {}, m.name)) continue;
      const key = m.arguments[0].idlType.idlType;
      if (key !== 'unsigned long' && key !== 'DOMString') throw new Error(`${d.name}.${m.name || m.special}: a ${m.special} keyed by ${key} is not generated yet`);
      const slot = `${key === 'unsigned long' ? 'indexed' : 'named'} ${m.special}`;
      if (key === 'unsigned long' && m.special === 'deleter') throw new Error(`${d.name}: an indexed deleter is no Web IDL`);
      // (…the derived-most one of each kind)
      specials[slot] ??= { def: d, m };
    }
  }
  return { specials, extAttrs, unforgeable };
}
// …the impl step a special operation's steps are: its name, or an anonymous one's.
const ANONYMOUS_SPECIAL = { 'indexed getter': 'getter', 'indexed setter': 'setter', 'named getter': 'namedGetter', 'named setter': 'namedSetter', 'named deleter': 'namedDeleter' };
const specialStep = ({ m }, slot) => m.name || ANONYMOUS_SPECIAL[slot];
// The `kind` of webidl.js `legacyPlatformObject` an interface's objects are made by, as `legacy<Name>(impl)` — the
// function that makes one of its objects — or null for an interface that is no legacy platform object. `arg` the
// implementation's view of the object its steps take ('slots' where the binding makes it, else the object).
function legacyKind(def, options) {
  const name = def.name;
  const { specials, extAttrs, unforgeable } = specialsOf(def);
  const indexedGetter = specials['indexed getter'], namedGetter = specials['named getter'];
  if (!indexedGetter && !namedGetter) {
    if (specials['indexed setter'] || specials['named setter'] || specials['named deleter']) throw new Error(`${name}: a setter or deleter with no getter is no Web IDL`);
    return null;
  }
  if (options.nativeIndexed || options.native || extAttrs.has('Global')) return null;
  // (…made by the function of the interface it inherits them from where it declares none of its own: RadioNodeList's
  // NodeList's, XMLDocument's Document's — but where the binding makes its objects, which the binding has to make so)
  if (!Object.values(specials).some((s) => s.def === def)) {
    if (!options.install || options.shell) throw new Error(`${name}: an inherited legacy platform object the binding makes is not generated yet`);
    return null;
  }
  const checks = new Set();
  const steps = [], entries = [], locals = new Map();
  // (…a special operation's steps, a local of the function's: the operation's where it has a name — but the steps the
  // implementation gives under the anonymous one's name where they differ from the operation's, as a property access
  // does them: NamedNodeMap's `namedGetter`, of its supported names alone, where `getNamedItem` finds `foo` by `FOO`;
  // Storage's `namedSetter`, whose error is a named property's)
  const step = (slot) => {
    const n = specialStep(specials[slot], slot), anonymous = ANONYMOUS_SPECIAL[slot];
    if (!steps.includes(n)) steps.push(n);
    const local = `${anonymous}Steps`;
    if (!locals.has(local)) locals.set(local, n === anonymous ? `impl.${n}` : `impl.${anonymous} ?? impl.${n}`);
    return local;
  };
  if (indexedGetter) {
    const item = step('indexed getter');
    steps.push('get_length');
    // (…a supported index one below `length`: a getter whose type is nullable answers null past it, and so does an
    // anonymous one's steps, the implementation's own — any other, an operation of a non-nullable type, is asked
    // nothing there: CSSStyleDeclaration's `item`, '' past it)
    // (…each step the implementation's own function where it is the step, called with no `this`)
    entries.push(indexedGetter.m.idlType.nullable || !indexedGetter.m.name
      ? `item: ${item}`
      : `item: (o, i) => (i < impl.get_length(o) ? ${item}(o, i) : null)`);
    entries.push('length: impl.get_length');
    const setter = specials['indexed setter'];
    if (setter) {
      const v = conversion(setter.m.arguments[1].idlType, 'v', { iface: name, special: 'indexed' }, checks);
      entries.push(`setIndex: (o, i, v) => { v = ${v}; ${withCEReactions(setter.m, `${step('indexed setter')}(o, i, v);`)} }`);
    }
  }
  if (namedGetter) {
    entries.push(`named: ${step('named getter')}`);
    steps.push('supportedNames');
    entries.push('names: impl.supportedNames');
    const setter = specials['named setter'], deleter = specials['named deleter'];
    if (setter) {
      const v = conversion(setter.m.arguments[1].idlType, 'v', { iface: name, special: 'named' }, checks);
      entries.push(`setNamed: (o, name, v) => { v = ${v}; ${withCEReactions(setter.m, `${step('named setter')}(o, name, v);`)} }`);
    }
    if (deleter) {
      // (…a deleter declared to return a boolean the one whose `false` says the deletion failed)
      const returns = deleter.m.idlType.idlType === 'boolean' ? 'return ' : '';
      entries.push(`deleteNamed: (o, name) => ${withCEReactions(deleter.m, `{ ${returns}${step('named deleter')}(o, name); }`)}`);
    }
    if (extAttrs.has('LegacyOverrideBuiltIns')) entries.push('overrideBuiltIns: true');
    if (extAttrs.has('LegacyUnenumerableNamedProperties')) entries.push('unenumerable: true');
    if (unforgeable.size) entries.push(`unforgeable: ${JSON.stringify([...unforgeable])}`);
  } else if (specials['named setter'] || specials['named deleter']) {
    throw new Error(`${name}: a named setter or deleter with no named getter is no Web IDL`);
  }
  // (…its `incumbent` setters, of its own properties, written through its [[Set]] with the incumbent: webidl.js
  // `legacyPlatformObject`)
  const incumbent = (options.incumbent || []).filter((n) => unforgeable.has(n));
  if (incumbent.length) entries.push(`incumbent: ${JSON.stringify(incumbent)}`);
  const lines = [];
  const what = [indexedGetter && 'indexed', namedGetter && 'named'].filter(Boolean).join(' and ');
  lines.push(`// interface ${name}: a legacy platform object (Web IDL §3.9), of ${what} properties`);
  lines.push(`export function legacy${name}(impl, own) {`);
  lines.push(`  requireSteps('${name}', impl, ${JSON.stringify(steps)});`);
  for (const [local, value] of locals) lines.push(`  const ${local} = ${value};`);
  for (const c of checks) lines.push(`  const IS_${c} = interfaceCheck('${c}');`);
  lines.push(`  return legacyPlatformObject({ __proto__: null,`);
  lines.push(entries.map((e) => `    ${e}`).join(',\n'));
  lines.push(`  }, own);`);
  lines.push(`}`);
  return lines.join('\n');
}

function generateInterface(def, options = {}) {
  const name = def.name;
  // (…what makes its class, where the binding does — `install<Name>` puts its members on a hand-written one, `iface`)
  const classOf = options.shell ? shellClass : options.classOnly ? onlyClass : options.made ? madeClass : isElementInterface(def) ? elementClass : null;
  if (def.inheritance && !options.install && !options.event) throw new Error(`${name}: an inherited interface is not generated yet`);
  const members = [], constants = [], body = [], statics = [], unforgeables = [], checks = new Set(), unscopables = [], handlers = [], lenientHandlers = [], preamble = [];
  // (…and of its `incumbent` members, the setters' steps and the operations' names)
  const incumbentSetters = [], incumbentOperations = [];
  const takesIncumbent = (m, label, out) => {
    if (!options.incumbent?.includes(m.name)) return false;
    if (out !== unforgeables || !options.install) throw new Error(`${label}: an \`incumbent\` member that is no [LegacyUnforgeable] one of an installed interface is not generated yet`);
    return true;
  };
  // (…`this` checked: by its brand where the binding makes the object, by the test its class registered where it is
  // installed on that class)
  // (…a null or undefined `this` the realm's global — Web IDL's operation and attribute steps: a bare
  // `addEventListener(…)` is the window's — and `prefix` the message's, for an operation whose TypeError becomes its
  // promise's rejection)
  // (…and `test` the one it is told by: an interface's own, or of one with CrossOriginProperties the accessible one's,
  // `selfTest`)
  const selfCheck = (prefix, test = selfTest(options)) => {
    const message = prefix ? `, ${JSON.stringify(prefix)}` : '';
    if (options.event) return `thisOf(this, '${name}'${message})`;
    // (…an interface whose steps are its engine's, the object in its slots: that object, its members called as methods)
    if (options.engine) return `thisOf(this ?? globalThis, '${name}'${message}).${options.engine}`;
    return options.install ? `thisIs(this ?? globalThis, ${test}${message})` : `thisOf(this ?? globalThis, KEY${message})`;
  };
  let indexed = null, valueIterator = false, pairIterator = false, setlike = null, maplike = null, stringifier = null;
  // (…and where its toString goes: an unforgeable stringifier attribute's an own property too — Location's `href`)
  let stringifierOut = null;
  const constructors = [];
  const addedSecure = new Set();
  const memberList = membersOf(def, options.omit, options.omitMembers, addedSecure);
  listSecureContext(def, memberList, addedSecure);
  const slotOfAttribute = attributeSlots(name, options.slots, memberList);
  for (const member of options.incumbent || []) {
    if (!memberList.some((m) => m.name === member)) throw new Error(`${name}: \`incumbent\` names ${member}, which is no member of it`);
  }
  if (options.event) {
    const { steps = [], slots = {}, init = [] } = options.event;
    for (const attribute of [...steps, ...Object.keys(slots), ...init]) {
      if (!memberList.some((m) => m.type === 'attribute' && m.name === attribute)) throw new Error(`${name}: \`event\` names ${attribute}, which is no attribute of it`);
    }
  }
  if (Object.keys(options.crossOrigin ?? {}).length) crossOriginTables.push([name, crossOriginTable(name, memberList, options.crossOrigin)]);
  for (const m of memberList) {
    const label = `${name}.${m.name || m.type}`;
    if ((m.extAttrs || []).some((e) => e.name === 'Unscopable')) unscopables.push(m.name);
    if (m.type === 'constructor') { constructors.push(m); continue; }
    if (m.type === 'const') { constants.push([m.name, constantValue(m, label)]); continue; }
    if (m.type === 'setlike') {
      // (…a setlike declaration, Web IDL §3.7.12: the members over the implementation's backing set, `impl.setOf(self)`
      // — a JS Set — add / delete / clear only where it is not readonly and the interface declares none of its own; its
      // values an interface's objects or strings, each converted)
      if (!options.install) throw new Error(`${label}: a setlike interface the binding makes is not generated yet`);
      const valueType = m.idlType[0].idlType;
      let convert;
      if (definitions.get(valueType)?.type === 'interface') {
        checks.add(valueType);
        convert = `(v, prefix) => toInterface(v, IS_${valueType}, prefix + ${JSON.stringify(`parameter 1 is not of type '${valueType}'.`)})`;
      } else if (valueType === 'DOMString') {
        convert = '(v, prefix) => toDOMString(v, false, prefix)';
      } else {
        throw new Error(`${label}: a setlike of other than an interface type or a DOMString is not generated yet`);
      }
      setlike = { readonly: !!m.readonly, convert };
      continue;
    }
    if (m.type === 'maplike') {
      // (…a maplike declaration, Web IDL §3.7.11: the members over the implementation's backing map, `impl.mapOf(self)`
      // — a JS Map — set / delete / clear only where it is not readonly and the interface declares none of its own; a
      // key each member takes converted as that member's argument, a value `set` takes as its second)
      if (!options.install) throw new Error(`${label}: a maplike interface the binding makes is not generated yet`);
      const [keyType, valueType] = m.idlType;
      const keys = ['get', 'has', 'delete', 'set'].map((member) => `${member}: (v) => ${conversion(keyType, 'v', { iface: name, member, index: 0 }, checks)}`);
      maplike = {
        readonly: !!m.readonly,
        keys: `{ ${keys.join(', ')} }`,
        value: `(v) => ${conversion(valueType, 'v', { iface: name, member: 'set', index: 1 }, checks)}`
      };
      continue;
    }
    if (m.type === 'iterable') {
      // (…a pair iterator, Web IDL §3.7.10: the implementation's pairs, `impl.pairs(self)` or each by its index,
      // `impl.pairAt(self, i)`, read live)
      if (isPairIterable(m)) {
        if (!options.install) throw new Error(`${label}: a pair iterator of an interface the binding makes is not generated yet`);
        pairIterator = true;
        continue;
      }
      valueIterator = true;
      continue;
    }
    // (…what checks the `this` of its getter, of its setter, and of its operation)
    const self = selfCheck('', selfTest(options, m.name, 'get'));
    const setterSelf = selfCheck('', selfTest(options, m.name, 'set'));
    const operationSelf = (prefix, test = selfTest(options, m.name, 'method')) => selfCheck(prefix, test);
    if (m.type === 'attribute' && EVENT_HANDLER_TYPES.has(m.idlType.idlType)) {
      handlers.push(m.name);
      if ((m.extAttrs || []).some((e) => e.name === 'LegacyLenientThis')) lenientHandlers.push(m.name);
      continue;
    }
    if (m.type === 'attribute' && m.special === 'static') {
      // (…a static attribute the interface object's own accessor, of no object: PerformanceObserver.supportedEntryTypes)
      if (!options.install) throw new Error(`${label}: a static attribute of an interface the binding makes is not generated yet`);
      if (!m.readonly) throw new Error(`${label}: a writable static attribute is not generated yet`);
      const shared = memberList.some((o) => o.name === m.name && o.special !== 'static');
      statics.push(`    get ${m.name}() { return impl.${shared ? 'static_' : ''}get_${m.name}(null); }`);
      continue;
    }
    if (m.type === 'attribute') {
      // ([LegacyUnforgeable], Web IDL §3.4.10: an own property of each object, which cannot be reconfigured)
      const out = (m.extAttrs || []).some((e) => e.name === 'LegacyUnforgeable') ? unforgeables : body;
      // (…an `inherit` one, Web IDL §2.5.2, its inherited getter's value and a setter of its own: DOMPoint's coordinates)
      if (m.special === 'stringifier') {
        stringifier = m.name;
        stringifierOut = out;
      } else if (m.special && m.special !== 'inherit') throw new Error(`${label}: a ${m.special} attribute is not generated yet`);
      members.push(m.name);
      // (…a name no identifier — CSSPageDescriptors' `margin-top` — quoted, as its implementation's member)
      const key = /^[A-Za-z_$][\w$]*$/.test(m.name) ? m.name : JSON.stringify(m.name);
      // (…a descriptors interface's, every attribute the descriptor its name spells dashed — `marginTop` and
      // `margin-top` alike: one pair of steps, handed the descriptor)
      const descriptor = options.descriptors && JSON.stringify(m.name.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase()));
      const getStep = (target) => descriptor ? `impl.get_descriptor(${target}, ${descriptor})`
        : options.engine ? `${target}.get_${m.name}()`
        : key === m.name ? `impl.get_${m.name}(${target})` : `impl[${JSON.stringify(`get_${m.name}`)}](${target})`;
      const setStep = (target, value) => descriptor ? `impl.set_descriptor(${target}, ${descriptor}, ${value})`
        : options.engine ? `${target}.set_${m.name}(${value})`
        : key === m.name ? `impl.set_${m.name}(${target}, ${value})` : `impl[${JSON.stringify(`set_${m.name}`)}](${target}, ${value})`;
      const incumbent = takesIncumbent(m, label, out);
      // (…[LegacyLenientThis] only an event handler's here, whose accessors the installing class's are)
      if ((m.extAttrs || []).some((e) => e.name === 'LegacyLenientThis')) throw new Error(`${label}: a [LegacyLenientThis] attribute is not generated yet`);
      const reflection = options.install ? reflectionOf(name, m, { iface: name, member: m.name }) : null;
      // (…an event's its slot, but where its steps are the implementation's)
      const eventSlot = options.event && !options.event.steps?.includes(m.name) ? options.event.slots?.[m.name] ?? m.name : null;
      const slot = eventSlot ?? slotOfAttribute.get(m.name);
      // (…a promise-typed one's exception its promise's rejection, as its getter steps say)
      const slotRead = slot && `${options.install ? `thisOf(this ?? globalThis, '${name}')` : self}.${slot}`;
      // (…an observable array's its one array of the object's, over the backing list the implementation keeps —
      // `impl.observe_<name>`, webidl.js `observableArray` — each value its index is given converted to its type)
      const observed = m.idlType.generic === 'ObservableArray';
      if (observed) {
        if (!options.install) throw new Error(`${label}: an observable array attribute of an interface the binding makes is not generated yet`);
        const each = conversion(m.idlType.idlType[0], 'x', { iface: name, special: 'observed' }, checks);
        preamble.push(`  const OBSERVED_${m.name} = observableArray((x) => ${each}, impl.observe_${m.name});`);
      }
      const getter = slot ? `return ${slotRead};`
        : observed ? `return observableArrayOf(${self}, '${m.name}', OBSERVED_${m.name});`
        : reflection?.get ? `const self = ${self}; return ${reflection.get};`
        : options.selfChecked?.includes(m.name) ? `return ${getStep('this ?? globalThis')};`
        : `return ${getStep(self)};`;
      out.push(`    get ${key}() { ${promiseOf(m) ? rejecting(getter) : getter} }`);
      const forwards = (m.extAttrs || []).find((e) => e.name === 'PutForwards');
      if (incumbent) {
        // (…its setter's steps `(incumbent, v)`, the incumbent its implementation's last argument — a [PutForwards] one's
        // handed on to the setter it writes)
        if (forwards) {
          const notObject = JSON.parse(failure({ iface: name, member: m.name }, 'The attribute value is not an object'));
          incumbentSetters.push(`    ${key}(incumbent, v) { const object = ${slotRead ?? getStep(setterSelf)}; if (!isObject(object)) throw new TypeError(${JSON.stringify(notObject)}); putForward(object, '${forwards.rhs.value}', v, incumbent); }`);
        } else if (!m.readonly && !reflection && !eventSlot && !observed && !ceReactionsOf(m) && !enums.has(m.idlType.idlType)) {
          const v = conversion(m.idlType, 'v', { iface: name, member: m.name }, checks);
          incumbentSetters.push(`    ${key}(incumbent, v) { ${setStep(setterSelf, `${v}, incumbent`)}; }`);
        } else {
          throw new Error(`${label}: an \`incumbent\` attribute of no plain setter is not generated yet`);
        }
      } else if (forwards) {
        // [PutForwards=x] (Web IDL §3.7.6): a write to the attribute is a write of `x` on the object it answers
        // (`el.classList = 'a b'` sets the list's `value`).
        // (…the object no object — a document's `location` with no window — a TypeError)
        const target = forwards.rhs.value;
        const notObject = JSON.parse(failure({ iface: name, member: m.name }, 'The attribute value is not an object'));
        out.push(`    set ${key}(v) { const object = ${slotRead ?? getStep(setterSelf)}; if (!isObject(object)) throw new TypeError(${JSON.stringify(notObject)}); object.${target} = v; }`);
      } else if ((m.extAttrs || []).some((e) => e.name === 'Replaceable')) {
        // [Replaceable] (Web IDL §3.7.6): a write to the read-only attribute replaces it with a data property of the
        // object — a page's `innerWidth = 1024` keeps its own value, and the attribute is gone for it
        out.push(`    set ${key}(v) { const self = ${setterSelf}; objectDefineProperty(self, '${m.name}', { __proto__: null, value: v, writable: true, enumerable: true, configurable: true }); }`);
      } else if ((m.extAttrs || []).some((e) => e.name === 'LegacyLenientSetter')) {
        // [LegacyLenientSetter] (Web IDL §3.4.2): a read-only attribute with a setter that does nothing — but check its
        // `this` — so a page's own assignment to it (an old polyfill's) is no error
        out.push(`    set ${key}(v) { ${setterSelf}; }`);
      } else if (!m.readonly && enums.has(m.idlType.idlType)) {
        // (…an enumeration's: a string it has not is ignored, not an error — Web IDL §3.7.6)
        const value = `enumValue(v, ${JSON.stringify(enums.get(m.idlType.idlType))}, ${failure({ iface: name, member: m.name })})`;
        const v = m.idlType.nullable ? `${nullish('v')} ? null : ${value}` : value;
        out.push(`    set ${key}(v) { const self = ${setterSelf}; const value = ${v}; if (value !== undefined) { ${withCEReactions(m, `${setStep('self', 'value')};`)} } }`);
      } else if (!m.readonly && eventSlot) {
        out.push(`    set ${key}(v) { ${setterSelf}.${slot} = ${conversion(m.idlType, 'v', { iface: name, member: m.name }, checks)}; }`);
      } else if (!m.readonly && observed) {
        const v = conversion(m.idlType, 'v', { iface: name, member: m.name }, checks);
        out.push(`    set ${key}(v) { const self = ${setterSelf}; const values = ${v}; ${withCEReactions(m, `replaceObservableArray(impl.observe_${m.name}, self, values);`)} }`);
      } else if (!m.readonly && reflection) {
        const v = conversion(m.idlType, 'v', { iface: name, member: m.name }, checks);
        out.push(`    set ${key}(v) { const self = ${setterSelf}; v = ${v}; ${withCEReactions(m, `${reflection.set};`)} }`);
      } else if (!m.readonly) {
        const v = conversion(m.idlType, 'v', { iface: name, member: m.name }, checks);
        out.push(`    set ${key}(v) { ${ceReactionsOf(m) ? `const self = ${setterSelf}; const value = ${v}; ${withCEReactions(m, `${setStep('self', 'value')};`)}` : `${setStep(setterSelf, v)};`} }`);
      }
      continue;
    }
    if (m.type === 'operation') {
      // (…a special operation the object's legacy platform object steps — `legacyKind` — and, one with a name, an ordinary
      // operation too: Storage's getItem / setItem / removeItem, HTMLCollection's item / namedItem)
      const special = ['getter', 'setter', 'deleter'].includes(m.special) && !Object.hasOwn(options.notSpecial || {}, m.name);
      // (…an indexed getter of its own the one its @@iterator walks: an anonymous one's steps `getter`, DataTransferItemList's)
      if (special && m.special === 'getter' && m.arguments[0].idlType.idlType === 'unsigned long') indexed = m.name || 'getter';
      if (special && !m.name) continue;
      if (m.special === 'static') {
        // (…a static operation the interface object's own, of no object: `DeviceMotionEvent.requestPermission()`)
        if (!options.install && !options.event) throw new Error(`${label}: a static operation of an interface the binding makes is not generated yet`);
        if (statics.some((line) => line.startsWith(`    ${m.name}(`))) continue;
        // (…its implementation `static_<name>` where an object's member has the name: Response's json())
        const shared = memberList.some((o) => o.name === m.name && o.special !== 'static');
        statics.push(`    ${operation(name, m, checks, () => 'null', shared ? `static_${m.name}` : m.name)}`);
        continue;
      }
      if (m.special === 'stringifier') {
        // (…`stringifier;`: a toString the implementation's `stringify` answers — Range's text)
        if (m.name || m.arguments.length) throw new Error(`${label}: only an anonymous stringifier operation is generated`);
        body.push(`    toString() { return impl.stringify(${self}); }`);
        stringifier = 'toString';
        continue;
      }
      if ((m.extAttrs || []).some((e) => e.name === 'Default')) {
        // [Default] toJSON (Web IDL "default toJSON steps"): an object of the interface's regular attributes, each its
        // getter's value — an interface type's the object, which JSON.stringify asks its own toJSON
        if (m.name !== 'toJSON') throw new Error(`${label}: only a [Default] toJSON is generated`);
        // (…every inherited interface's with a [Default] toJSON first, the topmost first — "collect attribute values of
        // an inheritance stack" — each read by its own getter, as the install found it)
        const stack = [];
        for (let d = definitions.get(def.inheritance); d; d = definitions.get(d.inheritance)) {
          if (d.members.some((x) => x.name === 'toJSON' && (x.extAttrs || []).some((e) => e.name === 'Default'))) stack.unshift(d);
        }
        if (stack.length && !options.install) throw new Error(`${label}: an inherited [Default] toJSON of an interface the binding makes is not generated yet`);
        const regular = (list) => list.filter((a) => a.type === 'attribute' && (!a.special || a.special === 'inherit') && !EVENT_HANDLER_TYPES.has(a.idlType.idlType));
        const inherited = stack.flatMap((d) => {
          const o = interfaceOptions(d.name);
          return regular(membersOf(d, o.omit, o.omitMembers)).map((a) => a.name);
        });
        if (inherited.length) preamble.push(`  const inheritedJSON = defaultJSONOf(objectGetPrototypeOf(${classOf ? name : 'iface'}.prototype), ${JSON.stringify(inherited)});`);
        const attrs = regular(memberList);
        members.push('toJSON');
        const own = attrs.map((a) => {
          const slot = slotOfAttribute.get(a.name);
          const value = slot ? `${options.install ? `thisOf(self, '${name}')` : 'self'}.${slot}` : `impl.get_${a.name}(self)`;
          // (…one exposed in a Window alone none of a worker's, whose prototype has it no more)
          return windowOnlyMembers[name]?.includes(a.name) ? `...('${a.name}' in self && { ${a.name}: ${value} })` : `${a.name}: ${value}`;
        });
        body.push(`    toJSON() { const self = ${self}; return { ${(inherited.length ? ['...inheritedJSON(self)'] : []).concat(own).join(', ')} }; }`);
        continue;
      }
      if (!special && m.special && !Object.hasOwn(options.notSpecial || {}, m.name)) throw new Error(`${label}: a ${m.special} operation is not generated yet`);
      if (!m.name) throw new Error(`${label}: an anonymous operation is not generated yet`);
      // (…an overloaded one written once, where its first overload stands)
      if (members.includes(m.name)) continue;
      members.push(m.name);
      const group = memberList.filter((o) => o.type === 'operation' && o.name === m.name && o.special !== 'static');
      // (…[LegacyUnforgeable] an own property of each object, as an attribute's: Location's assign / replace / reload)
      const out = (m.extAttrs || []).some((e) => e.name === 'LegacyUnforgeable') ? unforgeables : body;
      const steps = options.event && /^init[A-Z]/.test(m.name) ? eventInitSteps(def, m, memberList) : undefined;
      if (takesIncumbent(m, label, out)) {
        if (group.length > 1 || m.arguments.some((a) => a.optional || a.variadic) || promiseOf(m) || ceReactionsOf(m)) {
          throw new Error(`${label}: an \`incumbent\` operation of other than required arguments is not generated yet`);
        }
        incumbentOperations.push(m.name);
        out.push(`    ${operation(name, m, checks, operationSelf, m.name, undefined, true)}`);
        continue;
      }
      out.push(`    ${group.length > 1 ? overloadedOperation(name, group, checks, operationSelf) : operation(name, m, checks, operationSelf, m.name, steps)}`);
      continue;
    }
    throw new Error(`${label}: a ${m.type} member is not generated yet`);
  }
  // (…and an integer-typed `length` beside it, which the exotic object's indices and its @@iterator read — Web IDL §3.9,
  // §3.7.10)
  const lengthAttr = indexed && def.members.find((m) => m.type === 'attribute' && m.name === 'length');
  if (indexed && !(lengthAttr && /^(?:unsigned )?(?:short|long|long long)$/.test(lengthAttr.idlType.idlType))) {
    throw new Error(`${name}: an indexed getter with no integer-typed \`length\` is not generated yet`);
  }
  if (stringifier && stringifier !== 'toString') stringifierOut.push(`    toString() { return impl.get_${stringifier}(${selfCheck()}); }`);
  if (isLazy(def)) {
    LAZY_INTERFACE_OBJECTS.set(name, {
      parent: def.inheritance ?? null,
      length: constructors.length ? Math.min(...constructors.map(requiredArguments)) : 0,
      constants: constants.map(([n]) => n),
      statics: [...new Set(memberList.filter((m) => m.special === 'static').map((m) => m.name))]
    });
  }
  if (options.event) return eventInterface(def, options.event, { memberList, body, statics, unforgeables, checks, constants, constructors });
  const enumerated = JSON.stringify([...new Set(members)].concat(stringifier ? ['toString'] : []));
  // (…its objects legacy platform objects where it supports indexed or named properties: `legacy<Name>(impl)`, which the
  // binding makes them by where it makes them, and the hand-written class that makes them otherwise)
  const legacy = legacyKind(def, options);
  if (valueIterator && !indexed) throw new Error(`${name}: a value iterator with no indexed getter is not generated yet`);
  if (options.install) {
    // (…an indexed getter's @@iterator, %Array.prototype.values% over the integer `length` checked above, the
    // interface's; and a value iterator's members %Array.prototype%'s, NodeList's)
    if (setlike) setlike.declared = memberList.filter((o) => o.type === 'operation' && ['add', 'delete', 'clear'].includes(o.name)).map((o) => o.name);
    if (maplike) maplike.declared = memberList.filter((o) => o.type === 'operation' && ['set', 'delete', 'clear'].includes(o.name)).map((o) => o.name);
    const installed = installInterface(def, classOf ? name : 'iface', classOf !== null, { body, statics, unforgeables, incumbentSetters, incumbentOperations, checks, unscopables, constructors, constants, handlers, lenientHandlers, pairIterator, setlike, maplike, preamble, indexed, valueIterator, namedProperties: globalNamedProperties(def) });
    const made = classOf ? classOf(def, constructors, installed, checks, legacy !== null) : handWrittenClassInstall(def, constructors, installed, checks);
    return legacy ? `${legacy}\n${made}` : made;
  }
  if (unforgeables.length) throw new Error(`${name}: [LegacyUnforgeable] members of an interface the binding makes are not generated yet`);
  if (handlers.length) throw new Error(`${name}: event handlers of an interface the binding makes are not generated yet`);
  if (constructors.length) throw new Error(`${name}: a constructor is not generated yet`);

  const lines = [];
  lines.push(`// interface ${name} (${def.spec})`);
  lines.push(`export function define${name}(impl) {`);
  lines.push(`  const KEY = brandKey('${name}');`);
  // (…registered before the interfaces its members take are looked up: those may be its own)
  lines.push(`  registerInterface('${name}', (o) => slotsOf(o, KEY) !== undefined);`);
  for (const c of checks) lines.push(`  const IS_${c} = interfaceCheck('${c}');`);
  lines.push(`  // (…made by the platform alone: the interface has no constructor)`);
  // (…a key its name: `eventInterface`)
  lines.push(`  const ${name} = ({ ${name}: class {`);
  // (…its state's arguments by position: no array to make per object, no spread to run a page's iterator)
  lines.push(`    constructor(${parameterList(['platform', 'a', 'b', 'c', 'd', 'e', 'f'], 0)}) {`);
  lines.push(`      constructedBy(PLATFORM, platform, '${name}');`);
  lines.push(`      impl.init(makeSlots(this, KEY), a, b, c, d, e, f);`);
  lines.push(`    }`);
  lines.push(...body);
  lines.push(`  } }).${name};`);
  if (constants.length) {
    const list = JSON.stringify(constants.map(([n]) => n));
    lines.push(`  defineConstants(${name}, ${list}, [${constants.map(([, v]) => v).join(', ')}]);`);
    lines.push(`  defineConstants(${name}.prototype, ${list}, [${constants.map(([, v]) => v).join(', ')}]);`);
  }
  lines.push(`  defineClassString(${name}.prototype, '${name}');`);
  lines.push(`  enumerable(${name}.prototype, ${enumerated});`);
  if (unscopables.length) lines.push(`  defineUnscopables(${name}.prototype, ${JSON.stringify(unscopables)});`);
  if (valueIterator) {
    lines.push(`  defineValueIterator(${name}.prototype);`);
  } else if (indexed) {
    lines.push(`  defineIndexedIterator(${name}.prototype);`);
  }
  // …and its objects, as the platform makes them (`create(a, …)`, each `init`'s state by position), a legacy platform
  // object of its slots where it supports indexed or named properties.
  const made = `new ${name}(PLATFORM, a, b, c, d, e, f)`;
  if (legacy) lines.push(`  const legacyObject = legacy${name}(impl);`);
  const make = options.nativeIndexed
    ? `{ const s = nativeIndexedObject(${name}.prototype, KEY, (s, i) => impl.${indexed}(s, i), (s) => impl.get_length(s)); impl.init(s, a, b, c, d, e, f); return s.owner; }`
    : legacy
      ? `{ const o = ${made}; return legacyObject(o, slotsOf(o, KEY)); }`
      : made;
  if (!options.asAsked) lines.push(`  exposeInterface('${name}', ${name});`);
  lines.push(`  return { interface: ${name}, create: (a, b, c, d, e, f) => ${make} };`);
  lines.push(`}`);
  return legacy ? `${legacy}\n${lines.join('\n')}` : lines.join('\n');
}

// A namespace (Web IDL §3.13): its operations — and its attributes' getters — generated in a class of their own — no `this`
// checked, none handed to the implementation — then put on the namespace object as enumerable properties (`exposeNamespace`), which is the
// global's own property of its name, as an interface object is; an overloaded one resolved as an interface's is, each
// overload its own implementation.
function generateNamespace(def, options) {
  const name = def.name, body = [], checks = new Set(), done = new Set();
  // (…an unconverted argument's operation and the argument themselves webidl2's, whose members are getters of their
  // prototypes': each overridden on an object that inherits the rest from it)
  const unconverted = new Set(Object.keys(options.unconverted || {}));
  const overriding = (o, own) => Object.create(o, Object.fromEntries(Object.entries(own).map(([k, value]) => [k, { value }])));
  const asAny = (a) => overriding(a, { idlType: overriding(a.idlType, { idlType: 'any', generic: '', nullable: false, union: false }) });
  const memberList = membersOf(def, options.omit, options.omitMembers).map((m) => {
    if (m.type !== 'operation' || !m.arguments.some((a) => unconverted.has(`${m.name}.${a.name}`))) return m;
    return overriding(m, {
      arguments: m.arguments.map((a) => (unconverted.delete(`${m.name}.${a.name}`) ? asAny(a) : a))
    });
  });
  // (…the operations of a partial's that are one step of the implementation, by their names)
  const shared = new Map(Object.entries(options.steps || {}).flatMap(([partial, step]) =>
    (additions.get(name) || []).filter((a) => a.partial === partial).flatMap((a) => a.def.members.map((m) => [m.name, step]))));
  if (unconverted.size) throw new Error(`${name}: no argument ${[...unconverted].join(', ')} to leave unconverted`);
  for (const m of memberList) {
    const label = `${name}.${m.name || m.type}`;
    if (m.type === 'attribute' && m.readonly) {
      body.push(`    get ${m.name}() { return impl.get_${m.name}(); }`);
      continue;
    }
    if (m.type !== 'operation' || m.special) throw new Error(`${label}: a namespace's ${m.special || m.type} is not generated yet`);
    if (done.has(m.name)) continue;
    done.add(m.name);
    const group = memberList.filter((o) => o.type === 'operation' && o.name === m.name);
    const steps = (converted) => (shared.has(m.name) ? `return impl.${shared.get(m.name)}('${m.name}', ${converted.join(', ')});` : `return impl.${m.name}(${converted.join(', ')});`);
    body.push(`    ${group.length > 1 ? overloadedOperation(name, group, checks, null) : operation(name, m, checks, null, m.name, steps)}`);
  }
  const proto = { undefined: 'objectPrototype', 'empty object': 'objectCreate(objectPrototype)' }[options.prototype];
  if (!proto) throw new Error(`${name}: no namespace prototype ${options.prototype}`);
  const fn = `define${name[0].toUpperCase()}${name.slice(1)}Namespace`;
  return [
    `// namespace ${name} (${def.spec})`,
    `export function ${fn}(impl) {`,
    ...[...checks].map((c) => `  const IS_${c} = interfaceCheck('${c}');`),
    `  class Members {`,
    ...body,
    `  }`,
    `  return ${options.asAsked ? 'makeNamespace' : 'exposeNamespace'}('${name}', Members.prototype, ${proto});`,
    `}`
  ].join('\n');
}

// An interface's members, its class made: generated in a class of their own, then put on the prototype of the class whose
// name the binding has it by, `iface` — their names, lengths and conversions IDL's, enumerable; the interface object's
// `length` its constructor's required arguments; its class string and @@unscopables. The statements that do it (`lines`,
// those that make what they close over first), in the function that makes the class (`shellClass`, `onlyClass`, …) or, for
// a hand-written class, in one handed it (`handWrittenClassInstall`) — and what they leave to define (`defines`, none: null):
// its [LegacyUnforgeable] members, own properties of each object, by a function its constructor calls on one;
// a [Global] interface's (Window's), on the global object itself (Web IDL §3.7.5), its [LegacyUnforgeable] ones too,
// by two functions called on a global: its members (configurable, made once where the
// snapshot is, which a realm made from it has already), and its [LegacyUnforgeable] ones, as each realm is made.
// The event handler IDL attributes each installed interface has, by its name — the elements' the engine's table of
// event handler content attributes is made from (`rustSource`).
const EVENT_HANDLERS_OF = new Map();
const isPairIterable = (m) => m.type === 'iterable' && m.idlType.length === 2;
function isGlobal(def) { return (def.extAttrs || []).some((e) => e.name === 'Global'); }
function installInterface(def, iface, inClass, { body, statics, unforgeables, incumbentSetters, incumbentOperations, unscopables, constructors, constants, handlers, lenientHandlers, pairIterator, setlike, maplike, preamble, indexed, valueIterator, namedProperties }) {
  const name = def.name;
  EVENT_HANDLERS_OF.set(name, handlers);
  const global = isGlobal(def);
  const holder = global ? 'members' : `${iface}.prototype`;
  const length = constructors.length ? Math.min(...constructors.map(requiredArguments)) : 0;
  const lines = [...preamble];
  if (global) lines.push(`  const members = {};`);
  // (…in the class itself where the binding makes it, `classFunction`)
  const own = inClass && !global ? body : [];
  if (own.length) lines.push(`  enumerableMembers(${holder});`);
  else if (body.length) lines.push(`  class Members {`, ...body, `  }`, `  installMembers(${holder}, Members.prototype);`);
  if (statics.length) lines.push(`  class Statics {`, ...statics, `  }`, `  installMembers(${iface}, Statics.prototype);`);
  if (handlers.length) lines.push(`  impl.installEventHandlers(${holder}, ${JSON.stringify(handlers)}, ${selfTest(interfaceOptions(name))}${lenientHandlers.length ? `, ${JSON.stringify(lenientHandlers)}` : ''});`);
  if (pairIterator) lines.push(`  definePairIterator(${iface}.prototype, '${name}', impl.pairAt ?? ((self, i) => listAt(impl.pairs(self), i)), IS_SELF);`);
  if (valueIterator) lines.push(`  defineValueIterator(${iface}.prototype);`);
  else if (indexed) lines.push(`  defineIndexedIterator(${iface}.prototype);`);
  if (setlike) {
    const own = setlike.readonly ? [] : ['add', 'delete', 'clear'].filter((n) => !setlike.declared.includes(n));
    lines.push(`  defineSetlike(${iface}.prototype, '${name}', (self) => impl.setOf(self), IS_SELF, ${own.length ? JSON.stringify(own) : 'NO_ARGUMENTS'}, ${setlike.convert}, impl.setChanged);`);
  }
  if (maplike) {
    const own = maplike.readonly ? [] : ['set', 'delete', 'clear'].filter((n) => !maplike.declared.includes(n));
    lines.push(`  defineMaplike(${iface}.prototype, '${name}', (self) => impl.mapOf(self), IS_SELF, ${own.length ? JSON.stringify(own) : 'NO_ARGUMENTS'}, ${maplike.keys}, ${maplike.value}, impl.mapRemoved);`);
  }
  if (constants.length) {
    const list = JSON.stringify(constants.map(([n]) => n));
    lines.push(`  defineConstants(${iface}, ${list}, [${constants.map(([, v]) => v).join(', ')}]);`);
    lines.push(`  defineConstants(${iface}.prototype, ${list}, [${constants.map(([, v]) => v).join(', ')}]);`);
  }
  // (…each its class's own already where the binding makes it, but for a constructor of required arguments: `classFunction`)
  if (!inClass || length) lines.push(`  defineLength(${iface}, ${length});`);
  if (!inClass) lines.push(`  defineName(${iface}, '${name}');`);
  lines.push(`  defineClassString(${iface}.prototype, '${name}');`);
  if (unscopables.length) lines.push(`  defineUnscopables(${iface}.prototype, ${JSON.stringify(unscopables)});`);
  // (…the global's property of its name: an element interface's the realm's to define, as it makes it or as a page first
  // reads it — `defineElementInterfaces`, `installLazyInterfaces` — and a [Global] interface's its global's)
  if (!global && !isElementInterface(def) && !interfaceOptions(name).asAsked) lines.push(`  exposeInterface('${name}', ${iface});`);
  if (unforgeables.length) lines.push(`  class Unforgeables {`, ...unforgeables, `  }`);
  if (incumbentSetters.length) lines.push(`  class IncumbentSetters {`, ...incumbentSetters, `  }`);
  const defineUnforgeables = !unforgeables.length ? '() => {}'
    : !incumbentSetters.length && !incumbentOperations.length ? 'unforgeableMembers(Unforgeables.prototype)'
    : `unforgeableMembers(Unforgeables.prototype, ${[incumbentSetters.length ? 'IncumbentSetters.prototype' : 'null', ...(incumbentOperations.length ? [JSON.stringify(incumbentOperations)] : [])].join(', ')})`;
  let defines = unforgeables.length ? defineUnforgeables : null;
  if (global) {
    // (…each of no prototype: nothing a page put on Object.prototype is read off it as it defines them)
    lines.push(`  const descriptors = objectGetOwnPropertyDescriptors(members);`);
    lines.push(`  for (let i = 0, keys = reflectOwnKeys(descriptors); i < keys.length; i++) objectSetPrototypeOf(descriptors[keys[i]], null);`);
    defines = [
      `{`,
      `    names: objectKeys(descriptors),`,
      `    defineMembers: (global) => objectDefineProperties(global, descriptors),`,
      `    defineUnforgeables: ${defineUnforgeables}${namedProperties ? ',' : ''}`,
      ...(namedProperties ? [`    namedPropertiesObject: ${namedProperties}`] : []),
      `  }`
    ].join('\n');
  }
  return { lines, defines, own };
}
// …and the interface tests they ask of an object: one for each interface of `checks`, and its own brand's where a member
// asks it (none of an interface whose members read their slots — `thisOf`).
function interfaceTests(name, checks, lines) {
  return [
    ...(lines.some((l) => l.includes('IS_SELF')) ? [`  const IS_SELF = interfaceCheck('${name}');`] : []),
    ...(lines.some((l) => l.includes('IS_ACCESSIBLE')) ? [`  const IS_ACCESSIBLE = accessibleCheck('${name}');`] : []),
    ...[...checks].map((c) => `  const IS_${c} = interfaceCheck('${c}');`)
  ];
}
// What the interface objects of those made as they are asked for are told by, before their classes are made
// (interface-objects.js), by name.
const LAZY_INTERFACE_OBJECTS = new Map();
const listOrNone = (names) => (names.length ? JSON.stringify(names) : 'NO_ARGUMENTS');
const isLazy = (def) => !!(interfaceOptions(def.name).asAsked || interfaceOptions(def.name).objectAsAsked) || inheritsSVGElement(def);
// How a generated interface is announced in the file.
const announced = (def) => `// interface ${def.name}${def.inheritance ? ` : ${def.inheritance}` : ''} (${def.spec})`;

// A hand-written class's: `install<Name>(iface, impl)`, which answers what is left to define, and its constructor's
// arguments converted as Web IDL's constructor steps would (Chrome's messages) — `convert<Name>Arguments(p0, …)`.
function handWrittenClassInstall(def, constructors, { lines, defines }, checks) {
  const name = def.name;
  if (constructors.length > 1) throw new Error(`${name}: an overloaded constructor of a hand-written class is not generated yet`);
  const parts = [];
  if (constructors.length && constructors[0].arguments.length) {
    const converting = new Set();
    if (requiredArguments(constructors[0])) throw new Error(`${name}: a hand-written class's constructor with a required argument is not generated yet`);
    const steps = constructorSteps(name, constructors, converting, (converted) => [`return [${converted.join(', ')}];`]);
    parts.push(`export function convert${name}Arguments(${positional(constructors[0].arguments.length).join(', ')}) {`, ...interfaceTests(name, converting, steps), ...steps.map((l) => `  ${l}`), `}`, '');
  }
  parts.push(
    `${announced(def)}, installed on the class that makes its objects`,
    `export function install${name}(iface, impl) {`,
    ...interfaceTests(name, checks, lines),
    ...lines,
    ...(defines ? [`  return ${defines};`] : []),
    `}`
  );
  return parts.join('\n');
}

// Whether `def` is an element interface — one that inherits Element — whose interface object the binding makes
// (`elementClass`), every one of them in the order they inherit (`defineElementInterfaces`).
// …of which SVGElement's descendants are made as a realm first needs one — an element of it made, its interface object
// asked for what the class has (interface-objects.js) — rather than into every realm: a realm's cost is the objects it is
// made with (the snapshot's context deserialized, a function each its own), and seventy-odd interfaces a page with no SVG
// never reads, and their functions, were three percent of a visit.
function inheritsSVGElement(def) {
  for (let p = definitions.get(def.inheritance); p; p = definitions.get(p.inheritance)) if (p.name === 'SVGElement') return true;
  return false;
}
function isElementInterface(def) {
  for (let d = definitions.get(def.inheritance); d; d = definitions.get(d.inheritance)) if (d.name === 'Element') return true;
  return false;
}
// An element interface's interface object: a class whose constructor is HTML's HTML element constructor where its IDL
// says [HTMLConstructor] — `construct(active, newTarget)`, the active function object the class — and throws otherwise
// (an element of it the platform's alone to make: Element's constructor, past the interfaces'); chained to the
// interface it inherits, its members installed.
function elementClass(def, constructors, installed, checks) {
  const name = def.name;
  const [ctor] = constructors;
  if (constructors.length > 1 || (ctor && !(ctor.extAttrs || []).some((e) => e.name === 'HTMLConstructor'))) {
    throw new Error(`${name}: an element interface's constructor that is no [HTMLConstructor] is not generated yet`);
  }
  const steps = ctor ? `return construct(${name}, new.target);` : `throw new TypeError("Failed to construct '${name}': Illegal constructor");`;
  return classFunction(def, 'Parent, construct, impl', [], 0, [steps], { ...installed, lines: [...installed.lines, ...legacyFactories(def, checks)] }, checks);
}
// Its legacy factory functions (Web IDL §3.7.2; webidl.js `defineLegacyFactoryFunction`), whose object
// `impl.construct_<Name>(…)` makes of its arguments, converted as a constructor's.
const factoriesOf = (def) => (def.extAttrs || []).filter((e) => e.name === 'LegacyFactoryFunction');
function legacyFactories(def, checks) {
  return factoriesOf(def).flatMap((factory) => {
    const name = factory.rhs.value;
    const steps = constructorSteps(name, [{ arguments: factory.arguments }], checks, (converted) => [`return impl.construct_${name}(${converted.join(', ')});`]);
    return [`  defineLegacyFactoryFunction('${name}', ${requiredArguments(factory)}, ${def.name}.prototype, function (${parameterList(positional(factory.arguments.length), 0)}) {`, ...steps.map((l) => `    ${l}`), `  });`];
  });
}
// What an interface's class extends: the class of the interface it inherits, whose [[Prototype]]s are the class's own as
// it is made (Web IDL §3.7.1, §3.7.3), or `Object` (`rootInterface`) — so that `new` makes no object ahead of the
// constructor's body, which calls no `super`: a page's change of an interface object's [[Prototype]] gets nothing of what
// `super` would have passed — PLATFORM — and no call, and `new` works whatever is there. (Its object is `new.target`'s, a
// page's own subclass's as any class's.)
const heritage = (def) => (def.inheritance ? 'Parent' : 'Object');
// The function that makes an interface's class, `define<Name>(…)`: the class (`heritage`), of its constructor's statements
// `steps` and its members (`own`), which `lines` make enumerable with the rest they install (`installInterface`); and it,
// or `{ iface, members }` where those leave something to define. `before`, what is to be there ahead of it, its brand's
// registration first. The constructor has `count` positional parameters and a `length` of 0, which `defineLength` corrects.
function classFunction(def, parameters, before, count, steps, { lines, defines, own }, checks) {
  const name = def.name;
  return [
    announced(def),
    `export function define${name}(${parameters}) {`,
    ...before,
    ...interfaceTests(name, checks, [...own, ...lines]),
    `  const ${name} = ({ ${name}: class extends ${heritage(def)} {`,
    `    constructor(${parameterList(positional(count), 0)}) {`,
    ...steps.map((l) => `      ${l}`),
    `    }`,
    ...own,
    `  } }).${name};`,
    ...(def.inheritance ? [] : [`  rootInterface(${name});`]),
    ...(isGlobal(def) ? [`  exposeInterface('${name}', ${name});`] : []),
    ...lines,
    `  return ${defines ? `{ iface: ${name}, members: ${defines} }` : name};`,
    `}`
  ].join('\n');
}

// A `classOnly` interface's class: one no object is constructed of, its objects the hand-written code's (see `classOnly`) —
// a [Global] interface's exposed as its global is made of it, which its install leaves to it: a worker's kind's alone of
// the three a worker realm may be.
function onlyClass(def, constructors, installed, checks) {
  const name = def.name;
  if (constructors.length) throw new Error(`${name}: a classOnly interface with a constructor is not generated yet`);
  return classFunction(def, `${def.inheritance ? 'Parent, ' : ''}impl`, [], 0, [`throw new TypeError("Failed to construct '${name}': Illegal constructor");`], installed, checks);
}

// A `made` interface's class: a script's construction converts its arguments and hands them to `impl.construct`, which
// makes the object of `new.target`.
function madeClass(def, constructors, installed, checks) {
  const name = def.name;
  if (!constructors.length) throw new Error(`${name}: a \`made\` interface with no constructor is a classOnly one`);
  const steps = constructorSteps(name, constructors, checks, (converted, overload) => [`return impl.construct${overload}(${['new.target', ...converted].join(', ')});`]);
  return classFunction(def, `${def.inheritance ? 'Parent, ' : ''}impl`, [`  registerInterface('${name}', impl.brand);`], longest(constructors), steps, installed, checks);
}

// A constructor's statements: its arguments counted and converted, as Web IDL's constructor steps have them (Chrome's
// messages), and handed to `call(converted, overload)`, whose statements return — `overload` '' for a lone constructor; for
// each of an overloaded one's (Web IDL §3.6 overload resolution, as an overloaded operation's) its arguments' names, `_sw_sh_settings`.
const requiredArguments = (m) => m.arguments.filter((a) => !a.optional && !a.variadic).length;
const longest = (constructors) => Math.max(0, ...constructors.map((m) => m.arguments.filter((a) => !a.variadic).length));
function constructorSteps(name, constructors, checks, call) {
  const failed = `Failed to construct '${name}': `;
  const counted = (n) => (n ? [`if (arguments.length < ${n}) throw new TypeError(${JSON.stringify(`${failed}${n} argument${n === 1 ? '' : 's'} required, but only `)} + arguments.length + ' present.');`] : []);
  const converted = (m) => convertArguments(name, m, checks, byPosition);
  if (constructors.length === 1) return [...counted(requiredArguments(constructors[0])), ...call(converted(constructors[0]), '')];
  const overloads = overloadsOf(name, 'constructor', constructors);
  const overloadCall = (m) => {
    const statements = call(converted(m), `_${m.arguments.map((a) => a.name).join('_') || 'none'}`);
    return statements.length === 1 ? statements[0] : `{ ${statements.join(' ')} }`;
  };
  return [...counted(overloads.required), ...overloadSwitch(name, 'constructor', overloads, checks, overloadCall, failed)];
}

// A shell's class: its object's slots one record, filled by the implementation (see `shell`).
function shellClass(def, constructors, installed, checks, legacy) {
  const name = def.name;
  // (…the interfaces it inherits that are shells too, the topmost first: the record stamped by that one's brand)
  const chain = [];
  for (let d = def; d && interfaceOptions(d.name).shell; d = definitions.get(d.inheritance)) chain.unshift(d.name);
  const iterable = chain.some((n) => definitions.get(n).members.some(isPairIterable));
  const { platform, record } = interfaceOptions(name);
  const before = [
    `  checkPlatformSteps('${name}', impl, ${platform}${record ? ', true' : ''});`,
    `  registerInterface('${name}', (o) => slotsOf(o, '${name}') !== undefined);`,
    ...(legacy ? [`  const legacyObject = legacy${name}(impl);`] : [])
  ];
  // (…its object made after its arguments are converted: webidl.js `createObject`; `slots.owner` what it answers, a Proxy
  // of it where its `init` made one)
  // (…a legacy platform object made of it, its slots' owner then, before its `init` sees them)
  const made = [
    `const slots = ${iterable ? 'makeIterableSlots' : 'makeSlots'}(createObject(new.target), '${chain[0]}'${record ? ', impl.record()' : ''});`,
    ...chain.slice(1).map((n) => `slots.${n} = true;`),
    ...(legacy ? [`legacyObject(slots.owner);`] : [])
  ];
  // (…a script's construction, in an `if` where the platform has one of its own too)
  const scripted = constructors.length ? constructorSteps(name, constructors, checks, (converted, overload) => [
    ...converted.map((value, i) => `const a${i} = ${value};`),
    ...made,
    `impl.construct${overload}(${['slots', ...converted.map((_, i) => `a${i}`)].join(', ')});`,
    `return slots.owner;`
  ]) : [];
  const platformArguments = ['slots', ...positional((platform ?? 0) + 1).slice(1)].join(', ');
  const constructed = [...made, ...(platform === undefined ? [] : [`impl.init(${platformArguments});`]), `return slots.owner;`];
  const steps = !constructors.length ? [`constructedBy(PLATFORM, p0, '${name}');`, ...constructed]
    : platform === undefined ? scripted
      : [`if (p0 !== PLATFORM) {`, ...scripted.map((l) => `  ${l}`), `}`, ...constructed];
  const count = Math.max(longest(constructors), platform === undefined && constructors.length ? 0 : (platform ?? 0) + 1);
  return classFunction(def, `${def.inheritance ? 'Parent, ' : ''}impl`, before, count, steps, installed, checks);
}

// An event interface: its class, its members in it, enumerable, chained to the class of the interface it inherits by its
// [[Prototype]]s alone — no `super`: nothing of a page's put in that chain is ever called, with PLATFORM or
// at all, and `new` works whatever is put there; a page's own subclass is `new.target`'s, as it is of any class. Its
// arguments converted by position — no array to make per event, none whose iterator a page has replaced to walk — or
// given with PLATFORM, the engine's own making of one (`new X(PLATFORM, type, init)`, its init unconverted, as the steps
// give it — all there is of an interface with no constructor). Its state one record, every interface's of the event in
// one (event-state.js, whose `EventState` the root's is), which a member reads: an attribute one slot read, no call of an
// implementation. `fill<Name>`, each interface's part of a constructor, adds to it its brand, which tells its objects
// apart, and each attribute what its init's member of the name gave — a FrozenArray a frozen copy of the sequence.
function eventInterface(def, { init, slots = {}, steps = [] }, { memberList, body, statics, unforgeables, checks, constants, constructors }) {
  const name = def.name;
  if (constructors.length > 1) throw new Error(`${name}: an overloaded event constructor is not generated yet`);
  const [ctor] = constructors;
  if (ctor && ctor.arguments.length !== 2) throw new Error(`${name}: an event constructor of other than a type and an init is not generated yet`);
  if (unforgeables.length && def.inheritance) throw new Error(`${name}: [LegacyUnforgeable] members of other than the root event interface are not generated yet`);
  const required = ctor ? ctor.arguments.filter((a) => !a.optional).length : 0;
  const converted = ctor ? convertArguments(name, ctor, checks, (a, i) => ['type', 'init'][i]) : [];
  const given = new Map();
  for (let d = ctor && dictionaries.get(ctor.arguments[1].idlType.idlType); d; d = d.inheritance && dictionaries.get(d.inheritance)) {
    for (const m of dictionaryMembers(d)) given.set(m.name, m);
  }
  // (…any string type another's: InputEvent's `data` a USVString, its init's a DOMString; and nullable or not, whose
  // init then may give null: GamepadEvent's)
  const typeOfSlot = (t) => typeName(t).replace(/^FrozenArray</, 'sequence<').replace(/\b(?:USVString|CSSOMString)\b/g, 'DOMString').replace(/\?$/, '');
  const filled = (a) => {
    const member = given.get(a.name);
    if (ctor && !member) throw new Error(`${name}.${a.name}: its init has no such member — \`event\` says what it is`);
    if (member && typeOfSlot(member.idlType) !== typeOfSlot(a.idlType)) {
      throw new Error(`${name}.${a.name}: a ${typeName(a.idlType)} its init gives as a ${typeName(member.idlType)} — \`event\` says what it is`);
    }
    return `  state.${a.name} = ${a.idlType.generic === 'FrozenArray' ? `frozenCopy(init.${a.name})` : `init.${a.name}`};`;
  };
  // (…the interfaces it inherits, the topmost first — the root's state made first — itself the last)
  const chain = [];
  for (let d = def; d.inheritance; d = definitions.get(d.inheritance)) chain.unshift(d.name);
  const lines = [`// interface ${name}${def.inheritance ? ` : ${def.inheritance}` : ''} (${def.spec}), an event`];
  if (def.inheritance) {
    if (init) lines.push(`let ${name}InitSteps;`);
    lines.push(`function fill${name}(state, init) {`);
    lines.push(`  state.${name} = true;`);
    for (const a of memberList) {
      if (a.type === 'attribute' && !steps.includes(a.name) && !(a.name in slots) && !init?.includes(a.name)) lines.push(filled(a));
    }
    if (init) lines.push(`  ${name}InitSteps(state, init);`);
    lines.push(`}`);
  }
  if (unforgeables.length) lines.push(`class EventUnforgeables {`, ...unforgeables, `}`, `const defineEventUnforgeables = unforgeableMembers(EventUnforgeables.prototype);`);
  lines.push(`export function define${name}(${def.inheritance ? 'Parent, ' : ''}impl) {`);
  for (const c of checks) lines.push(`  const IS_${c} = interfaceCheck('${c}');`);
  if (init) lines.push(`  ${name}InitSteps = impl.init;`);
  // (…a key its name, by which V8 names the class as esbuild's renaming of a nested `class Event` would not: its
  // constructor called with no `new`, its stack frames)
  lines.push(`  const ${name} = ({ ${name}: class extends ${heritage(def)} {`);
  lines.push(`    constructor(type, init, platformInit) {`);
  if (ctor) {
    const message = `Failed to construct '${name}': ${required} argument${required === 1 ? '' : 's'} required, but only `;
    lines.push(`      if (type === PLATFORM) {`);
    lines.push(`        type = init;`);
    lines.push(`        init = platformInit;`);
    lines.push(`      } else {`);
    lines.push(`        if (arguments.length < ${required}) throw new TypeError(${JSON.stringify(message)} + arguments.length + ' present.');`);
    lines.push(`        type = ${converted[0]};`);
    lines.push(`        init = ${converted[1]};`);
    lines.push(`      }`);
  } else {
    // (…no constructor: the platform's alone, a script's `new` none)
    lines.push(`      constructedBy(PLATFORM, type, '${name}');`);
    lines.push(`      type = init;`);
    lines.push(`      init = platformInit;`);
  }
  lines.push(`      const state = new EventState(type, init);`);
  lines.push(`      const self = createObject(new.target);`);
  lines.push(`      stampSlots(self, 'Event', state);`);
  for (const n of chain) lines.push(`      fill${n}(state, init);`);
  lines.push(`      defineEventUnforgeables(self);`);
  lines.push(`      return self;`);
  lines.push(`    }`);
  lines.push(...body);
  lines.push(`  } }).${name};`);
  if (!def.inheritance) lines.push(`  rootInterface(${name});`);
  lines.push(`  registerInterface('${name}', (o) => slotsOf(o, '${name}') !== undefined);`);
  const isUnforgeable = (m) => (m.extAttrs || []).some((e) => e.name === 'LegacyUnforgeable');
  const onPrototype = memberList.filter((m) => (m.type === 'attribute' || m.type === 'operation') && m.name && m.special !== 'static' && !isUnforgeable(m));
  lines.push(`  enumerable(${name}.prototype, ${JSON.stringify([...new Set(onPrototype.map((m) => m.name))])});`);
  if (statics.length) lines.push(`  class Statics {`, ...statics, `  }`, `  installMembers(${name}, Statics.prototype);`);
  if (constants.length) {
    const list = JSON.stringify(constants.map(([n]) => n));
    const values = `[${constants.map(([, v]) => v).join(', ')}]`;
    lines.push(`  defineConstants(${name}, ${list}, ${values});`);
    lines.push(`  defineConstants(${name}.prototype, ${list}, ${values});`);
  }
  lines.push(`  defineLength(${name}, ${required});`);
  lines.push(`  defineClassString(${name}.prototype, '${name}');`);
  if (!interfaceOptions(name).asAsked) lines.push(`  exposeInterface('${name}', ${name});`);
  lines.push(`  return ${name};`);
  lines.push(`}`);
  return lines.join('\n');
}

// An event's legacy `init…` operation, as DOM's `initEvent` and each like it are: its arguments converted; nothing
// mid-dispatch; else the event initialized (its type and two flags its first three arguments) and each other argument
// the attribute of its name, on it or an interface it inherits.
function eventInitSteps(def, m, memberList) {
  const attributeOf = (argument) => {
    const attribute = argument.name.replace(/Arg$/, '');
    for (let d = def; d; d = d.inheritance && definitions.get(d.inheritance)) {
      const o = interfaceOptions(d.name);
      const found = (d === def ? memberList : membersOf(d, o.omit, o.omitMembers)).find((a) => a.type === 'attribute' && a.name === attribute);
      if (found) return found;
    }
    throw new Error(`${def.name}.${m.name}: its argument ${argument.name} names no attribute`);
  };
  return (converted) => {
    const stores = m.arguments.slice(3).map((argument, i) => {
      const a = attributeOf(argument);
      return ` self.${a.name} = ${a.idlType.generic === 'FrozenArray' ? `frozenCopy(a${i + 3})` : `a${i + 3}`};`;
    });
    const after = interfaceOptions(def.name).event.initialized ? ' impl.initialized(self);' : '';
    return `const ${converted.map((value, i) => `a${i} = ${value}`).join(', ')}; if (self.dispatchFlag) return; initEventSteps(self, a0, a1, a2);${stores.join('')}${after}`;
  };
}

// An event handler IDL attribute's types (HTML §8.1.8.1): what it is, the same for each — its handler stored and
// called as the event loop's — the installing class's (events.js), handed the names.
const EVENT_HANDLER_TYPES = new Set(['EventHandler', 'OnErrorEventHandler', 'OnBeforeUnloadEventHandler']);

// The JS name of an argument: its IDL name, but where strict code reserves that (`interface`, `arguments`, …) or the
// generated code names something of its own by it (`self`, `impl`, a conversion it calls, … — CSSMathSum's
// constructor takes `args`).
const RESERVED = new Set([
  'self', 'impl', 'KEY', 'PLATFORM', 'x', 'v', 'callback', 'args', 'EventState', 'initEventSteps', ...RUNTIME, ...REFLECTION,
  'arguments', 'eval', 'implements', 'interface', 'let', 'package', 'private', 'protected', 'public', 'static', 'yield',
  'await', 'break', 'case', 'catch', 'class', 'const', 'continue', 'debugger', 'default', 'delete', 'do', 'else', 'enum',
  'export', 'extends', 'false', 'finally', 'for', 'function', 'if', 'import', 'in', 'instanceof', 'new', 'null',
  'return', 'super', 'switch', 'this', 'throw', 'true', 'try', 'typeof', 'var', 'void', 'while', 'with'
]);
function argName(a) {
  return RESERVED.has(a.name) || a.name.startsWith('IS_') ? `${a.name}_` : a.name;
}

// A member's steps (`steps`, statements) as [CEReactions] makes them where it has the attribute: an element queue pushed
// on the custom element reactions stack as they begin, popped as they return, and the reactions they enqueued run.
const ceReactionsOf = (m) => (m.extAttrs || []).some((e) => e.name === 'CEReactions');
function withCEReactions(m, steps) {
  return ceReactionsOf(m) ? `{ const ce = ceEnter(); try { ${steps} } finally { ceLeave(ce); } }` : steps;
}

// The call of a member's steps `step`, `args` the object (`self`) and its converted arguments: the implementation's
// `impl.<step>(self, …)`, or — an interface whose steps are its engine's (`engine`) — that engine's method, `self` the
// engine (`selfCheck`).
function stepCall(iface, step, args) {
  return interfaceOptions(iface).engine && args[0] === 'self' ? `self.${step}(${args.slice(1).join(', ')})` : `impl.${step}(${args.join(', ')})`;
}

// A function's parameters, its `length` the first `required` of them: the next has a default, past which none counts. Every
// argument has its own — `arguments[i]` of one not passed is `Object.prototype[i]`, a page's — and `arguments` tells how
// many were.
const parameterList = (names, required) => names.map((name, i) => (i === required ? `${name} = undefined` : name)).join(', ');
// …named by their positions, where the overloads or a constructor's two callers name them each in their own way.
const position = (i) => `p${i}`;
const positional = (count) => Array.from({ length: count }, (_, i) => position(i));
const byPosition = (a, i) => (a.variadic ? null : position(i));

// An operation: its arguments its parameters, the required ones its `length` (Web IDL §3.7.7), a variadic one the rest —
// each converted, and handed to the implementation (or to `steps`,
// the binding's own).
// (…`incumbent`: its steps `(incumbent, …arguments)`, the incumbent its implementation's last argument — the arguments
// counted past it)
function operation(iface, m, checks, selfCheck, implName = m.name, steps = undefined, incumbent = false) {
  steps ??= (converted) => withCEReactions(m, `return ${stepCall(iface, implName, ['self', ...converted, ...(incumbent ? ['incumbent'] : [])])};`);
  const args = m.arguments;
  const requiredCount = args.filter((a) => !a.optional && !a.variadic).length;
  if (args.some((a, i) => (a.optional || a.variadic) && i < requiredCount)) throw new Error(`${iface}.${m.name}: a required argument after an optional one`);
  // (…a variadic one after optional ones the rest of `arguments`, past them: `setTimeout(handler, timeout, ...arguments)`)
  const rest = !args.some((a) => a.optional);
  const params = parameterList(args.filter((a) => rest || !a.variadic).map((a) => (a.variadic ? `...${argName(a)}` : argName(a))), rest ? -1 : requiredCount);
  const converted = convertArguments(iface, m, checks, (a) => (rest || !a.variadic ? argName(a) : null));
  // (…`this` checked first, then the arguments counted — Web IDL's order, as Chrome's)
  const check = requiredCount ? `required(arguments, ${requiredCount}, '${m.name}', '${iface}'${incumbent ? ', 1' : ''}); ` : '';
  const self = selfCheck ? `const self = ${selfCheck(promiseOf(m) && `Failed to execute '${m.name}' on '${iface}': `)}; ` : '';
  const body = `${self}${check}${steps(converted)}`;
  return `${m.name}(${incumbent ? `incumbent${params ? ', ' : ''}` : ''}${params}) { ${promiseOf(m) ? rejecting(body) : body} }`;
}

// Whether an operation returns a promise — which every exception its steps throw rejects instead, `this` and argument
// conversions' included (Web IDL §3.7.7: "an exception … converted to a rejected promise").
const promiseOf = (m) => m.idlType && m.idlType.generic === 'Promise';
const rejecting = (steps) => `try { ${steps} } catch (e) { return rejectedPromise(e); }`;

// Each argument of `m` converted to its type, read as `named(a, i)` gives it (an optional one passed as undefined is one not
// passed, Web IDL §3.6 — but a dictionary, or one defaulting to `{}`, is converted from undefined: its members' defaults), a
// variadic one it gives none for the rest of `arguments`.
function convertArguments(iface, m, checks, named) {
  return m.arguments.map((a, i) => {
    const where = { iface, member: m.name, index: i };
    const expr = named(a, i) ?? `restOf(arguments, ${i})`;
    // (…a variadic one its list converted in place — a rest parameter's or `restOf`'s, each element the fresh array's own
    // property, so no setter of a page's meets it — by a loop of its own, whose conversion each site's feedback inlines)
    // (…an `any` one, which converts nothing, the list as it is)
    if (a.variadic) {
      const each = conversion(a.idlType, 'x', where, checks, a.extAttrs);
      return each === 'x' ? expr : `((list) => { for (let i = 0; i < list.length; i++) { const x = list[i]; list[i] = ${each}; } return list; })(${expr})`;
    }
    if (a.optional) {
      if (dictionaries.has(a.idlType.idlType) || a.default?.type === 'dictionary') return conversion(a.idlType, expr, where, checks, a.extAttrs);
      const missing = a.default ? defaultValue(a.default, `${iface}.${m.name}(${a.name})`) : 'undefined';
      return `(${expr} !== undefined ? ${conversion(a.idlType, expr, where, checks, a.extAttrs)} : ${missing})`;
    }
    return conversion(a.idlType, expr, where, checks, a.extAttrs);
  });
}

// An overloaded operation (Web IDL §3.6 overload resolution): the overload chosen by how many arguments were passed
// (no more than the longest takes), each one's arguments converted to its own types and handed to an implementation
// of its own — named for its arguments, `scroll_options` / `scroll_x_y` — where one count of arguments could call two,
// the one their distinguishing argument's type chooses (`distinguished`). Its `length` is the shortest overload's
// required arguments.
function overloadedOperation(iface, group, checks, selfCheck) {
  const name = group[0].name;
  const promise = group.some(promiseOf);
  if (promise && !group.every(promiseOf)) throw new Error(`${iface}.${name}: overloads returning a promise and not are not generated`);
  const overloads = overloadsOf(iface, name, group);
  const params = parameterList(positional(overloads.most), overloads.required);
  const implName = (m) => `${name}_${m.arguments.length ? m.arguments.map((a) => a.name).join('_') : 'none'}`;
  const throwing = THROWS_SECURITY_ERROR.has(`${iface}.${name}`);
  const lines = selfCheck ? [`const self = ${selfCheck(promise && `Failed to execute '${name}' on '${iface}': `, throwing ? 'IS_SELF' : undefined)};`] : [];
  if (overloads.required) lines.push(`required(arguments, ${overloads.required}, '${name}', '${iface}');`);
  const call = (m) => withCEReactions(m, `return ${stepCall(iface, implName(m), [...(selfCheck ? ['self'] : []), ...convertArguments(iface, m, checks, byPosition)])};`);
  lines.push(...overloadSwitch(iface, name, overloads, checks, call, `Failed to execute '${name}' on '${iface}': `));
  const body = promise ? ['try {', ...lines.map((l) => `  ${l}`), '} catch (e) {', '  return rejectedPromise(e);', '}'] : lines;
  if (throwing) body.unshift('IS_ACCESSIBLE(this ?? globalThis);');
  return [`${name}(${params}) {`, ...body.map((l) => `      ${l}`), `    }`].join('\n');
}

// An overload set's cases: for each count of arguments up to the longest overload's, the one overload that count
// calls, or the two it is told apart between (`distinguished`); and its shortest overload's required arguments, which are
// the set's.
function overloadsOf(iface, name, group) {
  if (group.some((m) => m.arguments.some((a) => a.variadic))) throw new Error(`${iface}.${name}: an overload with a variadic argument is not generated yet`);
  const least = (m) => m.arguments.filter((a) => !a.optional).length;
  const most = Math.max(...group.map((m) => m.arguments.length));
  const cases = [];
  let pair = null;   // (…the same two at successive counts the same case, which falls through)
  for (let n = 0; n <= most; n++) {
    const takers = group.filter((m) => least(m) <= n && n <= m.arguments.length);
    if (takers.length > 2) throw new Error(`${iface}.${name}: more than two overloads of one count are not generated yet`);
    if (takers.length === 2) {
      if (!pair || pair.takers.some((m, i) => m !== takers[i])) pair = { takers, resolved: distinguished(iface, name, takers) };
      cases.push([n, pair.resolved]);
    } else if (takers.length) cases.push([n, takers[0]]);
  }
  return { cases, most, required: Math.min(...group.map(least)) };
}

// …and the switch that resolves it over the arguments passed, the parameters `positional`, `call(m)` the statement that
// runs overload `m`: a count of arguments no overload takes a TypeError after `prefix` (Chrome's message).
function overloadSwitch(iface, name, { cases, most, required }, checks, call, prefix) {
  const lines = [`switch (mathMin(arguments.length, ${most})) {`];
  // (…the counts one overload takes falling through to its one call)
  cases.forEach(([n, m], i) => {
    if (i + 1 < cases.length && cases[i + 1][1] === m) { lines.push(`  case ${n}:`); return; }
    const v = position(m.index);
    if (m.dictionary) {
      // (…two of the count told apart by the distinguishing argument: undefined, null or an object the dictionary's)
      lines.push(`  case ${n}: if (${nullish(v)} || isObject(${v})) ${call(m.dictionary)}`);
      lines.push(`    ${call(m.other)}`);
      return;
    }
    if (m.sequence) {
      // (…or an object with an @@iterator the sequence's — GetMethod's word, as a union's step takes it: one whose
      // @@iterator is no function a TypeError — anything else the dictionary's)
      lines.push(`  case ${n}: if (isIterable(${v}, ${failure({ iface, member: name, index: m.index })})) ${call(m.sequence)}`);
      lines.push(`    ${call(m.other)}`);
      return;
    }
    if (m.platformObject) {
      // (…an object of the interface the interface's overload — anything else the string's or the number's)
      checks.add(m.type);
      lines.push(`  case ${n}: if (IS_${m.type}(${v})) ${call(m.platformObject)}`);
      lines.push(`    ${call(m.other)}`);
      return;
    }
    if (m.buffer) {
      // (…an object of one of the buffer types the buffer's overload — anything else, another object too, the numeric
      // type's, which converts it)
      lines.push(`  case ${n}: if (${m.bufferTypes.map((t) => `isBufferOf(${v}, ${JSON.stringify(t)})`).join(' || ')}) ${call(m.buffer)}`);
      lines.push(`    ${call(m.other)}`);
      return;
    }
    lines.push(`  case ${n}: ${call(m)}`);
  });
  if (cases.length < most - required + 1) {
    const arities = `${prefix}Valid arities are: [${cases.map(([n]) => n).join(', ')}], but `;
    lines.push(`  default: throw new TypeError(${JSON.stringify(arities)} + arguments.length + ' arguments provided.');`);
  }
  lines.push(`}`);
  return lines;
}

// Web IDL's overload resolution (§3.6.3) for two overloads taking the same count, where it is generated: the first
// argument whose types differ — a dictionary's in one and a string's (an enumeration's too) or a sequence's in the other,
// an interface's in one and a string's or a numeric type's in the other, or a buffer source's in one and a numeric
// type's in the other — tells them apart.
function distinguished(iface, name, [a, b]) {
  const index = a.arguments.findIndex((arg, i) => !b.arguments[i] || arg.idlType.idlType !== b.arguments[i].idlType.idlType);
  const typeOf = (m) => m.arguments[index] && m.arguments[index].idlType;
  const isDictionary = (t) => t && !t.union && dictionaries.has(t.idlType);
  const isString = (t) => t && !t.union && (STRING_TYPES.has(t.idlType) || enums.has(t.idlType));
  const isSequence = (t) => t && t.generic === 'sequence';
  // (…not a nullable one, whose overload null and undefined would choose — which the interface's test does not ask)
  const isInterface = (t) => t && !t.union && !t.nullable && definitions.get(t.idlType)?.type === 'interface';
  if (isDictionary(typeOf(a)) && isString(typeOf(b))) return { index, dictionary: a, other: b };
  if (isDictionary(typeOf(b)) && isString(typeOf(a))) return { index, dictionary: b, other: a };
  if (isSequence(typeOf(a)) && isDictionary(typeOf(b))) return { index, sequence: a, other: b };
  if (isSequence(typeOf(b)) && isDictionary(typeOf(a))) return { index, sequence: b, other: a };
  const isNumeric = (t) => t && !t.union && !t.nullable && NUMERIC_TYPES.has(t.idlType);
  // (…an object of the interface the interface's overload, anything else the string's or the number's, which converts it)
  const stringOrNumber = (t) => isString(t) || isNumeric(t);
  // (…the interface's argument required: an optional one would take undefined, which §3.6.3 resolves first and the
  // interface's test does not ask)
  const optionalAt = (m) => m.arguments[index]?.optional;
  if ((isInterface(typeOf(a)) && optionalAt(a)) || (isInterface(typeOf(b)) && optionalAt(b))) {
    throw new Error(`${iface}.${name}: overloads told apart by an optional interface argument are not generated yet`);
  }
  if (isInterface(typeOf(a)) && stringOrNumber(typeOf(b))) return { index, platformObject: a, other: b, type: typeOf(a).idlType };
  if (isInterface(typeOf(b)) && stringOrNumber(typeOf(a))) return { index, platformObject: b, other: a, type: typeOf(b).idlType };
  // (…a buffer source type, or a union of them — ImageData's ImageDataArray — and a numeric type)
  const bufferTypes = (t) => {
    if (!t) return null;
    if (t.nullable) throw new Error(`${iface}.${name}: overloads told apart by a nullable buffer source type are not generated yet`);
    const members = flattenUnion({ ...t, union: true, idlType: [t] }).members;
    return members.every((u) => !u.union && BUFFER_TYPES.has(u.idlType)) ? members.map((u) => u.idlType) : null;
  };
  if (bufferTypes(typeOf(a)) && isNumeric(typeOf(b))) return { index, buffer: a, other: b, bufferTypes: bufferTypes(typeOf(a)) };
  if (bufferTypes(typeOf(b)) && isNumeric(typeOf(a))) return { index, buffer: b, other: a, bufferTypes: bufferTypes(typeOf(b)) };
  throw new Error(`${iface}.${name}: overloads told apart by other than a dictionary and a string or a sequence, an interface and a string or a number, or a buffer source and a number, are not generated yet`);
}

function defaultValue(d, where) {
  switch (d.type) {
    case 'string': return JSON.stringify(d.value);
    case 'boolean': return String(d.value);
    case 'number': return String(d.value);
    case 'null': return 'null';
    // (…an empty sequence's: an Array of its own each time, the page's — webidl.js `pageList`)
    case 'sequence': return 'pageList()';
    // (…an empty dictionary's, of a member whose union has one none of whose own has a default: SetHTMLUnsafeOptions')
    case 'dictionary': return 'EMPTY_DICTIONARY';
    default: throw new Error(`${where}: no binding gives a default of ${d.type} yet`);
  }
}

// A callback interface: its legacy callback interface object where it has constants (Web IDL §3.11.1) — no constructor,
// its constants on it — and the call of its operation on a user object, its result converted to the operation's type.
function generateCallbackInterface(def) {
  const name = def.name;
  membersOf(def);
  const constants = [], operations = [];
  for (const m of def.members) {
    const label = `${name}.${m.name || m.type}`;
    if (m.type === 'const') constants.push([m.name, constantValue(m, label)]);
    else if (m.type === 'operation' && !m.special && m.name) operations.push(m);
    else throw new Error(`${label}: a ${m.type} member of a callback interface is not generated yet`);
  }
  if (operations.length !== 1) throw new Error(`${name}: a callback interface of ${operations.length} operations is not generated yet`);
  const op = operations[0];
  if (op.idlType.idlType !== 'unsigned short' || op.idlType.nullable) throw new Error(`${name}.${op.name}: no binding converts a result of ${op.idlType.idlType} yet`);
  const params = op.arguments.map(argName).join(', ');
  const lines = [];
  lines.push(`// callback interface ${name} (${def.spec})`);
  lines.push(`export function define${name}() {`);
  if (constants.length) {
    lines.push(`  const ${name} = legacyCallbackInterfaceObject('${name}');`);
    lines.push(`  defineConstants(${name}, ${JSON.stringify(constants.map(([n]) => n))}, [${constants.map(([, v]) => v).join(', ')}]);`);
    lines.push(`  exposeInterface('${name}', ${name});`);
  } else {
    lines.push(`  const ${name} = null;`);
  }
  lines.push(`  // (…the user object's \`${op.name}\`, or the object itself where it is callable)`);
  lines.push(`  const ${op.name} = (callback, ${params}) => toUnsignedShort(callUserObjectOperation(callback, '${op.name}', [${params}], '${name}'));`);
  lines.push(`  return { interface: ${name}, ${op.name} };`);
  lines.push(`}`);
  return lines.join('\n');
}

// Names listed two-space indented, wrapped at 120 columns.
function wrap(names) {
  const lines = [''];
  for (const n of names) {
    const item = `${n}, `;
    if (2 + lines.at(-1).length + item.length > 121) lines.push('');
    lines[lines.length - 1] += item;
  }
  return lines.map((l) => `  ${l}`.trimEnd()).join('\n').replace(/,$/, '');
}

const parts = [];
// (…an element interface made as a realm first needs it, its code within the function that makes it —
// `defineLazyElementInterface` — so a realm that makes none is made with none of its functions either)
const lazyParts = new Map();
// …and, for the same, the interfaces a module makes as it is first asked for them (`asAsked`) within one function of the
// module's, which answers their definers (`typedOMDefinitions()`).
const partsAsAsked = new Map();
for (const [spec, name, options] of INTERFACES) {
  const def = (all[spec] || []).find((d) => (d.type === 'interface' || d.type === 'callback interface' || d.type === 'namespace') && d.name === name && !d.partial);
  if (!def) throw new Error(`${spec}: no interface ${name}`);
  if ((def.type === 'namespace') !== !!options?.namespace) throw new Error(`${spec}: ${name} is ${def.type === 'namespace' ? '' : 'no '}namespace — say so with \`namespace\``);
  def.spec = spec;
  const code = def.type === 'namespace' ? generateNamespace(def, options) : def.type === 'interface' ? generateInterface(def, options) : generateCallbackInterface(def);
  if (def.type === 'interface' && isElementInterface(def) && inheritsSVGElement(def)) lazyParts.set(name, code);
  else if (options?.asAsked && def.type === 'interface') partsAsAsked.set(options.asAsked, [...(partsAsAsked.get(options.asAsked) ?? []), code]);
  else parts.push(code);
}
// The interfaces of every spec that a global the bindings make — a Window, a worker's scope of each kind — is not
// [Exposed] in, which it has no interface object of, whoever made it (window.js, worker-globals.js): an interface whose
// binding is made in every realm exposes itself in each (`exposeInterface`), and goes again where it is not exposed.
// Its [LegacyFactoryFunction]s with it (`Option`, `Image`, `Audio`: a Window's alone), and the aliases above a worker's.
// Of the interfaces exposed in one of those globals at all; and a worker's as two lists, to keep the bundle small: those
// exposed in no worker (`Worker`), and those of a worker that its kind is not (a service worker's FetchEvent, the
// others' XMLHttpRequest).
const MADE_GLOBALS = ['Window', ...WORKER_GLOBALS];
const exposable = [...definitions.values()].filter((d) => d.type === 'interface' || d.type === 'callback interface' || d.type === 'namespace');
const namesWhere = (test) => exposable.filter((d) => {
  const set = exposureOf(d);
  return set !== null && MADE_GLOBALS.some((g) => set.has(g)) && test(set);
}).flatMap((d) => [d.name, ...factoriesOf(d).map((e) => e.rhs.value)]).sort();
const inAWorker = (set) => WORKER_GLOBALS.some((g) => set.has(g));
const notExposedIn = {
  Window: namesWhere((set) => !set.has('Window')),
  Worker: [...namesWhere((set) => !inAWorker(set)), ...Object.values(legacyWindowAliases).flat()].sort(),
  ...Object.fromEntries(WORKER_GLOBALS.map((global) => [global, namesWhere((set) => inAWorker(set) && !set.has(global))]))
};
// The element interface of each HTML element (HTML "element interface", DOM §4.9) — @webref/elements' of every spec, the
// HTML ones and their extensions' (ruby's `rb` / `rtc`), an HTMLUnknownElement one left out: a name absent is one.
// …but where @webref/elements says otherwise than the steps, each the steps' and why; one it has come to agree with is
// an error, and the entry goes.
const ELEMENT_INTERFACE_CORRECTIONS = {
  // ("Otherwise, if this specification defines an interface appropriate for the element type corresponding to the local
  // name name, then return that interface. … Return HTMLUnknownElement." — `menuitem` is in no list of the steps' and
  // has no interface of its own: obsolete, its entry in §16.2 no requirement of one. Chrome's HTMLUnknownElement too.)
  menuitem: 'HTMLUnknownElement'
};
const elementSpecs = await listAllElements();
const elementInterfaces = new Map();
for (const spec of ['html', 'html-ruby-extensions']) {
  for (const e of elementSpecs[spec].elements) if (e.interface && !elementInterfaces.has(e.name)) elementInterfaces.set(e.name, e.interface);
}
for (const [name, iface] of Object.entries(ELEMENT_INTERFACE_CORRECTIONS)) {
  if (elementInterfaces.get(name) === iface) throw new Error(`${name}: @webref/elements says ${iface} now — remove it from ELEMENT_INTERFACE_CORRECTIONS`);
  elementInterfaces.set(name, iface);
}
const htmlElementInterfaces = [...elementInterfaces].filter(([, i]) => i !== 'HTMLUnknownElement').sort(([a], [b]) => (a < b ? -1 : 1));
// …and of each SVG element (SVG 2's, CSS Masking's, Filter Effects' and SVG Animations'). Each the bindings must make.
const svgElementInterfaces = new Map();
for (const spec of ['SVG2', 'css-masking-1', 'filter-effects-1', 'svg-animations']) {
  for (const e of elementSpecs[spec].elements) if (e.interface && !svgElementInterfaces.has(e.name)) svgElementInterfaces.set(e.name, e.interface);
}
// …and the event handlers of WindowEventHandlers (its own and its partials' — but those of specs the Window omits):
// what `<body>` / `<frameset>` reflect to their Window (events.js).
// …and every element interface the bindings make, each after the one it inherits.
const elementInterfaceOrder = [];
const ordered = new Set(['Element']);
const pending = INTERFACES.filter(([, , o]) => o?.install).map(([, n]) => definitions.get(n)).filter(isElementInterface);
while (pending.length) {
  const at = pending.findIndex((d) => ordered.has(d.inheritance));
  if (at < 0) throw new Error(`${pending.map((d) => d.name).join(', ')}: an element interface inheriting one the bindings do not make`);
  const [d] = pending.splice(at, 1);
  ordered.add(d.name);
  elementInterfaceOrder.push(d);
}
for (const [name, iface] of svgElementInterfaces) {
  if (!ordered.has(iface)) throw new Error(`<${name}>: its interface ${iface} is one the bindings do not make`);
}
const madeAsAsked = Map.groupBy(INTERFACES.filter(([, , o]) => o?.asAsked), ([, , o]) => o.asAsked);
for (const [module, list] of madeAsAsked) madeAsAsked.set(module, list.map(([, name]) => name));
for (const [module, codes] of partsAsAsked) {
  parts.push(`export function ${module}Definitions() {
${codes.join('\n\n').replace(/^export /gm, '').replace(/^(?=.)/gm, '  ')}
  return {
${wrap(madeAsAsked.get(module).map((name) => `define${name}`)).replace(/^/gm, '  ')}
  };
}`);
}
const eagerElementInterfaces = elementInterfaceOrder.filter((d) => !inheritsSVGElement(d));
const lazyElementInterfaces = elementInterfaceOrder.filter(inheritsSVGElement);
const windowOptions = INTERFACES.find(([, n]) => n === 'Window')[2];
const windowHandlers = [mixins.get('WindowEventHandlers'), ...(additions.get('WindowEventHandlers') || [])
  .filter((a) => !Object.hasOwn(windowOptions.omit, a.partial)).map((a) => a.def)]
  .flatMap((d) => d.members).filter((m) => m.type === 'attribute' && EVENT_HANDLER_TYPES.has(m.idlType.idlType)).map((m) => m.name);
// HTML's four legacy WebKit-prefixed event handlers, whose event type is CAMEL-CASE (`onwebkitanimationend` →
// `webkitAnimationEnd`, which the unprefixed `animationend` does not fire), and an SVG animation element's three; every
// other handler's is its name past `on`.
const NAMED_HANDLER_EVENT_TYPES = {
  onbegin:                    'beginEvent',
  onend:                      'endEvent',
  onrepeat:                   'repeatEvent',
  onwebkitanimationend:       'webkitAnimationEnd',
  onwebkitanimationiteration: 'webkitAnimationIteration',
  onwebkitanimationstart:     'webkitAnimationStart',
  onwebkittransitionend:      'webkitTransitionEnd'
};
// The event handlers a body or frameset forwards to its Window (HTML §8.1.8.2): WindowEventHandlers' and the
// "Window-reflecting body element event handler set" of GlobalEventHandlers', sorted.
const FORWARDED_EVENT_HANDLERS = [...new Set([...windowHandlers, 'onblur', 'onerror', 'onfocus', 'onload', 'onresize', 'onscroll'])].sort();
const parentTable = `// WindowEventHandlers' event handler attributes.
export const WINDOW_EVENT_HANDLERS = ${JSON.stringify(windowHandlers)};

// The event handlers a body or frameset forwards to its Window (HTML §8.1.8.2): WindowEventHandlers' and the
// "Window-reflecting body element event handler set" of GlobalEventHandlers'.
export const FORWARDED_EVENT_HANDLERS = new InternalSet(${JSON.stringify(FORWARDED_EVENT_HANDLERS)});

// The event type of each event handler whose type is not its name past \`on\` (HTML's legacy WebKit-prefixed four, SVG Animations' three).
export const NAMED_HANDLER_EVENT_TYPES = ${JSON.stringify(NAMED_HANDLER_EVENT_TYPES)};

// The element interface of each HTML element whose interface is not HTMLUnknownElement, by its local name.
export const HTML_ELEMENT_INTERFACES = {
${htmlElementInterfaces.map(([n, i]) => `  ${/^[a-z][a-z0-9]*$/.test(n) ? n : `'${n}'`}: '${i}'`).join(',\n')}
};

// The element interface of each SVG element whose interface is not SVGElement, by its local name (case and all).
export const SVG_ELEMENT_INTERFACES = {
${[...svgElementInterfaces].sort(([a], [b]) => (a < b ? -1 : 1)).map(([n, i]) => `  ${n}: '${i}'`).join(',\n')}
};

// The interface each element interface inherits, by name.
export const ELEMENT_INTERFACE_PARENTS = {
${elementInterfaceOrder.map((d) => `  ${d.name}: '${d.inheritance}'`).join(',\n')}
};

// The element interfaces every realm is made with, each its interface object made in the order they inherit — its
// parent's first — with \`construct(active, newTarget)\` its [HTMLConstructor] constructor's steps and \`members[name]\`
// its members' (none for an interface whose members are all reflections); by name.
export function defineElementInterfaces(Element, construct, members) {
${eagerElementInterfaces.map((d) => `  const ${d.name} = define${d.name}(${d.inheritance}, construct, members.${d.name} ?? NO_MEMBERS);`).join('\n')}
  return { __proto__: null, ${eagerElementInterfaces.map((d) => d.name).join(', ')} };
}
// …and those a realm makes as it first needs one (SVGElement's descendants): each made on its parent's interface object
// \`Parent\`, as \`defineElementInterfaces\` makes the others, \`members\` its own.
export const LAZY_ELEMENT_INTERFACES = ${JSON.stringify(lazyElementInterfaces.map((d) => d.name))};
// (…with them the interfaces that are no element's, and the namespace, a realm makes so, by the module that makes them —
// \`asAsked\`)
export const LAZY_INTERFACES = ${JSON.stringify(Object.fromEntries(madeAsAsked))};
// (…and each one's interface object ahead of its class: \`make(Steps, parent, length, constants, statics)\`'s answer, of what
// constructs the class once it is made — a class of its name, which V8 words a call with no \`new\` by, and which makes no
// object before its body — the interface it inherits, null for none, its constructor's \`length\`, and the names of its
// constants and of its static members: interface-objects.js)
export function lazyInterfaceObject(name, make, construct) {
  switch (name) {
${[...LAZY_INTERFACE_OBJECTS].map(([n, o]) => `    case '${n}': return make(${[`({ ${n}: class extends Object { constructor() { return construct('${n}', arguments, new.target); } } }).${n}`, JSON.stringify(o.parent), o.length, listOrNone(o.constants), listOrNone(o.statics)].join(', ')});`).join('\n')}
  }
  throw new Error(name + ': no interface made as it is needed');
}
export function defineLazyElementInterface(name, Parent, construct, members = NO_MEMBERS) {
  switch (name) {
${lazyElementInterfaces.map((d) => `    case '${d.name}': {
${lazyParts.get(d.name).replace(/^export /gm, '').replace(/^(?=.)/gm, '      ')}
      return define${d.name}(Parent, construct, members);
    }`).join('\n')}
  }
  throw new Error(name + ': no element interface made as it is needed');
}
const NO_MEMBERS = Object.freeze({ __proto__: null });
${crossOriginTables.map(([n, table]) => `
// ${n}'s CrossOriginProperties (HTML §7.2.1.3.1): what an object of it answers to a script of another origin — by name,
// and each one's kind, an operation's 'method', an attribute's what of it is exposed ('get', 'set' or 'get set').
export const CROSS_ORIGIN_${n.toUpperCase()}_PROPERTIES = new InternalSet(${JSON.stringify(Object.keys(table))});
export const CROSS_ORIGIN_${n.toUpperCase()}_KINDS = Object.freeze({ __proto__: null, ${JSON.stringify(table).slice(1, -1)} });`).join('\n')}`;

// The dictionaries an implementation converts itself — an `any` argument's, as the type its steps name: a canvas's
// getContext() options a CanvasRenderingContext2DSettings, an ImageBitmapRenderingContextSettings or a
// WebGLContextAttributes; and the types Web Crypto's "normalize an algorithm" converts an algorithm to, by the type its registry names (webcrypto.rs `registered`) — an Algorithm for its name, then
// the rest of the type's members (webcrypto.js `normalizeAlgorithm`: the name read once).
const CRYPTO_ALGORITHM_DICTIONARIES = [
  'HmacImportParams',
  'HmacKeyGenParams',
  'AesCbcParams',
  'AesCtrParams',
  'AesGcmParams',
  'AesKeyGenParams',
  'AesDerivedKeyParams',
  'RsaHashedKeyGenParams',
  'RsaHashedImportParams',
  'RsaPssParams',
  'RsaOaepParams',
  'EcdsaParams',
  'EcKeyGenParams',
  'EcKeyImportParams',
  'EcdhKeyDeriveParams',
  'HkdfParams',
  'Pbkdf2Params'
];
for (const name of ['CanvasRenderingContext2DSettings', 'ImageBitmapRenderingContextSettings', 'WebGLContextAttributes', 'Algorithm']) dictionaryConverter(name);
for (const name of CRYPTO_ALGORITHM_DICTIONARIES) dictionaryConverter(name, 'Algorithm');
const dictionaryParts = [...dictionaryConverters.values()];
const body = [...dictionaryParts, ...parts, parentTable].join('\n\n');
// (…every interface whose test some binding asks for, which the runtime holds registered once the bundle has run:
// webidl.js assertInterfacesRegistered)
const taken = [...new Set([...body.matchAll(/interfaceCheck\('([A-Za-z]+)'\)/g)].map((m) => m[1]))].sort();
const source = `// GENERATED by script/gen_bindings.mjs from @webref/idl — do not edit; run \`node script/gen_bindings.mjs\`.
// The bindings of the interfaces the driver implements: what Web IDL says of each, its implementation handed the
// converted values (webidl.js is their runtime).

import {
${wrap(RUNTIME)}
} from '../webidl.js';
import {
${wrap(REFLECTION)}
} from '../reflect.js';
import { EventState, initEventSteps } from '../event-state.js';
import {
  InternalSet, mathMin, objectCreate, objectDefineProperties, objectDefineProperty, objectGetOwnPropertyDescriptors,
  objectGetPrototypeOf, objectKeys, objectPrototype, objectSetPrototypeOf, reflectOwnKeys
} from '../intrinsics.js';

${Object.entries(REFLECT_ENUM_SETS).map(([name, keywords]) => `export const REFLECT_KEYWORDS_${name} = ${keywordTable(keywords)};`).join('\n')}

${body}

// The interfaces the bindings take: each must be registered by the time the bundle has run.
export const INTERFACES_TAKEN = ${JSON.stringify(taken)};

// The interfaces each global is not exposed in, by the global — a worker's those of \`Worker\` and its kind's.
export const NOT_EXPOSED_IN = ${JSON.stringify(notExposedIn)};

// …and the members exposed in a Window alone, of an interface a worker has too.
export const WINDOW_ONLY_MEMBERS = ${JSON.stringify(windowOnlyMembers)};

// The interfaces exposed in a secure context alone ([SecureContext]), which a realm that is none has no interface object
// of…
export const SECURE_CONTEXT_INTERFACES = ${JSON.stringify(secureContextInterfaces.sort())};

// …and the members exposed in one alone, of an interface exposed everywhere, by that interface (secure-context.js).
export const SECURE_CONTEXT_MEMBERS = ${JSON.stringify(secureContextMembers)};

// The Window's other names for an interface object ([LegacyWindowAlias]), of every spec.
export const LEGACY_WINDOW_ALIASES = ${JSON.stringify(legacyWindowAliases)};
`;

const rustText = (s) => (s === null ? 'None' : `Some(${JSON.stringify(s)})`);
// The event handler IDL attributes the interfaces `names` have, together, sorted.
function handlerNames(names) {
  return [...new Set(names.flatMap((n) => EVENT_HANDLERS_OF.get(n) || []))].sort();
}
const rustSource = `// Generated by script/gen_bindings.mjs from its REFLECT_ENUMS and REFLECT_ENUM_SETS, and the IDL's event handlers — do
// not edit.
//
// The keyword tables of the IDL attributes that reflect an enumerated content attribute (HTML §2.6.1), limited to
// only known values, by the index the generated bindings name each by: each keyword's canonical spelling by its
// ASCII-lowercase form, and the missing and invalid value defaults' (None: a state with no keyword).

pub(crate) struct KeywordTable {
    pub(crate) keywords: &'static [(&'static str, &'static str)],
    pub(crate) missing: Option<&'static str>,
    pub(crate) invalid: Option<&'static str>,
}

// (…the tables the hand-written members read, by name — the bindings' all, the engine's those it reads too)
${Object.keys(REFLECT_ENUM_SETS).map((name) => `#[allow(dead_code)]\npub(crate) const ${name}: usize = ${keywordTable(REFLECT_ENUM_SETS[name])};`).join('\n')}

pub(crate) static TABLES: [KeywordTable; ${reflectKeywordTables.length}] = [
${reflectKeywordTables.map((t) => {
  const [keywords, missing, invalid] = JSON.parse(t);
  return `    KeywordTable {
        keywords: &[
${keywords.map(([k, v]) => `            (${JSON.stringify(k)}, ${JSON.stringify(v)}),`).join('\n')}
        ],
        missing: ${rustText(missing)},
        invalid: ${rustText(invalid)},
    },`;
}).join('\n')}
];

// HTML's event handler content attributes (§8.1.8.1) — what the elements' event handler IDL attributes name: an HTML,
// SVG or MathML element's (HTMLElement's, SVGElement's and MathMLElement's), and those a body or frameset forwards to
// its Window (§8.1.8.2: WindowEventHandlers', HTMLBodyElement's and HTMLFrameSetElement's own, and the
// "Window-reflecting body element event handler set" of GlobalEventHandlers'); sorted.
pub(crate) static ELEMENT_EVENT_HANDLERS: &[&str] = &[
${handlerNames(['HTMLElement', 'SVGElement', 'MathMLElement']).map((n) => `    ${JSON.stringify(n)},`).join('\n')}
];
// …an SVG animation element's own beside those…
pub(crate) static ANIMATION_EVENT_HANDLERS: &[&str] = &[
${handlerNames(['SVGAnimationElement']).map((n) => `    ${JSON.stringify(n)},`).join('\n')}
];
pub(crate) static FORWARDED_EVENT_HANDLERS: &[&str] = &[
${FORWARDED_EVENT_HANDLERS.map((n) => `    ${JSON.stringify(n)},`).join('\n')}
];
// …and the event type of each whose type is not its name past \`on\` (HTML's legacy WebKit-prefixed four, SVG Animations' three).
pub(crate) static NAMED_HANDLER_EVENT_TYPES: &[(&str, &str)] = &[
${Object.entries(NAMED_HANDLER_EVENT_TYPES).map(([k, v]) => `    (${JSON.stringify(k)}, ${JSON.stringify(v)}),`).join('\n')}
];
`;

checkPlatformConstructions(dirname(dirname(OUT)));

if (process.argv.includes('--check')) {
  for (const [path, text] of [[OUT, source], [RUST_OUT, rustSource]]) {
    const written = existsSync(path) ? readFileSync(path, 'utf8') : '';
    if (written !== text) {
      console.error(`${path.slice(ROOT.length + 1)} is not what the IDL makes now — run \`node script/gen_bindings.mjs\``);
      process.exit(1);
    }
  }
} else {
  mkdirSync(dirname(OUT), { recursive: true });
  writeFileSync(OUT, source);
  writeFileSync(RUST_OUT, rustSource);
}
