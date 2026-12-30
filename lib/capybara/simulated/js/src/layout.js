// The layout's ENTRY, its WRITER and its READERS. The layout itself is the Rust walk (ext/csim_native/src/walk.rs, which
// builds a record per box from the arena and the style engine) laid out by ext/csim_native/src/layout.rs — what it
// models, and what it deliberately does not, is documented there. This module asks for a pass when a geometry read
// needs one (`ensureLayout`); the pass keeps its boxes in the arena, which every reader here asks (geometry.rs). A page the
// walk declines has the root's box alone, counted by reason (`hostSteps.nativeLayoutStats`).
//
// The page-visible geometry surface reads that layout through this module — `getBoundingClientRect` /
// `elementFromPoint` / `offset*` / `client*` / `scroll*`, the resolved CSSOM values that are used values, and the paint
// support (`recordPaint`) — so the driver and the page's own JS never disagree about where anything is. The geometry
// itself is native (geometry.rs: the boxes, the scroll shift, the transform chain, the scrollable overflow region;
// hit_test.rs: the painting order and the hit test; rendered.rs: what box an element generates); what stays here is
// the shape the CSSOM surface hands it out in.
//
// Frames compose ACROSS REALMS rather than across one tree: a frame document lays itself out in its
// own realm, against its container's content box as the viewport, and occlusion walks OUT one frame
// at a time (see "Frame (nested browsing context) geometry" below).
//
// Cost: laid out once per (settleGen, layout epoch, dirty sequence) — the gate in walk_ops.rs `lay_out` (inline / attribute
// edits bump settleGen; stylesheet / CSSOM edits the epoch; restyle marks the dirty sequence). It is
// pay-per-use for a page with no live IntersectionObserver: nothing lays out until something asks
// for geometry. A page that HAS one pays a pass per rendering update in which the DOM changed,
// because that is when observers are delivered (measured: a Discourse slice 6:20 → 7:14).

import { NODE_ELEMENT }                                  from './constants.js';
import {
  maybeVerifyArena, renderedBoxOf,
  scrollSizeOf, laidOutScrollSizeOf, paddingEdgeOffsetOf, clientBoxOf, frameViewportOf,
  pointerRectIn, clientRectsIn, offsetsIn,
  REALM as NATIVE_REALM
} from './native-query-shadow.js';
import {
  arenaAsk, isLaidOutNode, feedStyleEngineSheets,
  styleEngineBoxKind, markCascadeStale, BOX_NONE, BOX_INLINE
} from './cascade.js';
import { realmNested } from './realm-nesting.js';
import { currentViewport }                               from './media-query.js';
import { documentElementOf } from './document-tree.js';
import { obtainHost } from './obtain-host.js';
import { nidOf, nodeTypeOf } from './node-identity.js';
import {
  builtList, dom, hooksOf, hostSteps, listLength, listPush, newList, pageList, rawWindowOf, realmHooks
} from './engine.js';
import { regExpTest } from './intrinsics.js';
import { RECORD_PAINT } from './generated/engine/walk_ops.js';

// The page styled and laid out where what a pass reads moved since the last (walk_ops.rs `ensureLayout`), where its text
// landed with it — `records` `RECORD_PAINT`, laid out again for the pieces a painter draws; `nid` the node whose geometry is
// read, if one's is, for which skipped contents it is in are laid out too.
export function ensureLayout(records = 0, nid = undefined) {
  maybeVerifyArena();   // CSIM_ARENA_VERIFY: the arena mirrors the tree a pass is about to read
  dom.ensureLayout(records, nid);
}
// …asked by a reader in another realm holding a node of this one's arena, before it reads that node's geometry.
NATIVE_REALM.ensureLayout = ensureLayout;
// How the page was laid out (walk_ops.rs `LayoutCounts`) — and the check on what a pass reuses (`CSIM_NL_REUSE_VERIFY`,
// v8_runtime.rb `seed_layout`; a spec's `RustyRacer.steps.verifyLayoutReuse`).
hostSteps.nativeLayoutStats = () => dom.layoutStats();
hostSteps.layoutPasses = () => dom.layoutStats().passes;
hostSteps.verifyLayoutReuse = (on = true) => dom.verifyLayoutReuse(on);

