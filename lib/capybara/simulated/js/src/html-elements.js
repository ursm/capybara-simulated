// The HTML element interfaces' members that reflect no content attribute — the generated bindings take those
// (gen_bindings.mjs) — as the implementations dom-class-aliases.js installs them with. (The tabular data interfaces'
// are html-tables.js's, the form controls' html-forms.js's, the dialog's dialog.js's, the canvas's canvas.js's and the
// media elements' media.js's.)

import { HTML_NS, NODE_ELEMENT } from './constants.js';
import { liveHTMLCollection } from './dom-collections.js';
import {
  assignManualSlottables, collectByTagNameNS, constraintValidationMembers, embeddedSVGDocument, frameContentDocument,
  frameContentWindow, labelsOf, slotAssignedNodes, templateContent, tokenListOf, setInnerText, setTextContent, textContentOf, setAttribute, removeAttribute, createFactoryElement
} from './dom-nodes.js';
import { formForControl, labeledControlFor } from './form-helpers.js';
import { arenaAsk } from './cascade.js';
import { awaitImageDecode, childTextContent, imageDecodeError, realmMember, sameObject, sheetOfOwner } from './native-query-shadow.js';
import { MARQUEE_LOOP, UNSIGNED, reflectNumber, reflectString, reflectURL, setReflectedNumber, setReflectedString } from './reflect.js';
import { IntrinsicPromise } from './webidl.js';
import { setSheetDisabled, sheetDisabled } from './cssom.js';
import { attrsOf, nidOf, nodeTypeOf } from './node-identity.js';
import { SCRIPT_NOT_FORCE_ASYNC, scriptFlag, setScriptFlag } from './walk.js';
import { dom, listFilter, realmHooks } from './engine.js';
import { textTrackOf } from './text-tracks.js';
import { trustedHTML, trustedScriptText, trustedScriptURL } from './trusted-types.js';

export const htmlTitleElementMembers = {
  // (…its child text content; a write replaces its children with the text, as `textContent`'s)
  get_text: childTextContent,
  set_text(title, value) { setTextContent(title, value); }
};

export const htmlBaseElementMembers = {
  // (…parsed against the document's FALLBACK base URL, in its encoding: the engine's, hyperlinks.rs)
  get_href: (base) => dom.baseHref(nidOf(base))
};

export const htmlMapElementMembers = {
  get_areas: sameObject('areas', (map) => liveHTMLCollection(() => collectByTagNameNS(map, HTML_NS, 'area')))
};

export const htmlLabelElementMembers = {
  get_control: labeledControlFor,
  // (…its labeled control's form owner, not its own ancestor form's)
  get_form: (label) => dom.formAttribute(nidOf(label))
};

export const htmlLegendElementMembers = {
  // (…its parent fieldset's form owner — a direct parent only — not its own ancestor form's)
  get_form: (legend) => dom.formAttribute(nidOf(legend))
};

export const htmlDataListElementMembers = {
  get_options: sameObject('listOptions', (datalist) => liveHTMLCollection(() => collectByTagNameNS(datalist, HTML_NS, 'option')))
};

export const htmlEmbedElementMembers = {
  getSVGDocument: embeddedSVGDocument
};

export const htmlFrameElementMembers = {
  get_contentWindow: frameContentWindow,
  get_contentDocument: frameContentDocument
};

// A marquee's loop count, the engine's (reflect.rs `MARQUEE_LOOP`): its `loop` content attribute where that parses to an
// integer above zero, else −1 (forever) — and a new count, above zero or −1, written, any other ignored. Nothing
// animates a marquee here, so `start` / `stop` have no marquee to start or stop.
export const htmlMarqueeElementMembers = {
  get_loop: (marquee) => reflectNumber(marquee, 'loop', MARQUEE_LOOP, -1, 0, 0),
  set_loop: (marquee, value) => setReflectedNumber(marquee, 'loop', MARQUEE_LOOP, -1, value),
  start() {},
  stop() {}
};

// (…a meter's actual value, minimum, maximum, low, high and optimum points and a progress bar's current value and
// position: the engine's, of their content attributes — reflect.rs)
const meterValue = (which) => (meter) => dom.meterValue(nidOf(meter), which);
export const htmlMeterElementMembers = {
  get_value: meterValue(0),
  get_min: meterValue(1),
  get_max: meterValue(2),
  get_low: meterValue(3),
  get_high: meterValue(4),
  get_optimum: meterValue(5),
  get_labels: labelsOf
};

