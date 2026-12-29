// A drag's steps among the mouse pointer's (pointer.rs `MousePointer`, which runs HTML's drag-and-drop processing model
// of the pointer's own moves: drag_and_drop.rs), taken here as the engine hands them out: the DataTransfer a drag
// begins with, a DragEvent made and fired at the pointer's point with that DataTransfer — its store's mode and its
// dropEffect the engine's, set as the step was handed out — and the DataTransfer brought up to date as the drag ends.
// Every decision is made there: whether a press and a move are a drag, which event at which element, what the current
// drag operation comes to, whether there is a drop.
//
// The events are dispatched as a trusted user action, so `isTrusted` guards and per-listener microtask drains behave
// the way they do for a real gesture.

import { dispatchEventForUserAction } from './dispatch.js';
import { insertDropped, markupOfNode, selectionFlavors } from './dom-nodes.js';
import { DragEvent, eventState } from './events.js';
import { DataTransfer, dataTransferStore, sharedTransfer, syncDataTransfer, transferOver } from './data-transfer.js';
import { dom, hooksOf, realmGlobalOf, realmHooks } from './engine.js';

// (…a step's kind: pointer.rs `step_value`, `drag_step_value`)
import { DRAG_BEGIN, FIRE_DRAG, INSERT_DROPPED, DRAG_END } from './generated/engine/pointer.js';
export { DRAG_BEGIN, FIRE_DRAG, INSERT_DROPPED, DRAG_END };

// A drag begun — `[DRAG_BEGIN, source, dragged, selected]`: the pointer's next step, the engine handed a new DataTransfer and
// its drag data store, and what is dragged as markup and as text.
export function beginDrag(step) {
  const dt = new DataTransfer();
  const flavors = step[3] ? selectionFlavors(globalThis.document) : null;
  const markup = flavors !== null ? flavors[0] : step[2] !== null ? markupOfNode(step[2]) : '';
  return dom.pointerNext(false, dt, dataTransferStore(dt), markup, flavors !== null ? flavors[1] : '');
}

// "Fire a DND event" — `[FIRE_DRAG, type, target, relatedTarget, buttons, cancelable, dataTransfer, realm]`, at the pointer's
// `point`, in the realm of the target — whether it was canceled; `[INSERT_DROPPED, …]`, a drop's default action;
// `[DRAG_END, dataTransfer, realm]`: the drag over.
export function dragStep(step, point) {
  switch (step[0]) {
    case DRAG_END:
      hooksOf(realmGlobalOf(step[2]))?.syncDrag(step[1]);
      return false;
    case INSERT_DROPPED:
      try { insertDropped(step[1], step[2], step[3], step[4], step[5], transferHere(step[6], step[7])); } catch (_) {}
      return false;
  }
  const there = dom.pointerIn(step[2], point.clientX, point.clientY);
  if (there === undefined) return fireDrag(step, point);
  const at = { __proto__: null, ...point, clientX: there[1], clientY: there[2], screenX: there[1], screenY: there[2] };
  return hooksOf(realmGlobalOf(there[0]))?.fireDrag(step, at) === true;
}
function fireDrag(step, point) {
  const dataTransfer = transferHere(step[6], step[7]);
  syncDataTransfer(dataTransfer);
  const ev = new DragEvent(step[1], {
    __proto__: null, ...point, bubbles: true, cancelable: step[5], composed: true, relatedTarget: step[3], buttons: step[4], dataTransfer
  });
  try { dispatchEventForUserAction(step[2], ev); } catch (_) {}
  return eventState(ev).canceled;
}
realmHooks.fireDrag = fireDrag;
// The DataTransfer this realm's events of the drag carry, its own `dt`, or one over another realm's.
const transferHere = (dt, realm) => realm === realmHooks.realmId() ? dt : transferOver(hooksOf(realmGlobalOf(realm)).sharedDrag(dt));
realmHooks.sharedDrag = sharedTransfer;
realmHooks.syncDrag = syncDataTransfer;

// A drag from outside the page begun, of what `transfer` holds: the pointer's next move brings it over the page, its
// release drops it.
export const dragFromOutside = (transfer) => dom.dragOutside(transfer, dataTransferStore(transfer));
