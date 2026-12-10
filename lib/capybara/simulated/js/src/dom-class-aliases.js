import { setStateBit, STATE_SELECTED_INIT, setSelectedness } from './native-query-shadow.js';
import { HTML_NS, SVG_NS } from './constants.js';
import {
  htmlElementMembers, mathMLElementMembers, registerLazyTagTargets, registerNamespaceTargets, registerTagTarget, svgElementMembers,
  windowReflectingElementMembers, setTextContent, setAttribute, createElementIn, constructHTMLElement
} from './dom-nodes.js';
import { svgInterfaceMembers } from './svg-elements.js';
import { htmlCanvasElementMembers } from './canvas.js';
import { htmlDialogElementMembers } from './dialog.js';
import { htmlInputElementMembers } from './html-input.js';
import {
  htmlButtonElementMembers, htmlFieldSetElementMembers, htmlFormElementMembers, htmlOptionElementMembers,
  htmlOutputElementMembers, htmlSelectElementMembers, htmlTextAreaElementMembers
} from './html-forms.js';
import {
  ELEMENT_INTERFACE_PARENTS, HTML_ELEMENT_INTERFACES, LAZY_ELEMENT_INTERFACES, SVG_ELEMENT_INTERFACES, defineElementInterfaces,
  defineLazyElementInterface
} from './generated/bindings.js';
import {
  htmlAnchorElementMembers, htmlAreaElementMembers, htmlBaseElementMembers, htmlDataListElementMembers,
  htmlEmbedElementMembers, htmlFrameElementMembers, htmlIFrameElementMembers, htmlImageElementMembers,
  htmlLabelElementMembers, htmlLegendElementMembers, htmlLinkElementMembers, htmlMapElementMembers,
  htmlMarqueeElementMembers, htmlMeterElementMembers, htmlObjectElementMembers, htmlProgressElementMembers,
  htmlScriptElementMembers, htmlSlotElementMembers, htmlStyleElementMembers, htmlTemplateElementMembers,
  htmlTitleElementMembers, htmlTrackElementMembers
} from './html-elements.js';
import { htmlTableCellElementMembers, htmlTableElementMembers, htmlTableRowElementMembers, htmlTableSectionElementMembers } from './html-tables.js';
import {
  defineLegacyFactoryFunction,
  interfaceCheck,
  registerInterface,
  registerInterfacesMadeAsAsked,
  thisIs,
  toBoolean,
  toDOMString,
  toUnsignedLong, exposeInterface
} from './webidl.js';
import { reflectString, setReflectedString } from './reflect.js';
import { htmlMediaElementMembers, htmlVideoElementMembers } from './media.js';
import { localNameOf } from './node-identity.js';
import { InternalMap, InternalSet, named, objectDefineProperty, objectEntries } from './intrinsics.js';
import { dom, entriesOf, hooksOf, listEach, listFrom, realmHooks } from './engine.js';

// The element interfaces: per-tag constructors (HTMLDivElement, …) whose prototypes chain as their IDL inherits, an
// element BORN with its interface's prototype (`registerTagTarget` / `registerNamespaceTargets`), so `instanceof` is
// ECMAScript's own OrdinaryHasInstance over that chain, as in Chrome and Firefox — no `Symbol.hasInstance` of ours: an
// element of another realm is no instance of this realm's interfaces, an element given another prototype is an
// instance of that one's, and `Object.create(div)` is an HTMLDivElement.
//
// Why every HTML element needs its own tag's interface:
// libraries routinely branch on `el instanceof HTMLXxxElement` to
// decide between code paths. Aliasing all of these to plain
// `Element` (loose check that any element passes) silently steers
// non-matching elements into the wrong branch, where they fail in
// confusing ways:
//
// - Turbo Drive's `#shouldInterceptNavigation` calls form-only
//   `#formActionIsVisitable(el)` after `el instanceof HTMLFormElement`,
//   which feeds `expandURL(undefined.toString())` and throws on `<a>`.
// - Turbo's `PageRenderer.renderElement` picks `body.replaceWith(...)`
//   vs `documentElement.appendChild(...)` on `instanceof HTMLBodyElement`;
//   loose match steered every visit into the appendChild branch and
//   stranded post-visit modals.
// - Mastodon's `HandledLink` reads `.innerText` / `.href` after
//   `instanceof HTMLAnchorElement`, crashing the timeline column
//   into the React error boundary on any non-anchor element.
// - Discourse's style-loader checks `styleTarget instanceof
//   HTMLIFrameElement` after `document.querySelector('head')` and
//   on a true result tries `styleTarget.contentDocument.head`; a
//   loose match throws TypeError there, the catch caches `null` in
//   the getTarget memo, and the next style insertion's throw aborts
//   the dev_tools initializer's Promise chain mid-flight.
//
// `HTMLElement` / `SVGElement` / `MathMLElement` are what every element of their namespace's prototype chain passes
// through, chained to Element's; a user's `class Foo extends HTMLElement` + `super()` reaches HTMLElement's constructor,
// HTML's HTML element constructor, which makes the element.

