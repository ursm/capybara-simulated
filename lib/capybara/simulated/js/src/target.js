// HTML "the target element" — what `:target` matches: a document's INDICATED PART for its fragment. The fragment is
// the document's own, set by what scrolls to one — a load, a fragment navigation, a traversal — and not by
// pushState / replaceState, which change the URL and leave the target where it was (Chrome, Firefox). The indicated
// part is looked for with the fragment as it stands, then percent-decoded: the first element of the document's tree
// (not a shadow tree) with that id, else the first HTML `<a>` with that name. A document never navigated to a URL of
// its own (a DOMParser / createHTMLDocument one) has none.
//
// The fragment is the engine's, kept with the realm's URL (realm_location.rs), which resolves the element as
// element_state.rs does for `:target` — the one definition the matcher and the invalidation hint (location.js) read.
import { arenaNid } from './native-query-shadow.js';
import { dom } from './engine.js';

// A new target fragment for the realm document — `hash` as `location.hash` spells it.
export function setTargetHash(hash) {
  if (dom) dom.setTargetHash(realmDocumentNid(), hash);
}

// …and one it was navigated to within itself, which it scrolls to — by a navigation a `navigate` listener made one within it
// (`intercepted`), to its top where that names nothing.
export function scrollToFragment(hash, intercepted = false) {
  if (dom) dom.scrollToFragment(realmDocumentNid(), hash, intercepted);
}

// The realm document's target, as its fragment resolves: after a load, which starts the arena afresh.
export function syncTargetFragment() {
  const nid = realmDocumentNid();
  if (nid >= 0) dom.setTargetHash(nid);
}
function realmDocumentNid() {
  const doc = globalThis.document;
  return dom && doc ? arenaNid(doc) : -1;
}
