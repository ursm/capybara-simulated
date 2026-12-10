import { localNameOf, namespaceOf } from './node-identity.js';

// What answers a request — the engine's choice (fetch_rules.rs `fetch_route`, sw-client.js `requestRoute`; a fetch()'s
// or an XHR's, fetch_request.rs `fetchRequest`, a preload too) — and the fact of a request it chooses by.
export { ROUTE_NETWORK, ROUTE_DATA, ROUTE_BLOB, ROUTE_REFUSED, ROUTE_SERVICE_WORKER, ROUTE_KEEPALIVE } from './generated/engine/fetch_rules.js';
export { ROUTE_PRELOADED, FETCH_CONTROLLED } from './generated/engine/fetch_rules.js';
export {
  OUTCOME_NETWORK as SW_OUTCOME_NETWORK, OUTCOME_NETWORK_ERROR as SW_OUTCOME_NETWORK_ERROR,
  OUTCOME_WAIT as SW_OUTCOME_WAIT, OUTCOME_BUFFERED as SW_OUTCOME_BUFFERED, OUTCOME_STREAMED as SW_OUTCOME_STREAMED
} from './generated/engine/extendable_events.js';
export {
  SRC_NETWORK, SRC_ASSET, SRC_SW_SYNC, SRC_SW_EVENT, SRC_SCHEME, S_NO_BODY, S_EMPTY, V_OK, V_FETCHED, V_CROSS_ORIGIN
} from './generated/engine/subresource_judge.js';

// What Handle Fetch makes of a request a service worker's rule routed (sw_router.rs), and what its fetch event comes to
// (extendable_events.rs `dispatched`, `fulfilled`).
export { ROUTE_RACE as SW_ROUTE_RACE, ROUTE_NETWORK as SW_ROUTE_NETWORK, ROUTE_CACHE as SW_ROUTE_CACHE } from './generated/engine/sw_router.js';

// …and what answering it does (`fetchHandled`): the answer goes to the client, its `handled` promise settles.
export { ANSWER as HANDLED_ANSWER, SETTLE as HANDLED_SETTLE } from './generated/engine/extendable_events.js';

// What a subresource's response comes to for the consumer that fetched it — the engine's verdict (subresource_judge.rs
// `judge`): the consumer, what answered (and what the bindings saw of its body), and the verdict's bits.
export {
  J_CLASSIC_SCRIPT, J_WORKER_IMPORT, J_SHEET, J_CSS_MODULE, J_LINK, J_PREFETCH, J_IMAGE, J_VIDEO, J_AUDIO, J_FONT,
  J_OBJECT
} from './generated/engine/subresource_judge.js';
export { J_CSS_IMAGE, J_EMBED, J_TIMED, J_MODULE_SCRIPT } from './generated/engine/subresource_plan.js';

// …and the fetches only a Resource Timing entry is filed for (resource_timing.rs `initiator_of`): a frame's document, a
// dedicated worker's main script (a module worker's `| WORKER_MODULE << 8`), a fetch() (a beacon's
// `| FETCH_BEACON << 8`), an XMLHttpRequest, an EventSource's connection.
import { J_FRAME, J_WORKER_SCRIPT, J_FETCH, J_XHR, J_EVENT_SOURCE, WORKER_MODULE, FETCH_BEACON } from './generated/engine/resource_timing.js';
export { J_FRAME, J_WORKER_SCRIPT, J_FETCH, J_XHR, J_EVENT_SOURCE, WORKER_MODULE, FETCH_BEACON };

// What processing a plugin element came to (subresource_obtain.rs `PLUGIN_*`): a resource to process, an `<object>`'s
// that failed, its fallback content shown or no longer.
export { PLUGIN_FOUND, PLUGIN_FAILED, PLUGIN_FALLBACK_CHANGED } from './generated/engine/subresource_obtain.js';

// The steps of a `<link>`'s or a `<style>`'s load (link_loads.rs): fire `load` or `error`, rebuild the cascade,
// flush the module loader's Resource Timing entries, end a style sheet blocking scripts, queue its next task — or queue it
// under a load gate.
export {
  FIRE as LINK_LOAD_FIRE, REBUILD as LINK_LOAD_REBUILD, FLUSH_TIMING as LINK_LOAD_FLUSH_TIMING,
  END_BLOCK as LINK_LOAD_END_BLOCK, QUEUE as LINK_LOAD_QUEUE, QUEUE_GATED as LINK_LOAD_QUEUE_GATED
} from './generated/engine/link_loads.js';

// DOM Node.nodeType constants. Matches the W3C / WHATWG numeric
// values verbatim so JS / Ruby callers comparing against the spec
// (e.g. `n.nodeType === 1`) work without translation.

export const NODE_ELEMENT  = 1;  // IDL: Node.ELEMENT_NODE
export const NODE_ATTRIBUTE = 2;  // IDL: Node.ATTRIBUTE_NODE
export const NODE_TEXT     = 3;  // IDL: Node.TEXT_NODE
export const NODE_CDATA    = 4;  // IDL: Node.CDATA_SECTION_NODE
export const NODE_PI       = 7;  // IDL: Node.PROCESSING_INSTRUCTION_NODE
export const NODE_COMMENT  = 8;  // IDL: Node.COMMENT_NODE
export const NODE_DOC      = 9;  // IDL: Node.DOCUMENT_NODE
export const NODE_DOCTYPE  = 10;  // IDL: Node.DOCUMENT_TYPE_NODE
export const NODE_FRAGMENT = 11;  // IDL: Node.DOCUMENT_FRAGMENT_NODE

// Element namespace URIs. Centralized here because several modules
// (dom-nodes, dom-class-aliases, form-helpers) all need to gate
// "HTML element" / "SVG element" checks on the exact namespace string.
export const HTML_NS = 'http://www.w3.org/1999/xhtml';
export const SVG_NS  = 'http://www.w3.org/2000/svg';
export const MATHML_NS = 'http://www.w3.org/1998/Math/MathML';
export const XLINK_NS  = 'http://www.w3.org/1999/xlink';
export const XML_NS    = 'http://www.w3.org/XML/1998/namespace';
export const XMLNS_NS  = 'http://www.w3.org/2000/xmlns/';

// Whether `el` is the HTML element of that local name — an SVG `<a>`, a MathML `<form>`, or the `FORM` `createElementNS`
// makes in the HTML namespace, none: `tagOf` is a lowercased local name of ANY namespace, so a check that means the
// HTML element asks this.
export const isHtml = (el, localName) => namespaceOf(el) === HTML_NS && localNameOf(el) === localName;
// …and the SVG one (an `<image>`, an `<a>`, the root `<svg>`).
export const isSvg = (el, localName) => namespaceOf(el) === SVG_NS && localNameOf(el) === localName;
// …and the local name of an HTML element — none of any other namespace — for a check that tells several apart.
export const htmlLocalName = (el) => (namespaceOf(el) === HTML_NS ? localNameOf(el) : undefined);

