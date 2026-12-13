import { HTML_NS, SVG_NS } from './constants.js';
import { localNameOf, namespaceOf, nidOf, nodeArgOf, pseudoOf, originOf } from './node-identity.js';
import { dom, listFirst } from './engine.js';

// What preparing a script element (`__dom.prepareScript`) found it is to do: nothing, fire `error`, run as a classic script, as a
// module, register its import map.
export { PREPARE_NONE, PREPARE_ERROR, PREPARE_CLASSIC, PREPARE_MODULE, PREPARE_IMPORT_MAP } from './generated/engine/script.js';
export {
  BY_SCRIPT, BY_PARSER, BY_PARSER_LIST, SCRIPT_ALREADY_STARTED, SCRIPT_PARSER_INSERTED, SCRIPT_NOT_FORCE_ASYNC,
  SCRIPT_RUN, SCRIPT_FROM_EXTERNAL_FILE
} from './generated/engine/script.js';

// True iff `node` is in a Document subtree (shadow-including): the engine's answer (a fast call, element_state.rs
// `is_connected`) — a generated box's holder answering as its element.
export function isConnected(node) {
  if (node == null) return false;
  if (pseudoOf(node) !== undefined) node = originOf(node);
  return dom.isConnected(nidOf(node));
}

// Whether `el` is a script element — an HTML or SVG one, `script` its local name: what runs, and what a parser starts.
// (Not its lowercased tag name: `createElementNS(XHTML, 'SCRIPT')` is an HTMLUnknownElement, which Chrome runs no
// script of.)
export function isScriptElement(el) {
  return localNameOf(el) === 'script' && (namespaceOf(el) === HTML_NS || namespaceOf(el) === SVG_NS);
}
// …and what it is, by its `type` and `language` (HTML "prepare the script element" steps 8-12) — the engine's (script.rs):
// a data block or speculation rules, which run as nothing, a classic script, a module, an import map.
export {
  DATA_BLOCK as SCRIPT_DATA_BLOCK, CLASSIC as SCRIPT_CLASSIC, MODULE as SCRIPT_MODULE, IMPORT_MAP as SCRIPT_IMPORT_MAP
} from './generated/engine/script.js';
// …and who prepares it (script.rs `BY_*`): a script, the parser at its end tag, the after-parse pass from its lists.
export function scriptTypeOf(el) {
  return dom.scriptType(nidOf(el));
}
// …and the URL it names its source by, as written: an HTML one's `src`, an SVG one's `href`; undefined for an inline one.
export function scriptSourceOf(el) {
  return dom.scriptSource(nidOf(el));
}
// …and its flags (HTML §4.12.1.1), the engine's too: "already started", parser-inserted (its parser document), whether it
// is NOT "force async" — which it is made with — and whether the after-parse pass has run it.
export function scriptFlag(el, flag) {
  return (dom.scriptFlags(nidOf(el)) & flag) !== 0;
}
export function setScriptFlag(el, flag, on) {
  dom.setScriptFlags(nidOf(el), flag, on ? flag : 0);
}

// `getElementById` — the engine's id search (collections.rs `elementById`), the first tree-order match under `root`
// (itself included), bypassing CSS selector parsing: the DOM spec takes any string verbatim, where a `#id` selector
// throws on non-identifier chars (Avo names index components with slashes, `avo/index/grid_item_component_<param>`,
// which Turbo's stream-replace targets).
export function findById(root, id) {
  if (!root) return null;
  // `getElementById`'s argument is a DOMString: `null` → "null", `undefined`
  // → "undefined" (WebIDL coercion), NOT an early no-match. An element whose
  // id is literally "null"/"undefined" must be found.
  const target = String(id);
  if (target.length === 0) return null;
  return listFirst(dom.elementById(nodeArgOf(root), target)) || null;
}

