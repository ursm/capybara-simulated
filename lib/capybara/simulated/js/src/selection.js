// The Selection API, generated from its IDL: a document's selection, the one range a script or the user selected in it
// (or none) and the direction it was selected in — the engine's (selection.rs), which says what each member reads and
// which range a change selects, its points set on a new range the bindings make for it. Every Document with a browsing
// context has one, and here that is this realm's document alone — a document a DOMParser or `createHTMLDocument` made
// has none (its `getSelection` null), and `document.open()` keeps it. The range is held by reference: a script's changes
// to it are the selection's, and so are the DOM's, which update it as the live range it is.
//
// A change to it schedules a `selectionchange` at the document — a task, one at a time (Selection API §"Scheduling
// selectionchange event") — as a text control's own selection does at the control.

import { forgetCaretMove, rememberCaretMove, selectionModifyTarget } from './layout.js';
import { Event } from './events.js';
import { asciiLower } from './ascii.js';
import { NODE_ELEMENT } from './constants.js';
import { fireEvent } from './dispatch.js';
import { defineSelection } from './generated/bindings.js';
import { PLATFORM, slotsOf } from './webidl.js';
import {
  RANGE_BOTH,
  RANGE_END,
  RANGE_START,
  StaticRange,
  boundaryNid,
  deleteRangeContents,
  focusElement,
  newRange,
  setRangePoint
} from './dom-nodes.js';
import { DOMException } from './dom-exception.js';
import { nidOf, nodeTypeOf } from './node-identity.js';
import { defaultViewOf } from './document-state.js';
import { dom, hooksOf, hostSteps, listMap, pageList, realmHooks } from './engine.js';
import { InternalWeakMap } from './intrinsics.js';
import {
  ANCHOR_NODE, ANCHOR_OFFSET, FOCUS_NODE, FOCUS_OFFSET, IS_COLLAPSED, RANGE_COUNT, TYPE, DIRECTION, RANGE,
  COUNTED_RANGE, FOCUS, CONNECTED_RANGE, TEXT
} from './generated/engine/selection.js';

// The directions a range is selected in.
// not IDL
import { FORWARD, BACKWARD } from './generated/engine/selection.js';

// What a change came to (`selectionCollapse` …): nothing, a change — a selectionchange, and what a line-wise move left
// the caret with ended (layout.js `forgetCaretMove`) — or an error to throw, of `member`'s (`offset` the one it was
// given, where it names one).
import { CHANGED, UNMOVED, EMPTY, DOCTYPE, OFFSET, NOT_FOUND } from './generated/engine/selection.js';

// ── Scheduling selectionchange ──────────────────────────────────────────────────────────────────────────────────────────
// At a document or a text control, one at a time — its "has scheduled selectionchange event" flag and the task that
// fires it the engine's (selection.rs `scheduleSelectionChange`), the event fired here.
export function scheduleSelectionChange(target) {
  dom.scheduleSelectionChange(target, false);
}
hostSteps.fireSelectionChange = (target) => {
  dom.scheduleSelectionChange(target, true);
  // (…an element's bubbles, a document's does not; the UA's, so trusted)
  fireEvent(target, new Event('selectionchange', { __proto__: null, bubbles: nodeTypeOf(target) === NODE_ELEMENT, cancelable: false }));
};

// ── Selection ───────────────────────────────────────────────────────────────────────────────────────────────────────────
// A selection's slots: its document, and its state, the engine's (`__dom.SelectionBase`).
const selectionOf = (o) => slotsOf(o, 'Selection');