// The element interface of each HTML element that has one, by its local name (HTML "element interface"), and of each
// SVG element.
const HTML_ELEMENT_INTERFACES_BY_TAG = new InternalMap(objectEntries(HTML_ELEMENT_INTERFACES));
const SVG_ELEMENT_INTERFACES_BY_TAG = new InternalMap(objectEntries(SVG_ELEMENT_INTERFACES));

// The implementations of the generated element interfaces' members no content attribute reflects — and of the mixins'
// HTMLElement, SVGElement and MathMLElement share (HTMLOrSVGElement's `focus` / `dataset` / `tabIndex`,
// ElementCSSInlineStyle's `style`, GlobalEventHandlers' `on*`: an SVG element has no `click` or `innerText`, an element
// in no such namespace no `focus` — Chrome), and the WindowEventHandlers a `<body>` / `<frameset>` reflects to the
// Window that are no GlobalEventHandlers. (SVGElement's descendants', made with them, are svg-elements.js's.)
const ELEMENT_MEMBERS = {
  __proto__: null,
  HTMLElement: htmlElementMembers,
  SVGElement: svgElementMembers,
  MathMLElement: mathMLElementMembers,
  HTMLTitleElement: htmlTitleElementMembers,
  HTMLBaseElement: htmlBaseElementMembers,
  HTMLMapElement: htmlMapElementMembers,
  HTMLLabelElement: htmlLabelElementMembers,
  HTMLLegendElement: htmlLegendElementMembers,
  HTMLDataListElement: htmlDataListElementMembers,
  HTMLEmbedElement: htmlEmbedElementMembers,
  HTMLFrameElement: htmlFrameElementMembers,
  HTMLMarqueeElement: htmlMarqueeElementMembers,
  HTMLAnchorElement: htmlAnchorElementMembers,
  HTMLAreaElement: htmlAreaElementMembers,
  HTMLImageElement: htmlImageElementMembers,
  HTMLIFrameElement: htmlIFrameElementMembers,
  HTMLObjectElement: htmlObjectElementMembers,
  HTMLCanvasElement: htmlCanvasElementMembers,
  HTMLMediaElement: htmlMediaElementMembers,
  HTMLVideoElement: htmlVideoElementMembers,
  HTMLBodyElement: windowReflectingElementMembers,
  HTMLFrameSetElement: windowReflectingElementMembers,
  HTMLOutputElement: htmlOutputElementMembers,
  HTMLFieldSetElement: htmlFieldSetElementMembers,
  HTMLButtonElement: htmlButtonElementMembers,
  HTMLOptionElement: htmlOptionElementMembers,
  HTMLTextAreaElement: htmlTextAreaElementMembers,
  HTMLInputElement: htmlInputElementMembers,
  HTMLSelectElement: htmlSelectElementMembers,
  HTMLFormElement: htmlFormElementMembers,
  HTMLLinkElement: htmlLinkElementMembers,
  HTMLScriptElement: htmlScriptElementMembers,
  HTMLDialogElement: htmlDialogElementMembers,
  HTMLMeterElement: htmlMeterElementMembers,
  HTMLProgressElement: htmlProgressElementMembers,
  HTMLTemplateElement: htmlTemplateElementMembers,
  HTMLSlotElement: htmlSlotElementMembers,
  HTMLTrackElement: htmlTrackElementMembers,
  HTMLStyleElement: htmlStyleElementMembers,
  HTMLTableElement: htmlTableElementMembers,
  HTMLTableSectionElement: htmlTableSectionElementMembers,
  HTMLTableRowElement: htmlTableRowElementMembers,
  HTMLTableCellElement: htmlTableCellElementMembers
};

