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
import { DragEvent, eventState } from './events.js';
import { DataTransfer, dataTransferStore, syncDataTransfer } from './data-transfer.js';
import { dom } from './engine.js';

// (…a step's kind: pointer.rs `step_value`, `drag_step_value`)
import { DRAG_BEGIN, FIRE_DRAG, DRAG_END } from './generated/engine/pointer.js';
export { DRAG_BEGIN, FIRE_DRAG, DRAG_END };

// A drag begun: the pointer's next step, the engine handed a new DataTransfer and its drag data store.
export function beginDrag() {
  const dt = new DataTransfer();
  return dom.pointerNext(false, dt, dataTransferStore(dt));
}

// "Fire a DND event" — `[FIRE_DRAG, type, target, relatedTarget, buttons, cancelable, dataTransfer]`, at the pointer's
// `point` — whether it was canceled; `[DRAG_END, dataTransfer]`: the drag over.
export function dragStep(step, point) {
  if (step[0] === DRAG_END) {
    syncDataTransfer(step[1]);
    return false;
  }
  syncDataTransfer(step[6]);
  const ev = new DragEvent(step[1], {
    __proto__: null, ...point, bubbles: true, cancelable: step[5], composed: true, relatedTarget: step[3], buttons: step[4],
    dataTransfer: step[6]
  });
  try { dispatchEventForUserAction(step[2], ev); } catch (_) {}
  return eventState(ev).canceled;
}

// A drag from outside the page begun, of what `transfer` holds: the pointer's next move brings it over the page, its
// release drops it.
export const dragFromOutside = (transfer) => dom.dragOutside(transfer, dataTransferStore(transfer));