// What a member reads (`selectionGet`), by the code the engine names it with.
const read = (s, member) => dom.selectionGet(s.state, member);
// (…the realm's one selection's range kept beside it as each change leaves it — whether a Range write is to it, which
// every one asks, `realmHooks.isSelectionRange`, with no call into the engine)
let selectedRange = null;
function changed(s, outcome, member, offset, told = true) {
  if (outcome === CHANGED || outcome === UNMOVED) {
    selectedRange = read(s, RANGE);
    forgetCaretMove();
    if (told && outcome === CHANGED) scheduleSelectionChange(s.document);
    return;
  }
  const fail = (message, name) => new DOMException(`Failed to execute '${member}' on 'Selection': ${message}`, name);
  if (outcome === EMPTY) throw fail('there is no selection.', 'InvalidStateError');
  if (outcome === DOCTYPE) throw fail('the node is a doctype.', 'InvalidNodeTypeError');
  if (outcome === OFFSET) {
    throw fail(offset === undefined ? "The offset is larger than the node's length." : `the offset ${offset} is larger than the node's length.`, 'IndexSizeError');
  }
  if (outcome === NOT_FOUND) throw fail("the given range isn't in the selection.", 'NotFoundError');
}
// The range from (startNode, startOffset) to (endNode, endOffset) selected in `direction`, as it is — none of a
// script's checks: the driver's selecting, as the user does, wherever in the document (`realmHooks.select`), and `modify`'s
// move, wherever the focus it moves from is.
function select(s, startNode, startOffset, endNode, endOffset, direction) {
  const range = fresh(s);
  setRangePoint(range, RANGE_BOTH, startNode, startOffset);
  if (endNode !== startNode || endOffset !== startOffset) setRangePoint(range, RANGE_END, endNode, endOffset);
  dom.selectionSet(s.state, range, direction);
  changed(s, CHANGED);
}
// (…a new range for a change to select, in the selection's document)
const fresh = (s) => newRange(s.document);

function collapse(s, node, offset, member = 'collapse', told = true) {
  if (node === null) {
    changed(s, dom.selectionCollapse(s.state, null), member);
    return;
  }
  changed(s, dom.selectionCollapse(s.state, fresh(s), node, boundaryNid(node), offset), member, offset, told);
}
function extend(s, node, offset) {
  changed(s, dom.selectionExtend(s.state, fresh(s), node, boundaryNid(node), offset), 'extend', offset);
}

// Whether the user's selection from the range `held` (none: anew) to (`node`, `offset`) starts, as no listener declines —
// Selection API: "the user agent must fire an event named selectstart, which bubbles and is cancelable, at the node
// associated with the boundary point of newRange's start prior to changing the selection"; none of a move that selects
// nothing.
export function selectionStarts(held, node, offset) {
  const side = held === null ? -1 : dom.rangeComparePoint(held, nidOf(node), offset);
  if (side === 0) return true;
  const start = side < 0 ? node : dom.rangeContainer(held, RANGE_START);
  return fireEvent(start, new Event('selectstart', { __proto__: null, bubbles: true, cancelable: true }));
}

// A script's change of the selection — a member's — which focuses the editing host it is all in, where its document has
// the focus and that host has not (Chrome, Firefox; Selection API says nothing of it).
function selects(selection, change) {
  const s = selectionOf(selection);
  change(s);
  focusSelected(s);
}
// (…and the caret's move, by a key or by `modify`, from `from` in one host into another: Chrome, where Firefox leaves the
// focus)
function focusSelected(s, from) {
  const host = dom.hasFocus(nidOf(s.document)) ? dom.selectionHost(s.state, from) : undefined;
  if (host !== undefined) focusElement(host);
}