const progressValue = (which) => (progress) => dom.progressValue(nidOf(progress), which);
export const htmlProgressElementMembers = {
  get_value: progressValue(0),
  get_position: progressValue(2),
  get_labels: labelsOf
};

export const htmlTemplateElementMembers = {
  get_content: templateContent
};

export const htmlSlotElementMembers = {
  // (…flattened through nested slots and fallback content where `options.flatten` says)
  assignedNodes: (slot, options) => slotAssignedNodes(slot, options),
  assignedElements: (slot, options) => listFilter(slotAssignedNodes(slot, options), (n) => nodeTypeOf(n) === NODE_ELEMENT),
  assign(slot, nodes) { assignManualSlottables(slot, nodes); }
};

export const htmlTrackElementMembers = {
  // (…its text track's readiness, §4.8.13.5)
  get_readyState: (track) => dom.textTrackReadiness(track),
  get_track: textTrackOf
};

export const htmlStyleElementMembers = {
  // (…its sheet's disabled flag, CSSOM's — false, and a write nothing, with no sheet)
  get_disabled(style) {
    const sheet = sheetOfOwner(style);
    return sheet ? sheetDisabled(sheet) : false;
  },
  set_disabled(style, value) {
    const sheet = sheetOfOwner(style);
    if (sheet) setSheetDisabled(sheet, value);
  },
  get_blocking: tokenListOf('blocking'),
  get_sheet: sheetOfOwner
};

// HyperlinkElementUtils and HTMLHyperlinkElementUtils (HTML §4.6.4), an `<a>`'s, SVG's too, and an `<area>`'s: the components of the url its `href` content
// attribute is, each read off it and written back as the attribute — the engine's (hyperlinks.rs).
const component = (name) => (el) => dom.hyperlinkPart(nidOf(el), name);
const setComponent = (name) => (el, value) => {
  const href = dom.hyperlinkSet(nidOf(el), name, value);
  if (href !== null) setAttribute(el, 'href', href);
};
export const hyperlinkPartMembers = {
  get_origin: component('origin'),
  get_protocol: component('protocol'),
  set_protocol: setComponent('protocol'),
  get_username: component('username'),
  set_username: setComponent('username'),
  get_password: component('password'),
  set_password: setComponent('password'),
  get_host: component('host'),
  set_host: setComponent('host'),
  get_hostname: component('hostname'),
  set_hostname: setComponent('hostname'),
  get_port: component('port'),
  set_port: setComponent('port'),
  get_pathname: component('pathname'),
  set_pathname: setComponent('pathname'),
  get_search: component('search'),
  set_search: setComponent('search'),
  get_hash: component('hash'),
  set_hash: setComponent('hash')
};
const hyperlinkMembers = {
  ...hyperlinkPartMembers,
  get_href: component('href'),
  get_relList: tokenListOf('rel')
};

export const htmlAnchorElementMembers = {
  ...hyperlinkMembers,
  // (…its text content, both ways)
  get_text: (a) => textContentOf(a),
  set_text(a, value) { setTextContent(a, value); }
};

export const htmlAreaElementMembers = hyperlinkMembers;

export const htmlLinkElementMembers = {
  get_relList: tokenListOf('rel'),
  get_sizes: tokenListOf('sizes'),
  get_blocking: tokenListOf('blocking'),
  get_sheet: sheetOfOwner
};

export const htmlScriptElementMembers = {
  // (…true while it is "force async" — one no parser inserted, whose `async` no one has set — else its attribute's)
  get_async: (script) => !scriptFlag(script, SCRIPT_NOT_FORCE_ASYNC) || attrsOf(script).async != null,
  set_async(script, value) {
    setScriptFlag(script, SCRIPT_NOT_FORCE_ASYNC, true);
    if (value) setAttribute(script, 'async', '');
    else removeAttribute(script, 'async');
  },
  get_blocking: tokenListOf('blocking'),
  get_src: (script) => reflectURL(script, 'src'),
  set_src(script, value) { setReflectedString(script, 'src', trustedScriptURL(script, value, 'HTMLScriptElement src')); },
  // (…its child text content; a write replaces its children with the text, a Trusted Types sink — as `textContent` and
  // `innerText`, a script's own over every element's for that)
  get_text: childTextContent,
  set_text(script, value) { setTextContent(script, trustedScriptText(script, value, 'HTMLScriptElement text')); },
  get_textContent: textContentOf,
  set_textContent(script, value) { setTextContent(script, trustedScriptText(script, value ?? '', 'HTMLScriptElement textContent')); },
  get_innerText: (script) => realmHooks.innerText(script),
  set_innerText(script, value) { setInnerText(script, trustedScriptText(script, value, 'HTMLScriptElement innerText')); },
  // (…the script types this UA runs, the engine's: script.rs `scriptSupports`)
  supports: (_, type) => dom.scriptSupports(type)
};

