// The driver's drags — Capybara's `drag_to`, a drag of an element of the page onto another, and its `drop`, a drag from
// outside the page released over an element — played as the engine sequences them (drag_and_drop.rs `Drag`: HTML's
// drag-and-drop processing model, or the pointer's moves alone where the page has taken the pointer for itself). Every
// decision is made there: which mode, which event at which element and point, what the drag data store's mode is for
// it, whether there is a drop. Each step is taken here as it says — an element scrolled into view and its box answered, a
// gesture of the mouse pointer played (bridge.entry.js `playPointer`, handed in as `play`), a DragEvent made and fired
// with the gesture's DataTransfer, whether it was canceled told back — and the gesture handed back to the driver where the
// page is to settle before its next step.
//
// The whole sequence is dispatched as a trusted user action, so `isTrusted` guards and per-listener microtask drains
// behave the way they do for a real gesture.

import { pointerRectOf, ensureInView } from './layout.js';
import { dispatchEventForUserAction } from './dispatch.js';
import { DragEvent, eventState } from './events.js';
import { DataTransfer, dataTransferStore, syncDataTransfer } from './data-transfer.js';
import { dom } from './engine.js';

// (…a step's kind: drag_and_drop.rs `step_value`)
const VIEW = 0, POINTER = 1, FIRE = 2, SETTLE = 3, RELEASE = 4;

// A pointer's point at viewport coordinates: `clientX/Y`, `screenX/Y` the same (no window chrome modelled) — its
// `pageX/Y` the event's own, the client ones and the scroll it is dispatched at (events.js) — with the keys held.
function pointInit(x, y, held) {
  return { __proto__: null, clientX: x, clientY: y, screenX: x, screenY: y, ...held };
}

// The gesture's steps taken from `step` on: 'settle' where the driver is to settle the page and resume it
// (`resumeDrag`), else what the gesture answers — whether there was one.
function playDrag(step, play) {
  while (typeof step === 'object') {
    switch (step[0]) {
      // (…the box a pointer is aimed at: the element's first client rect, which WebDriver measures its in-view centre
      // point on — an inline that wrapped has the text between its two lines at its bounding box's centre)
      case VIEW: {
        ensureInView(step[1]);
        const r = pointerRectOf(step[1]);
        step = dom.dragNext(r.x, r.y, r.width, r.height);
        break;
      }
      case POINTER:
        step = dom.dragNext(play(step[1], step[2], pointInit(step[3], step[4], step[5])));
        break;
      // "Fire a DND event": its store's mode and dropEffect the engine's, set as the step was handed out.
      case FIRE: {
        syncDataTransfer(step[9]);
        const ev = new DragEvent(step[1], {
          __proto__: null, bubbles: true, cancelable: step[8], composed: true, relatedTarget: step[3], buttons: step[7],
          dataTransfer: step[9], ...pointInit(step[4], step[5], step[6])
        });
        dispatchEventForUserAction(step[2], ev);
        step = dom.dragNext(eventState(ev).canceled);
        break;
      }
      case SETTLE: return 'settle';
      case RELEASE:
        syncDataTransfer(step[1]);
        step = dom.dragNext();
        break;
    }
  }
  return step;
}

// A drag of `source` onto `target` begun — `html5` forcing its mode where the caller knows better, `modifiers` the keys
// held at the drop (Capybara's `drop_modifiers:`, a `{altKey: true, …}` map) — or, with no source, a drag from outside
// the page of what `transfer` holds, released over `target`.
export function beginDrag(source, target, html5, modifiers, transfer, play) {
  const dt = transfer ?? new DataTransfer();
  return playDrag(dom.dragGesture(source, target, html5, dt, dataTransferStore(dt), modifiers), play);
}
// …and gone on with, the page settled.
export const resumeDrag = (play) => playDrag(dom.dragNext(), play);