// ── CSS-embedded image resources ─────────────────────────────────────────────────────────────
// The rendering-update pass: called from the event loop after the animation frame callbacks — the page styled as it
// stands, which is the rendering update's style update, and the images its restyles left owed fetched, by the engine
// (subresource_obtain.rs `fetchCssImages`), for a document with a root: one without has none fetched, but lets them go.
export function flushCssImages() {
  const doc = globalThis.document;
  const rooted = !!doc && !!documentElementOf(doc);
  if (rooted) feedStyleEngineSheets();
  dom.fetchCssImages(rooted ? nidOf(doc) : null, obtainHost());
}
realmHooks.flushCssResources = flushCssImages;

// Force the next geometry query to lay out again. The gate is keyed on generations, none of which moves when the WINDOW
// is resized or when this document's container frame is, so whoever changes a viewport says so explicitly.
export function invalidateLayout() {
  const doc = globalThis.document;
  if (!doc) return;
  dom.forgetLayout();
  // (…a viewport that moved is a rendering change both kinds of observation may see)
  if (typeof realmHooks.scheduleObservations === 'function') realmHooks.scheduleObservations();
}

// Where each text piece LANDED is what the text geometry is read off (a caret from a point, a range's rects —
// text_geometry.rs), which every pass records, and what a painter draws, the page laid out again for it with nothing
// dirtied — the walk splices back what did not change, the marks of its text runs included, and the layout puts back
// measures that hold its pieces (walk.rs `splice`, layout.rs `Measured::texts`), so what such a pass does again is what
// changed since the last.
export const recordPaint = () => ensureLayout(RECORD_PAINT);

// A `display: contents` element generates NO BOX of its own — only its children's boxes are in the tree — so every
// page-visible geometry read has to say so itself, whatever box it still holds: Chrome reports a zero
// `getBoundingClientRect`, no client rects, `offsetWidth` / `offsetHeight` 0 and a null `offsetParent` for one. `<slot>`
// is `display: contents`, so this is every web component's slot. (Nor does a `display: none` one, which no layout gave
// a box.) Its own style says so, with nothing laid out (rendered.rs `box_kind`).
function generatesBox(el) {
  return styleEngineBoxKind(el) !== BOX_NONE;
}
realmHooks.generatesBox = (el) => nodeTypeOf(el) === NODE_ELEMENT && generatesBox(el);

// `el`'s border box as the page MEASURES it (geometry.rs `rendered_box`): in VIEWPORT coordinates, where the scrolls
// above it carried it and under every transform on the way — `null` when it generates none. A transform does not move
// a box in flow, but it moves what `getBoundingClientRect`, `getClientRects` and a hit test see. A box in no arena —
// an ANONYMOUS one — is carried as a box its container holds.
const BOX = new Float64Array(4);
function renderedBox(el) {
  return renderedBoxOf(el, BOX) ? { x: BOX[0], y: BOX[1], width: BOX[2], height: BOX[3] } : null;
}

// The topmost element whose box paints at the VIEWPORT point (vx, vy) — laid out, not clipped away there, not
// `pointer-events: none` or `visibility: hidden` — or the root, whose canvas is under everything (hit_test.rs `hit`).
export function hitTest(vx, vy) {
  ensureLayout();
  return dom.hitTest(vx, vy);
}
// What the driver's pointer aimed at `el` at the viewport point lands on where that is inside it, or `el` has no size or
// is clipped away there, else `el` itself (hit_test.rs `pointerTarget`).
export function pointerTargetOf(el, vx, vy) {
  ensureLayout(0, nidOf(el));
  return dom.pointerTarget(nidOf(el), vx, vy);
}
// The caret's rect at (`node`, `offset`) in the viewport, [x, y, width, height] (`caret_rect`) — at the end of the line
// a wrap ends there, with `upstream` — or null…
export function caretRectOf(node, offset, upstream = false) {
  if (nidOf(node) == null) return null;
  ensureLayout(0, nidOf(node));
  const r = dom.caretRect(nidOf(node), offset, upstream);
  return r ? [r[0], r[1], r[2], r[3]] : null;
}
// …and a range's client rects, each [x, y, width, height] in the viewport (ranges.rs `range_rects`).
export function rangeRectsOf(range) {
  ensureLayout();
  const flat = dom.rangeRects(range, false) ?? pageList();
  const n = listLength(flat), out = newList();
  for (let i = 0; i < n; i += 4) listPush(out, [flat[i], flat[i + 1], flat[i + 2], flat[i + 3]]);
  return builtList(out);
}
// …and the one rect around them its `getBoundingClientRect` answers, [x, y, width, height] (ranges.rs `bounding_rect`).
export function rangeBoundingRectOf(range) {
  ensureLayout();
  return dom.rangeRects(range, true) ?? [0, 0, 0, 0];
}
// Where the last line-wise move left the caret — the x a vertical move set out from, and whether a place a wrap ends one
// line and starts the next is the end of the first — is the engine's (text_geometry.rs `CaretMove`): a move is
// { node, offset, x, upstream }, which its caller keeps once it has set the selection to it (`rememberCaretMove`)…
export function rememberCaretMove(move) {
  dom.caretMoveKeep(nidOf(move.node), move.offset, move.x, move.upstream);
}
// …and which anything else that sets the selection ends — another key, a press, a script's (Chrome).
export function forgetCaretMove() {
  if (dom) dom.caretMoveForget();
}

