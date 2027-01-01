// The CSS animation and transition EVENTS: what the style engine's rendering update owes for the animations and
// transitions it runs, fired from the rendering update, where a browser fires them — so they arrive in frame order
// rather than at the moment a style is written. A page waits for a transition by listening for `transitionend`, not by
// reading a computed value: Bootstrap's modal, Turbo's frame swaps and every "fade it out then remove it" helper are
// written that way. (The objects — `CSSAnimation` / `CSSTransition` — are the engine's handles, web-animations-engine.js.)
import { onAnimationEvents } from './animation.js';
import { AnimationEvent, TransitionEvent, createTimeEvent, listensForAnimationEvent } from './events.js';
import { fireEvent } from './dispatch.js';
import { tickStyleEngine } from './cascade.js';
import { dispatchEngineAnimationEvents, engineAnimationHandle } from './web-animations-engine.js';
import { dom, listSlice, realmHooks } from './engine.js';
import { stringStartsWith } from './intrinsics.js';

// A CSS event among the document's pending animation events `events` (`__dom.styleTakeAnimationEvents`: [type, target,
// pseudo, name, elapsedTime, animation, …]), the one at `i`, fired at its element — the originating one for a
// pseudo-element's, connected or not — with the `CSSAnimation` / `CSSTransition` it is about (`event.animation`), in the
// one queue the Web Animations' playback events are in, which the update dispatches (`dispatchEngineAnimationEvents`).
function fireCssEvent(events, i) {
  const parts = listSlice(events, i, i + 6);
  const type = parts[0], target = parts[1], pseudo = parts[2], name = parts[3], elapsed = parts[4], id = parts[5];
  // (…its object made only where something listens for its type: a page that transitions a thousand elements at once
  // and hears none of it makes none.)
  const animation = listensForAnimationEvent(type) ? engineAnimationHandle(id, target) : null;
  const init = { elapsedTime: elapsed, pseudoElement: pseudo || '', bubbles: true, cancelable: false, animation };
  fireEvent(target, stringStartsWith(type, 'transition')
    ? new TransitionEvent(type, { __proto__: null, ...init, propertyName: name })
    : new AnimationEvent(type, { __proto__: null, ...init, animationName: name }));
}

// What happened to the document's SVG animation elements since the last update (smil.rs), each told.
function fireTimeEvents() {
  const events = dom.smilTakeEvents();
  if (events === undefined) return;
  for (let i = 0; i < events.length; i += 3) fireEvent(events[i], createTimeEvent(events[i + 1], events[i + 2]));
}

// Once per event-loop step (`flushAnimationFrame`) — in a document realm: a worker has no style engine — the style
// engine's rendering update (`tickStyleEngine`: its animations move to the clock, the document is styled), then the
// events it owes.
onAnimationEvents(() => {
  if (realmHooks.stylo !== true) return;
  tickStyleEngine();
  dispatchEngineAnimationEvents(fireCssEvent);
  fireTimeEvents();
});
