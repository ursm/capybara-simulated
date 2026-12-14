// The realm's generations: what its memos key on and what tells the host a change was observable — the layout marks, the
// settle, tree and nodes generations, the rule set's, the marks of what its style engine was handed, and a word of flags
// beside them, the observations the realm owes at its next rendering update and the kinds of observers it has
// (`observationsAskable`).
//
// The `settleGen` counter bumps on every observable DOM/URL change (regardless of whether an MO is watching). The Ruby
// side compares it across a `settle` call to yield on the first observable change, matching the "1 paint = 1 observable
// moment" semantics real browsers offer to polling helpers.

import { foreignRealmOf, REALM as NATIVE_REALM } from './native-query-shadow.js';
import { dom, hostSteps, realmHooks } from './engine.js';

// The engine's buffer (dom.rs `Generations`, `__dom.generations`), the realm's own, which the engine moves with the
// changes it makes and the bindings with theirs — by index.
import {
  GEN_DIRTY, GEN_SUBTREE_MARKS, GEN_SETTLE, GEN_TREE, GEN_NODES, GEN_CASCADE, GEN_OBSERVATIONS, GEN_STYLE_STALE, GEN_STYLE_FED,
  GEN_SHADOWS_FED, GEN_SHADOWS_TREE, GEN_OBSERVERS, GEN_CONTAINERS
} from './generated/engine/dom.js';

const generations = () => dom.generations;
function bump(which) {
  const g = generations();
  g[which] = g[which] + 1;
}

// A change that can alter INHERITED style — a `class` or `style` write, or an attribute some selector reads — reaches
// what is measured INSIDE the element too: a SUBTREE mark, the expensive kind.
// Diagnostic: how many SUBTREE-scoped layout invalidations have happened — the elements a write marked with their
// subtrees, and those the style engine's restyle reached (`realmHooks.markRestyled`). Specs assert a paint-only or no-op
// class write does NOT increment it; geometry alone cannot distinguish "kept" from "recomputed equal".
hostSteps.subtreeMarks = () => generations()[GEN_SUBTREE_MARKS];
// …and the marker itself, for the callers that cannot IMPORT it: native-query-shadow.js, which this module imports
// (`markShownText`).
realmHooks.markLayoutDirty = (node, alsoSubtree) => markLayoutDirty(node, alsoSubtree);
// A change to `node` — and with `alsoSubtree`, to everything under it — for the realm whose arena it is in: a node
// adopted from another realm's document is laid out by its document's realm, whose gate has to hear of it whichever
// realm's setter made the change.
export function markLayoutDirty(node, alsoSubtree) {
  if (!node) return;
  const realm = foreignRealmOf(node);
  if (realm !== null) {
    realm.markLayoutDirty(node, alsoSubtree);
    return;
  }
  if (alsoSubtree) bump(GEN_SUBTREE_MARKS);
  bump(GEN_DIRTY);
}
NATIVE_REALM.markLayoutDirty = markLayoutDirty;
NATIVE_REALM.bumpSettleGen = (dataOnly) => bumpSettleGen(dataOnly);
// …and the `count` elements the style engine's restyle reached (`markRestyles`, layout.js — through the global, as
// layout.js imports nothing from here), each with its subtree.
realmHooks.markRestyled = (count) => {
  const g = generations();
  g[GEN_SUBTREE_MARKS] = g[GEN_SUBTREE_MARKS] + count;
  bump(GEN_DIRTY);
};