// `Selection.modify()`'s motion from (`node`, `offset`) by `granularity` in `direction` — the engine's (text_geometry.rs
// `modify_target`): `[forward]` where it moves nowhere, `[forward, [node], offset, x, upstream]` where it moves, and
// undefined for a direction or a granularity it does not know.
export function selectionModifyTarget(node, offset, direction, granularity) {
  if (nidOf(node) == null) return undefined;
  // (…laid out for a line-wise move alone: by a character or a word it steps through the rendered text, which wants the
  // style engine's sheets and no layout)
  const by = String(granularity);
  if (regExpTest(/^(?:line|paragraph|lineboundary)$/i, by)) ensureLayout();
  feedStyleEngineSheets();
  return dom.selectionModifyTarget(nidOf(node), offset, String(direction), by);
}

// Whether `el` is displayed as a WebDriver says it is — Capybara's `Node#visible?` (displayed.rs `displayed_op`): of
// this document, or of the realm's whose tree it is in. (…laid out only where that has to say)
export const isDisplayed = arenaAsk('displayed', false, (nid) => {
  const answer = dom.displayed(nid, false);
  if (answer !== undefined) return answer === true;
  ensureLayout();
  return dom.displayed(nid, true) === true;
});

// Whether a click at `el`'s centre would not land on it, here or in the documents its frame is in (hit_test.rs `obscured`).
export const isObscured = arenaAsk('obscured', true, (nid) => dom.obscured(nid));

// A frame's viewport is its container's content box as the parent's document lays it out NOW (viewport.rs), so whatever
// reads it or is styled or laid out against it takes it first (cascade.js `feedStyleEngineSheets`, sheet_feed.rs `styled`,
// media-query.js `currentViewport`): a container its parent's script has just resized is another size to `innerWidth`, to `@media`
// and to a box in the frame at once (Chrome and Firefox), and `resize` waits for the rendering update. A container with
// no box (`display: none`) gives none: that window keeps the size it had (viewport.rs `give`). The parent realm is asked
// through its hooks, which are no Window member: a cross-origin frame is sized by its container all the same.
realmHooks.takeFrameViewport = () => {
  if (!realmNested() || dom.frameViewportStands()) return;
  const fe = realmHooks.frameContainer;
  // (…none of a parent whose realm is torn down: this document its own top then)
  const par = realmHooks.parent;
  const hooks = fe && par && par !== globalThis ? hooksOf(rawWindowOf(par)) : undefined;
  if (typeof hooks?.frameContentBox !== 'function') return;
  const box = hooks.frameContentBox(fe);
  if (!dom.frameViewportGive(box ? box.width : null, box ? box.height : null)) return;
  invalidateLayout();
  markCascadeStale();
};

// Parent-realm entry point (called from a CHILD realm): this frame's content box in THIS document's viewport coords,
// which is the child document's viewport (geometry.rs `frame_viewport`) — everything a page inside a frame resolves
// against, percentages, media queries, `innerWidth`, hangs off it.
const FRAME = new Float64Array(4);
export function frameContentBox(frameEl) {
  if (!frameEl || nodeTypeOf(frameEl) !== NODE_ELEMENT) return null;
  ensureLayout();
  return frameViewportOf(frameEl, FRAME) ? { x: FRAME[0], y: FRAME[1], width: FRAME[2], height: FRAME[3] } : null;
}