// (…in the viewport: geometry.rs `image_position`)
const imagePosition = (axis) => arenaAsk(axis ? 'pageTop' : 'pageLeft', 0, (nid) => dom.imagePosition(nid, axis));
// `new Audio(…)` (HTML §4.8.10) — Mastodon's sounds middleware builds one at module-init time and appends `<source>`s to it.
export const htmlAudioElementMembers = {
  construct_Audio(src) {
    const audio = createFactoryElement('audio');
    setAttribute(audio, 'preload', 'auto');
    if (src !== undefined) setAttribute(audio, 'src', src);
    return audio;
  }
};
export const htmlImageElementMembers = {
  // `new Image(…)` (HTML §4.8.3) — ProseMirror's image-paste preload and a long tail of image loaders probe loadability
  // with it.
  construct_Image(width, height) {
    const img = createFactoryElement('img');
    // (…as its `width` and `height` set them: one past the longest a dimension attribute holds, 0 — Chrome, Firefox)
    if (width !== undefined) setReflectedNumber(img, 'width', UNSIGNED, 0, width);
    if (height !== undefined) setReflectedNumber(img, 'height', UNSIGNED, 0, height);
    return img;
  },
  get_x: imagePosition(0),
  get_y: imagePosition(1),
  get_width: (img) => dom.imageSize(img, false),
  get_height: (img) => dom.imageSize(img, true),
  get_naturalWidth: (img) => dom.imageNaturalSize(img, false),
  get_naturalHeight: (img) => dom.imageNaturalSize(img, true),
  // (…the engine's, HTML's: true with no `src` and no `srcset`, or an empty `src` and no `srcset`, or once the current
  // request is completely available or broken with none pending — image_requests.rs `image_complete`)
  get_complete: (img) => dom.imageComplete(img),
  // (…the current request's URL: the source selected, from its load's start; '' with none)
  get_currentSrc: (img) => dom.imageUrl(img) ?? '',
  // HTML's decode(), its checks in a microtask — behind the stable state an `src` set just before awaits: rejected with an
  // EncodingError where the document is not fully active, or the current request is broken, or none was ever made (Chrome
  // and Firefox: an `Image` with no source, csim-bench img13 `i7`); resolved where it is completely available, none pending
  // — the driver decodes at load — else as the request's response lands (`awaitImageDecode`: its `load` resolving it,
  // its `error` or its abort for another image rejecting it, image_requests.rs).
  decode: realmMember('decodeImage', (img) => new IntrinsicPromise((resolve, reject) => {
    const url = dom.imageDecodeUrl(img);
    realmHooks.queueMicrotask(() => {
      const decodes = dom.imageDecodes(img);
      if (decodes === false) reject(imageDecodeError());
      else if (decodes) resolve();
      else awaitImageDecode(img, resolve, reject, url);
    });
  }))
};

// An iframe's: its sandbox, its nested browsing context.
export const htmlIFrameElementMembers = {
  get_srcdoc: (frame) => reflectString(frame, 'srcdoc'),
  set_srcdoc(frame, value) { setReflectedString(frame, 'srcdoc', trustedHTML(frame, value, 'HTMLIFrameElement srcdoc')); },
  get_sandbox: tokenListOf('sandbox'),
  get_contentWindow: frameContentWindow,
  get_contentDocument: frameContentDocument,
  getSVGDocument: embeddedSVGDocument
};

// An object element's: the document it shows, where its resource is one, and its window; it is a listed element, its form owner and constraint validation the form controls'.
export const htmlObjectElementMembers = {
  ...constraintValidationMembers,
  get_form: (object) => formForControl(object) || null,
  get_contentDocument: frameContentDocument,
  get_contentWindow: frameContentWindow,
  getSVGDocument: embeddedSVGDocument
};