const Selection = defineSelection({
  init(slots, document) {
    slots.document = document;
    slots.state = new dom.SelectionBase(nidOf(document));
  },
  get_anchorNode: (selection) => read(selectionOf(selection), ANCHOR_NODE),
  get_anchorOffset: (selection) => read(selectionOf(selection), ANCHOR_OFFSET),
  get_focusNode: (selection) => read(selectionOf(selection), FOCUS_NODE),
  get_focusOffset: (selection) => read(selectionOf(selection), FOCUS_OFFSET),
  get_isCollapsed: (selection) => read(selectionOf(selection), IS_COLLAPSED),
  get_rangeCount: (selection) => read(selectionOf(selection), RANGE_COUNT),
  get_type: (selection) => read(selectionOf(selection), TYPE),
  get_direction: (selection) => read(selectionOf(selection), DIRECTION),
  getRangeAt(selection, index) {
    const range = read(selectionOf(selection), COUNTED_RANGE);
    if (index !== 0 || range === null) {
      throw new DOMException(`Failed to execute 'getRangeAt' on 'Selection': ${index} is not a valid index.`, 'IndexSizeError');
    }
    return range;
  },
  addRange: (selection, range) => selects(selection, (s) => changed(s, dom.selectionAddRange(s.state, range), 'addRange')),
  removeRange(selection, range) {
    const s = selectionOf(selection);
    changed(s, dom.selectionRemoveRange(s.state, range), 'removeRange');
  },
  removeAllRanges: (selection) => collapse(selectionOf(selection), null, 0),
  empty: (selection) => collapse(selectionOf(selection), null, 0),
  getComposedRanges(selection, options) {
    const s = selectionOf(selection);
    const composed = dom.selectionComposed(s.state, listMap(options.shadowRoots, boundaryNid));
    if (composed === null) return pageList();
    const startContainer = composed[0], startOffset = composed[1], endContainer = composed[2], endOffset = composed[3];
    return [new StaticRange({ startContainer, startOffset, endContainer, endOffset })];
  },
  collapse: (selection, node, offset) => selects(selection, (s) => collapse(s, node, offset)),
  setPosition: (selection, node, offset) => selects(selection, (s) => collapse(s, node, offset, 'setPosition')),
  collapseToStart: (selection) => selects(selection, (s) => changed(s, dom.selectionCollapseTo(s.state, fresh(s), false), 'collapseToStart')),
  collapseToEnd: (selection) => selects(selection, (s) => changed(s, dom.selectionCollapseTo(s.state, fresh(s), true), 'collapseToEnd')),
  extend: (selection, node, offset) => selects(selection, (s) => extend(s, node, offset)),
  setBaseAndExtent(selection, anchorNode, anchorOffset, focusNode, focusOffset) {
    selects(selection, (s) => changed(s, dom.selectionBaseAndExtent(s.state, fresh(s), anchorNode, boundaryNid(anchorNode), anchorOffset,
      focusNode, boundaryNid(focusNode), focusOffset), 'setBaseAndExtent'));
  },
  selectAllChildren(selection, node) {
    selects(selection, (s) => changed(s, dom.selectionSelectChildren(s.state, fresh(s), node, boundaryNid(node)), 'selectAllChildren'));
  },
  // The selection moved, or extended, by `granularity` in `direction` — where to, the engine's (`selectionModifyTarget`):
  // by a character or a word, a line or a paragraph, to the start or end of its line or of its editing host (or the
  // body). Sentence motion, and to a sentence's or paragraph's boundary, move nothing yet. (…'left' and 'right' by the
  // direction of the focus's text, from where the focus IS, before the move sets the direction; and the place kept for
  // the next line-wise move, as a key's is)
  modify(selection, alter, direction, granularity) {
    const s = selectionOf(selection);
    alter = asciiLower(alter);
    if (alter !== 'extend' && alter !== 'move') return;
    const focus = read(s, FOCUS);
    if (focus === null) return;
    const to = selectionModifyTarget(focus[0], focus[1], direction, granularity, alter === 'extend');
    if (to === undefined) return;
    const forward = to[0];
    dom.selectionDirect(s.state, forward);
    if (to.length === 1) return;
    const next = { node: to[1][0], offset: to[2], x: to[3], upstream: to[4] };
    if (alter === 'move') {
      select(s, next.node, next.offset, next.node, next.offset, forward ? FORWARD : BACKWARD);
      focusSelected(s, nidOf(focus[0]));
    } else extend(s, next.node, next.offset);
    rememberCaretMove(next);
  },
  // (…the one member that changes the range rather than replacing it)
  deleteFromDocument(selection) {
    const range = read(selectionOf(selection), COUNTED_RANGE);
    if (range !== null) deleteRangeContents(range);
  },
  containsNode: (selection, node, allowPartialContainment) =>
    dom.selectionContains(selectionOf(selection).state, boundaryNid(node), allowPartialContainment),
  // The selected text — a focused text control's own selection, the slice of its raw (visible) value, which real
  // browsers report here though it is no range of the document's (an email field's unsanitized " foo@bar ", a number
  // field's raw digits) — or the range's: the engine's (selection.rs `TEXT`).
  stringify: (selection) => read(selectionOf(selection), TEXT)
});