// The size of the viewport this document lays out against — the window viewport (1024x768 until
// `resize_to` says otherwise), or the container frame's content box. CSSOM reports it as the ROOT
// element's clientWidth/clientHeight (the standards-mode rule), which is the idiom apps use to
// read "how big is the window".
//
// Deliberately does NOT force a layout pass of this document. The answer never depends on one:
// `currentViewport()` is the engine's, the read a pass makes too — and this engine models no classic
// scrollbars, so no content overflow can shave the root's client box (the one way the viewport
// COULD depend on layout in a real browser). The force was measurably expensive: floating-UI
// libraries read `innerWidth`/root `clientWidth` from rAF/scroll cycles between mutations, and
// each such read ran a full document pass — 3,211 of Avo's 11,680 real passes (27%) had a
// viewport read as their forcer. Callers that go on to read boxes (IntersectionObserver's
// observations, rectOf) force their own pass, so dropping this one changes no observable geometry.
export function viewportSize() {
  return currentViewport();
}

// The scrollable overflow region of `el` as a width/height (geometry.rs `scroll_size`): the distance from the edge it
// SCROLLS FROM to the far end of what is reachable from there. That is what scrollWidth / scrollHeight report — at
// least the client box, larger when content overflows it, and nothing at all for content that overflows BEHIND the
// scroll origin — and 0 x 0 for an element with no box, or a non-replaced inline one (Chrome's `<span>`).
const SIZE = new Float64Array(2);
export function contentExtent(el) {
  if (!el || nodeTypeOf(el) !== NODE_ELEMENT) return { width: 0, height: 0 };
  ensureLayout(0, nidOf(el));
  return scrollSizeOf(el, SIZE) ? { width: SIZE[0], height: SIZE[1] } : { width: 0, height: 0 };
}
// …and as laid out, its zoom applied (geometry.rs `laidOutScrollSize`): in the viewport's pixels — the root's, which is the
// viewport's scrolling area (`documentElement.scrollHeight` under `html { zoom: 2 }` is twice its content's: Chrome and
// Firefox) and as tall as a full-page screenshot is.
export function laidOutExtent(el) {
  if (!el || nodeTypeOf(el) !== NODE_ELEMENT) return { width: 0, height: 0 };
  ensureLayout(0, nidOf(el));
  return laidOutScrollSizeOf(el, SIZE) ? { width: SIZE[0], height: SIZE[1] } : { width: 0, height: 0 };
}
// …and where the viewport point (`x`, `y`) is from the corner of its padding edge (geometry.rs `padding_edge_offset_op`),
// `{x, y}`: from the viewport's own, for an element with no box or drawn at no size (Chrome 159; Firefox 162 has 0).
const PADDING_OFFSET = new Float64Array(2);
export function paddingEdgeOffset(el, x, y, content) {
  if (!el || nodeTypeOf(el) !== NODE_ELEMENT || !isLaidOutNode(el)) return { x, y };
  ensureLayout(0, nidOf(el));
  return paddingEdgeOffsetOf(el, PADDING_OFFSET, x, y, content) ? { x: PADDING_OFFSET[0], y: PADDING_OFFSET[1] } : { x, y };
}
// CSSOM View's client box of `el` (geometry.rs `client_box`): `{left, top, width, height}` — `clientLeft` /
// `clientTop` / `clientWidth` / `clientHeight`, the padding box and the borders it lies inside, or a table's border
// box — all 0 for an element with none: one with no box, a box-less one, a non-replaced inline one. Those last two say
// so by their own style without anything laid out — a page reading a span's `clientWidth` after every write would
// otherwise lay it out each time.
const CLIENT = new Float64Array(4);
const NO_CLIENT_BOX = Object.freeze({ left: 0, top: 0, width: 0, height: 0 });
export function clientBox(el) {
  if (!el || nodeTypeOf(el) !== NODE_ELEMENT) return NO_CLIENT_BOX;
  const kind = styleEngineBoxKind(el);
  if (kind === BOX_NONE || kind === BOX_INLINE) return NO_CLIENT_BOX;
  ensureLayout(0, nidOf(el));
  if (!clientBoxOf(el, CLIENT)) return NO_CLIENT_BOX;
  return { left: CLIENT[0], top: CLIENT[1], width: CLIENT[2], height: CLIENT[3] };
}
// CSSOM View's offsets of `el` (geometry.rs `offsets`): `{ parent, left, top, width, height }` — the offsetParent, the
// position from its padding edge and the border-box size, in layout space — or none at all (null, 0s) for an element
// with no box.
const OFFSETS = new Float64Array(5);
const NO_OFFSETS = Object.freeze({ parent: null, left: 0, top: 0, width: 0, height: 0 });
export function offsetsOf(el) {
  if (!el || nodeTypeOf(el) !== NODE_ELEMENT || !isLaidOutNode(el)) return NO_OFFSETS;
  ensureLayout(0, nidOf(el));
  if (!offsetsIn(el, OFFSETS)) return NO_OFFSETS;
  const parent = OFFSETS[0] < 0 ? null : dom.nodeOf(OFFSETS[0]);
  return { parent, left: OFFSETS[1], top: OFFSETS[2], width: OFFSETS[3], height: OFFSETS[4] };
}
// The element's rendered pieces, viewport-relative: one rect per line a fragmented inline
// broke over, and its single box otherwise. `getClientRects` reports exactly this — every
// RENDERED element has at least one box, even a zero-sized one (an empty `<span>` alone in a
// block is `[0, 0, 0, 0]` in Chrome, and one rect, not none), and one that isn't rendered has
// none at all.
export function clientRectsOf(el) {
  if (!el || nodeTypeOf(el) !== NODE_ELEMENT || !isLaidOutNode(el)) return pageList();
  ensureLayout(0, nidOf(el));
  const f = clientRectsIn(el) || pageList(), n = listLength(f), out = newList();
  for (let k = 0; k + 3 < n; k += 4) listPush(out, { x: f[k], y: f[k + 1], width: f[k + 2], height: f[k + 3] });
  return builtList(out);
}

