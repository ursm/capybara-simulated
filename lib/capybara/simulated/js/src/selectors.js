// querySelector(All) / matches / closest, and a style sheet rule's match: selector.rs — Servo's `selectors` crate over
// the arena, the parser and matcher the style system matches with — answers every selector; one it does not parse is a
// SyntaxError. The arena hands back the nodes it found. Each op is handed the node itself, and reads from it what it
// matches by — its slot, the realm whose tree it is in, and its document's mode: in a quirks-mode document a class or id
// selector matches ASCII case-insensitively (Selectors 4 §6.6 / §6.7), and in an XML one no type selector or attribute
// name folds case (document_state.rs `document_mode`) — in the one call.

import { NODE_DOC, NODE_FRAGMENT } from './constants.js';
import { documentElementOf } from './document-tree.js';
import { DOMException } from './dom-exception.js';
import { nodeArgOf, nodeTypeOf } from './node-identity.js';
import { dom } from './engine.js';
import { stringIndexOf, stringReplaceAll } from './intrinsics.js';
// The selector argument (a WebIDL DOMString), its NULs U+FFFD as CSS's input preprocessing has them.
function selectorString(sel) {
  if (typeof sel !== 'string') sel = String(sel);
  return stringIndexOf(sel, '\x00') === -1 ? sel : stringReplaceAll(sel, '\x00', '�');
}
// The SyntaxError of `member` of `iface` for `sel`, which is no selector — in the words a browser's binding has
// (Chrome's: "Failed to execute 'querySelector' on 'Document': 'div[' is not a valid selector.").
function invalidSelector(member, iface, sel) {
  return new DOMException(invalidSelectorWords(member, iface, sel), 'SyntaxError');
}
const invalidSelectorWords = (member, iface, sel) =>
  "Failed to execute '" + member + "' on '" + iface + "': '" + sel + "' is not a valid selector.";
// (…the interface a container's ParentNode members are on)
function containerInterface(container) {
  switch (nodeTypeOf(container)) {
    case NODE_DOC:      return 'Document';
    case NODE_FRAGMENT: return 'DocumentFragment';
    default:            return 'Element';
  }
}
// (…an Error where no live realm's tree holds the node)
const noArena = () => new Error('[csim] no arena holds the node a selector is matched against');


// querySelector(All) on `container` (a Document, DocumentFragment or Element): its descendant elements, `:scope` the
// container — a Document's being its root element. Null where `sel` is no selector.
function select(container, sel, firstOnly) {
  const scope = nodeTypeOf(container) === NODE_DOC ? documentElementOf(container) : container;
  const found = dom.query(nodeArgOf(container), sel, firstOnly, scope);
  if (found === undefined) throw noArena();
  return found;
}
export function selectAll(container, sel) {
  sel = selectorString(sel);
  const found = select(container, sel, false);
  if (found === null) throw invalidSelector('querySelectorAll', containerInterface(container), sel);
  return found;
}
export function selectFirst(container, sel) {
  sel = selectorString(sel);
  const found = select(container, sel, true);
  if (found === null) throw invalidSelector('querySelector', containerInterface(container), sel);
  return found.length ? found[0] : null;
}
// The driver's find (host-queries.js `query`): `selectAll`'s elements, or — where `sel` is no selector — the words of
// the SyntaxError a page's `querySelectorAll` would throw, which the driver raises as Capybara's invalid selector: a
// string, not a throw, so no other exception passes for one.
export function findAll(container, sel) {
  sel = selectorString(sel);
  const found = select(container, sel, false);
  return found === null ? invalidSelectorWords('querySelectorAll', containerInterface(container), sel) : found;
}

// `el.matches(sel)` — `:scope` the element itself (the context object). A non-element matches nothing, nor does a node
// no live realm's tree holds. `member` the name it is called by (`matches`, `webkitMatchesSelector`).
export function matchesSelector(el, sel, member) {
  sel = selectorString(sel);
  const hit = dom.matches(el, sel);
  if (hit === null) throw invalidSelector(member, 'Element', sel);
  return hit === true;
}
// `el.closest(sel)`: the nearest inclusive ancestor element matching, `:scope` the element itself.
export function closestSelector(el, sel) {
  sel = selectorString(sel);
  const hit = dom.closest(el, sel);
  if (hit === false) throw invalidSelector('closest', 'Element', sel);
  if (hit === undefined) throw noArena();
  return hit === -1 ? null : hit;
}