// (`dataOnly`: a text's data changed, and nothing else — which moves no collection of elements: the nodes' generation;
// `node` what changed, whose realm's generations move too where it is another's — a live collection of that realm keys
// on them, however this realm's wrapper of the node was written)
export function bumpSettleGen(dataOnly = false, node = null) {
  const realm = node && foreignRealmOf(node);
  if (realm) realm.bumpSettleGen(dataOnly);
  bump(GEN_SETTLE);
  bump(GEN_TREE);
  if (!dataOnly) bump(GEN_NODES);
  // An observable DOM change asks for a rendering update, as it does in a browser: this is the one
  // place every mutation funnels through, and IntersectionObserver / ResizeObserver targets can only
  // have changed when something changed. The scheduler raises ONE pending flag per frame and the update
  // itself returns immediately unless the geometry generation actually moved, so this is not a per-mutation
  // cost — but without it a target revealed by a class change (Avo's tabs unhide a lazy
  // `<turbo-frame>`) never fires, because the settle loop only steps when something is pending.
  const schedule = realmHooks.scheduleObservations;
  if (schedule) schedule();
}
// Read-only accessor for hot host-fn paths that want to memoise a
// derived value (e.g. a <select>'s implicit-default option) and
// invalidate it on the next observable DOM change.
export function currentSettleGen() { return generations()[GEN_SETTLE]; }
// The generation a memo of the TREE keys on: it moves with `settleGen` — every observable mutation — and with every
// change the streaming parser makes to the tree, which moves no settleGen (parser mutations are deliberately silent).
// Keyed on settleGen alone, a memo read by a parse-time script answered from the tree as it stood before the parse went
// on: `document.body.children` kept the length of the first read, and a sibling index missing every child parsed after
// it sent `nextElementSibling` round in a circle. ONE counter for the whole class, where each memo that met it had grown
// a parser key of its own.
export function currentTreeGen() { return generations()[GEN_TREE]; }
// …and the generation a live collection of nodes keys on (dom-collections.js): the tree generation, but for a change
// of a text's data, which can change no collection's members — writing the text of 2,000 spans read through
// `children[i]` re-walked the children at every write.
export function currentNodesGen() { return generations()[GEN_NODES]; }

// ── style-state generation ──────────────────────────────────────────────────
// The cascade matches selectors LIVE on every read, which is how a DYNAMIC pseudo-class takes effect at all —
// `:state()`, `:focus`, `:defined`. What those read that moves no other generation — an element's state, a control's
// live value, a custom validity or custom state, the target — moves the style-state one (`GEN_STYLE_STATE`) as the
// engine writes it (dom.rs `set_state`, `write_live_value`, …): the rendered-ness the engine keeps keys on it with the
// others (rendered.rs `Answered`). It is deliberately NOT `settleGen`: that one also drives the settle loop and the
// IntersectionObserver scheduler, and a focus change is not a reason to keep settling.
// …and the rule set's (`cascadeVersion`): moved where the cascade the realm's sheets make changed — the engine's to see
// for the document's (sheet_owners.rs `cascade_rekey`) — and where a change the document's cascade key cannot see does:
// a shadow root's own `<style>` / `adoptedStyleSheets`, a custom-element definition that flips what a STATIC
// pseudo-class matches (`:disabled` reads form-associatedness off the registry), an animation of a custom property.
// That hands the shadow trees' sheets to the engine again and re-keys every rule-set-keyed memo, without marking the
// document cascade stale, which would only walk every `<style>`/`<link>` to find its key unchanged.
export function bumpCascadeVersion() {
  bump(GEN_CASCADE);
}
export function currentCascadeVersion() { return generations()[GEN_CASCADE]; }
// …and beside them the marks of what the realm's style engine was handed (dom.rs `GEN_STYLE_*`): whether a read has to
// have it handed what changed first (sheet_feed.rs `fresh`) — its cascade stale, its rule set moved since its
// document's sheets were handed, or (where a shadow tree has a host) that or the tree since its shadow roots' were — or
// have it settled, as a style of the realm may ask a container its size (container_queries.rs `settle`).
export function styleFeedDue(shadowHosts) {
  const g = generations(), cascade = g[GEN_CASCADE];
  return g[GEN_STYLE_STALE] !== 0 || g[GEN_STYLE_FED] !== cascade || g[GEN_CONTAINERS] !== 0
    || (shadowHosts && (g[GEN_SHADOWS_FED] !== cascade || g[GEN_SHADOWS_TREE] !== g[GEN_TREE]));
}
// …and whether a change would owe this realm an observation it does not owe yet at its next rendering update: it has
// observers of a kind not owed (observations.rs) — read off the words with no call, as every observable change asks it.
export function observationsAskable() {
  const g = generations();
  return (g[GEN_OBSERVERS] & ~g[GEN_OBSERVATIONS]) !== 0;
}
// …and whether this realm has observers of `kinds` (observations.rs `INTERSECTION`, `RESIZE`): a rendering update with
// none of a kind asks the engine nothing of it.
export const observing = (kinds) => (generations()[GEN_OBSERVERS] & kinds) !== 0;
// …which the host's `settle` reads (V8Runtime#settle_gen) to yield on the first observable change.
hostSteps.settleGenGet = currentSettleGen;