// The box a synthetic POINTER is aimed at, `{x, y, width, height}`: its first client rect clipped to the viewport
// (geometry.rs `pointer_rect`).
const POINTER = new Float64Array(5);
export function pointerRectOf(el) {
  ensureLayout(0, nidOf(el));
  pointerRectIn(el, POINTER);
  return { x: POINTER[0], y: POINTER[1], width: POINTER[2], height: POINTER[3], clipped: POINTER[4] !== 0 };
}

// The element's border box as a viewport-relative `{x, y, width, height}` — Capybara's `Node#rect`, which backs the
// spatial selectors (`:above` / `:below` / `:left_of` / `:right_of` / `:near`) and coordinate drag — a zero rect for an
// element that is not laid out.
export function rectOf(el) {
  const ZERO = { x: 0, y: 0, width: 0, height: 0 };
  if (!el || nodeTypeOf(el) !== NODE_ELEMENT || !isLaidOutNode(el)) return ZERO;
  ensureLayout(0, nidOf(el));
  return renderedBox(el) || ZERO;
}

// The scrolls that bring a box into view and a driver's (scroll_into_view.rs), each of the realm whose tree the element is
// in: CSSOM View's `scrollIntoView`, aligned as `block` and `inline` name; the one a driver makes before it interacts with
// an element, where it is not in view — whether it scrolled — centring it, or (`nearest`) by the least move; and Capybara's
// `scroll_to`, by an offset or to a point or a named place. The caret shown in `root`, a textarea or an
// editing host.
export const scrollIntoView = arenaAsk('scrollIntoView', undefined, (nid, el, block, inline) => dom.scrollIntoView(nid, block, inline));
export const ensureInView = arenaAsk('ensureInView', false, (nid, el, nearest) => dom.scrollIntoViewIfNeeded(nid, nearest));
export const driverScrollBy = arenaAsk('driverScrollBy', undefined, (nid, el, dx, dy) => dom.driverScrollBy(nid, dx, dy));
export const driverScrollTo = arenaAsk('driverScrollTo', undefined, (nid, el, position, x, y) => dom.driverScrollTo(nid, position, x, y));
export const revealCaret = (root, node, offset, paged) => dom.revealCaret(nidOf(root), nidOf(node), offset, paged);
export const revealOption = (select, option) => dom.revealOption(nidOf(select), nidOf(option));