export function installDomClassAliases({ Element, Document }) {
  // The element interfaces, generated: each a class chained to the one its IDL inherits, its [HTMLConstructor]
  // constructor HTML's HTML element constructor (dom-nodes.js `constructHTMLElement`) — which a page's `class Foo
  // extends HTMLElement` reaches through its `super()`, an upgrade through its `Reflect.construct` — any other's
  // throwing: an element is the platform's to make, past the interfaces' constructors.
  // (…steps 4–6: the active function object the element interface of the definition's element — HTMLElement an
  // autonomous custom element's, a customized built-in's the interface of the HTML element it extends)
  const accepts = (active, def) => active === interfaces[def.localName === def.name ? 'HTMLElement' : HTML_ELEMENT_INTERFACES_BY_TAG.get(def.localName)];
  // (…step 8: the interface prototype object of a realm — its realm's own, asked across: each realm answers its own
  // interfaces' — of the active function object's interface)
  const nameOf = new InternalMap();
  const prototypeIn = (global, active) => hooksOf(global).elementInterfacePrototype(nameOf.get(active));
  const construct = (active, newTarget) => constructHTMLElement(active, newTarget, accepts, prototypeIn);
  // (…each tag's element told apart by its tag for a conversion to its interface — `createImageBitmap`'s
  // HTMLImageElement, SVGImageElement — an inherited interface's (HTMLMediaElement, SVGGraphicsElement) those of the
  // interfaces extending it: by the interfaces' names, before any is made, so each binding's own check is the test;
  // an SVG one's made as it is first asked for, as its interface is)
  const brandOf = (name, byTag, base) => {
    const tags = new InternalSet();
    listEach(entriesOf(byTag), (entry) => {
      for (let at = entry[1]; at !== base; at = ELEMENT_INTERFACE_PARENTS[at]) if (at === name) tags.add(entry[0]);
    });
    const isBase = interfaceCheck(base);
    return (o) => isBase(o) && tags.has(localNameOf(o));
  };
  const htmlInterfaces = new InternalSet();
  listEach(entriesOf(HTML_ELEMENT_INTERFACES_BY_TAG), (entry) => {
    for (let at = entry[1]; at !== 'HTMLElement'; at = ELEMENT_INTERFACE_PARENTS[at]) htmlInterfaces.add(at);
  });
  listEach(listFrom(htmlInterfaces), (name) => registerInterface(name, brandOf(name, HTML_ELEMENT_INTERFACES_BY_TAG, 'HTMLElement')));
  registerInterfacesMadeAsAsked(new InternalSet(LAZY_ELEMENT_INTERFACES), (name) => brandOf(name, SVG_ELEMENT_INTERFACES_BY_TAG, 'SVGElement'));
  const interfaces = defineElementInterfaces(Element, construct, ELEMENT_MEMBERS);
  for (let i = 0, list = objectEntries(interfaces); i < list.length; i++) {
    const name = list[i][0], iface = list[i][1];
    nameOf.set(iface, name);
    exposeInterface(name, iface);
  }
  const { HTMLElement } = interfaces;
  registerNamespaceTargets({
    html: HTMLElement.prototype, htmlUnknown: interfaces.HTMLUnknownElement.prototype,
    svg: interfaces.SVGElement.prototype, mathml: interfaces.MathMLElement.prototype
  });
  // (…elements of each tag with an interface of its own born with its prototype)
  listEach(entriesOf(HTML_ELEMENT_INTERFACES_BY_TAG), (entry) => {
    const iface = interfaces[entry[1]];
    if (iface !== HTMLElement) registerTagTarget(HTML_NS, entry[0], iface.prototype);
  });
  // …and SVGElement's descendants made as the realm first needs one (gen_bindings.mjs `LAZY_ELEMENT_INTERFACES`): an
  // element of its tags made — the tags' targets registered with it — or its interface object read, a property of the
  // global all along (`installLazyElementInterfaces`, as a window realm is made). Each made on its parent's, which is
  // made first.
  let svgMembers = null;
  const made = (name) => {
    const found = interfaces[name];
    if (found !== undefined) return found;
    const parent = made(ELEMENT_INTERFACE_PARENTS[name]);
    if (svgMembers === null) svgMembers = svgInterfaceMembers();
    const iface = defineLazyElementInterface(name, parent, construct, svgMembers);
    interfaces[name] = iface;
    nameOf.set(iface, name);
    listEach(entriesOf(SVG_ELEMENT_INTERFACES_BY_TAG), (entry) => {
      if (entry[1] === name) registerTagTarget(SVG_NS, entry[0], iface.prototype);
    });
    return iface;
  };
  registerLazyTagTargets(SVG_NS, (tag) => {
    const name = SVG_ELEMENT_INTERFACES_BY_TAG.get(tag);
    if (name !== undefined) made(name);
  });
  realmHooks.installLazyElementInterfaces = () => dom.defineLazyGlobals(LAZY_ELEMENT_INTERFACES, made);
  realmHooks.elementInterfacePrototype = (name) => made(name).prototype;
  // …and a tentative member the IDL the bindings read has not (declarative shadow roots' adopted style sheets): a
  // <template>'s `shadowrootadoptedstylesheets`, reflected as a string — a space-separated list of import-map specifiers
  // the parser resolves into the declarative shadow root's adoptedStyleSheets.
  const isTemplate = interfaceCheck('HTMLTemplateElement');
  objectDefineProperty(interfaces.HTMLTemplateElement.prototype, 'shadowRootAdoptedStyleSheets', { __proto__: null,
    get: named(function () { return reflectString(thisIs(this, isTemplate), 'shadowrootadoptedstylesheets'); }, 'get shadowRootAdoptedStyleSheets'),
    set: named(function (v) {
      const self = thisIs(this, isTemplate);
      setReflectedString(self, 'shadowrootadoptedstylesheets', toDOMString(v, false, "Failed to set the 'shadowRootAdoptedStyleSheets' property on 'HTMLTemplateElement': "));
    }, 'set shadowRootAdoptedStyleSheets'),
    enumerable: true,
    configurable: true
  });
  exposeInterface('HTMLDocument', Document);
  // `CharacterData` and `Comment` are real classes (dom-nodes.js sets the
  // globals): the prototype chain is Text/Comment → CharacterData → Node, so
  // `instanceof` + the prototype-chain conformance tests hold. (Previously both
  // were aliased to `Text`, collapsing the chain and making Comment a Text.)

  // `Window` — the interface whose prototype the window's global inherits from (window.js `prepareWindowInterface`):
  // `self.constructor === Window`, `self instanceof Window` and the class string are its prototype's.
  exposeInterface('Window', function Window() { throw new TypeError("Failed to construct 'Window': Illegal constructor"); });

  // The legacy factory functions of HTML: `new Option(…)` (§4.10.10) — Stimulus controllers / select refresh paths build
  // replacement options with it; `new Image(…)` (§4.8.3) — ProseMirror's image-paste preload and a long tail of image
  // loaders probe loadability with it; `new Audio(…)` (§4.8.10) — Mastodon's sounds middleware builds one at
  // module-init time and appends `<source>`s to it.
  // (…each its arguments converted first, as Web IDL's overload resolution converts them, and then its element made)
  defineLegacyFactoryFunction('Option', 0, interfaces.HTMLOptionElement.prototype, (text, value, defaultSelected, selected) => {
    text = text === undefined ? '' : toDOMString(text, false, "Failed to construct 'Option': ");
    if (value !== undefined) value = toDOMString(value, false, "Failed to construct 'Option': ");
    defaultSelected = toBoolean(defaultSelected);
    selected = toBoolean(selected);
    const o = createElementIn(globalThis.document, HTML_NS, null, 'option', undefined, null);
    if (text !== '') setTextContent(o, text);
    if (value !== undefined) setAttribute(o, 'value', value);
    if (defaultSelected) setAttribute(o, 'selected', '');
    // Its SELECTEDNESS the 4th argument, the dirtiness flag left unset — NOT `o.selected =`, whose setter marks it
    // dirty: initialised, it is not re-derived from the `selected` content attribute, and not dirty, a later change of
    // that attribute still drives `.selected` (option-element-constructor "does not set dirtiness").
    setSelectedness(o, selected);
    setStateBit(o, STATE_SELECTED_INIT, true);
    return o;
  });
  defineLegacyFactoryFunction('Image', 0, interfaces.HTMLImageElement.prototype, (width, height) => {
    if (width !== undefined) width = toUnsignedLong(width, "Failed to construct 'Image': ");
    if (height !== undefined) height = toUnsignedLong(height, "Failed to construct 'Image': ");
    const img = createElementIn(globalThis.document, HTML_NS, null, 'img', undefined, null);
    if (width !== undefined) setAttribute(img, 'width', String(width));
    if (height !== undefined) setAttribute(img, 'height', String(height));
    return img;
  });
  defineLegacyFactoryFunction('Audio', 0, interfaces.HTMLAudioElement.prototype, (src) => {
    if (src !== undefined) src = toDOMString(src, false, "Failed to construct 'Audio': ");
    const audio = createElementIn(globalThis.document, HTML_NS, null, 'audio', undefined, null);
    setAttribute(audio, 'preload', 'auto');
    if (src !== undefined) setAttribute(audio, 'src', src);
    return audio;
  });
}