// This realm's document's selection — its Window's `getSelection` (window.js) and its Document's: a document with no
// browsing context has none.
// (…another realm's document — `Document.prototype.getSelection.call(frame.contentDocument)` — its own realm's, asked
// through its hook rather than its window's replaceable `getSelection`)
const documentSelections = new InternalWeakMap();
export function getSelection(doc = globalThis.document) {
  const window = defaultViewOf(doc);
  if (!window) return null;
  if (window !== globalThis) return hooksOf(window).getSelection(doc);
  let selection = documentSelections.get(doc);
  if (selection === undefined) documentSelections.set(doc, selection = new Selection(PLATFORM, doc));
  return selection;
}
// …and what the driver does as the user does (dom-nodes.js, form-fields.js): reads its range, or null, and selects,
// and schedules the selectionchange of a change it made itself; hooks, as the modules that ask are this one's imports.
realmHooks.getSelection = getSelection;
// (…each of them of this realm's document's, or of `doc`'s — another realm's through its own, as `getSelection` asks it)
const selectionIn = (doc = globalThis.document) => selectionOf(getSelection(doc));
realmHooks.isSelectionRange = (range) => range === selectedRange;
// (…a script's write to it, which ends the selection where it takes the range out of the document: back in it, the range
// is one of the page's own — Chrome and Firefox)
realmHooks.selectionRangeMoved = () => {
  const s = selectionIn();
  if (read(s, CONNECTED_RANGE) === null) {
    dom.selectionCollapse(s.state, null);
    selectedRange = null;
  }
  scheduleSelectionChange(s.document);
};
// …and the range it holds where that is in the document, a shadow tree in it included — none in the tree of a shadow
// host taken out, or at a node out of every tree a page's `setStart` named: what an edit and a driver's gesture act on.
realmHooks.selectionRange = (doc) => read(selectionIn(doc), CONNECTED_RANGE);
// (…and a document's selection's state, the engine's — another realm's document's through its own realm — what an
// engine op that reads the selection itself is handed: null where the document has no window)
// (another realm's Selection carries that realm's slots, which this one's `selectionOf` cannot read)
function selectionState(doc = globalThis.document) {
  const window = defaultViewOf(doc);
  if (!window) return null;
  if (window !== globalThis) return hooksOf(window).selectionState(doc);
  return selectionOf(getSelection(doc)).state;
}
realmHooks.selectionState = selectionState;
// …and its active range, or null (HTML's designMode setter resets it).
realmHooks.activeRange = (doc) => {
  const state = selectionState(doc);
  return state === null ? null : dom.selectionGet(state, RANGE);
};
realmHooks.select = (startNode, startOffset, endNode, endOffset, doc, backward = false) => {
  select(selectionIn(doc), startNode, startOffset, endNode, endOffset, backward ? BACKWARD : FORWARD);
};
realmHooks.scheduleSelectionChange = scheduleSelectionChange;
// …its direction, and the collapse to a point, or the extend of the focus to one, that its members make — a script's
// checks each, through none of the members a page may have replaced.
realmHooks.selectionBackward = (doc) => read(selectionIn(doc), DIRECTION) === 'backward';
realmHooks.collapseSelection = (node, offset, doc, told) => collapse(selectionIn(doc), node, offset, undefined, told);
realmHooks.moveCaretTo = (node, offset) => {
  const s = selectionIn(), from = read(s, FOCUS_NODE);
  collapse(s, node, offset);
  focusSelected(s, from === null ? undefined : nidOf(from));
};
realmHooks.extendSelection = (node, offset) => extend(selectionOf(getSelection()), node, offset);
