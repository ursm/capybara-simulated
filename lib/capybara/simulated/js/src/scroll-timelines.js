// ScrollTimeline and ViewTimeline (Scroll-driven Animations 1 §2.3, §3.3): the timelines of scroll-driven animations, a page's
// own and those a style's `scroll()`, `view()` and named timelines make. Each is the engine's (scroll_timelines.rs), named by
// an id: the object asks it for the time, the scroll container and the offsets.
//
// The interfaces are made as a realm first needs them (interface-objects.js): a page that never asks for one has none.
import { LAZY_INTERFACES, scrollTimelinesDefinitions } from './generated/bindings.js';
import { styleEngineScrollingElement } from './cascade.js';
import { dom, entriesOf, listJoin, listMap } from './engine.js';
import { interfacesMade, registerInterfaceObject, registerLazyInterfaces } from './interface-objects.js';
import { InternalMap, InternalSet, weakRefDeref } from './intrinsics.js';
import { nidOf } from './node-identity.js';
import { ownRealm } from './own-realm.js';
import { styleValueText, unitValue } from './typed-om.js';
import { AnimationTimeline } from './web-animations.js';
import { PLATFORM, registerInterfacesMadeAsAsked, slotsOf } from './webidl.js';

registerInterfacesMadeAsAsked(new InternalSet(LAZY_INTERFACES.scrollTimelines), (name) => (o) => slotsOf(o, name) !== undefined);
registerInterfaceObject('AnimationTimeline', AnimationTimeline);

let made = null;
const interfaces = () => (made ??= makeInterfaces());
registerLazyInterfaces(LAZY_INTERFACES.scrollTimelines, (name) => interfaces()[name]);

// This realm's steps, which a timeline it made is asked by whichever realm's code has it (own-realm.js `ownRealm`): the engine
// that has it is its own realm's.
const REALM = { id: () => dom.realmId };
const timelineOf = (o) => slotsOf(o, 'ScrollTimeline');

// Every timeline object by the id this realm's engine knows it by, weakly: a style's whose object the page let go of is made
// anew when it is asked for again…
const HANDLES = new InternalMap();
function hold(id, timeline) {
  HANDLES.set(id, new WeakRef(timeline));
  return id;
}
// …and the engine lets go of those no object is left of, but for the ones an animation is on: swept with the animations.
export function sweepTimelines() {
  if (HANDLES.size === 0) return;
  for (let i = 0, list = entriesOf(HANDLES); i < list.length; i++) {
    const id = list[i][0];
    if (weakRefDeref(list[i][1])) continue;
    HANDLES.delete(id);
    dom.timelineHeld(id, false);
  }
}
// The object of the engine's timeline `id`, one a style made.
export function timelineObject(id) {
  const ref = HANDLES.get(id), held = ref && weakRefDeref(ref);
  if (held) return held;
  dom.timelineHeld(id, true);
  const subject = dom.timelineFollows(id)[0];
  return subject === null ? new (interfaces().ScrollTimeline)(PLATFORM, id) : new (interfaces().ViewTimeline)(PLATFORM, id, subject);
}
// A timeline (any realm's) as this realm's engine takes an animation's: a document timeline by its origin time, a progress one
// by its id — of a copy of it here, where it is another realm's — and null for none: [origin time | null, id | null].
export function engineTimeline(timeline) {
  if (timeline === null) return [null, null];
  const slots = timelineOf(timeline);
  if (slots === undefined) return [slotsOf(timeline, 'AnimationTimeline').originTime, null];
  if (slots.realm === REALM) return [null, slots.progress.id];
  const { copies } = slots;
  if (!copies.has(REALM)) copies.set(REALM, hold(dom.timelineCopy(slots.realm.id(), slots.progress.id), timeline));
  return [null, copies.get(REALM)];
}

const inUnit = (unit, value) => (value === undefined ? null : unitValue(unit, value));

function makeInterfaces() {
  const definitions = scrollTimelinesDefinitions();
  // What a timeline's slots hold: its realm, the engine's id of it in `progress`, by which AnimationTimeline answers its time, and
  // those of its copies in other realms' engines.
  const init = (slots, id) => {
    slots.realm = REALM;
    slots.copies = new InternalMap();
    slots.progress = { id, time: () => inUnit('percent', dom.timelinePlace(id)?.[0]), duration: () => inUnit('percent', 100) };
    hold(id, slots.owner);
  };
  const idOf = (timeline) => timelineOf(timeline).progress.id;
  const ScrollTimeline = definitions.defineScrollTimeline(AnimationTimeline, ownRealm(REALM, 'ScrollTimeline', timelineOf, {
    init,
    // (…its scroll container the document's scrolling element where none is given: none given as null, none)
    construct(slots, { source = styleEngineScrollingElement(globalThis.document), axis }) {
      slots.source = source;
      init(slots, dom.timelineNew('scroll', source === null ? -1 : nidOf(source), axis, ''));
    },
    get_source(timeline) {
      const { source } = timelineOf(timeline);
      if (source !== undefined) return source;
      // (…a viewport's the document's scrolling element, in quirks mode the body)
      const found = dom.timelineSource(idOf(timeline));
      return found !== null && found === found.ownerDocument.documentElement ? styleEngineScrollingElement(found.ownerDocument) ?? found : found;
    },
    get_axis: (timeline) => dom.timelineFollows(idOf(timeline))?.[1] ?? 'block'
  }));
  const offset = (timeline, at) => inUnit('px', dom.timelinePlace(idOf(timeline))?.[at]);
  const ViewTimeline = definitions.defineViewTimeline(ScrollTimeline, ownRealm(REALM, 'ViewTimeline', timelineOf, {
    init(slots, id, subject) {
      init(slots, id);
      slots.subject = subject;
    },
    construct(slots, { subject, axis, inset }) {
      const id = dom.timelineNew('view', nidOf(subject), axis, insetText(inset));
      if (id === null) throw new TypeError('The inset is not one or two lengths, percentages or "auto"');
      init(slots, id);
      slots.subject = subject;
    },
    get_startOffset: (timeline) => offset(timeline, 1),
    get_endOffset: (timeline) => offset(timeline, 2)
  }));
  return interfacesMade({ __proto__: null, ScrollTimeline, ViewTimeline });
}
// A `ViewTimelineOptions.inset` as `view-timeline-inset` writes it — more than two values, which that has not, too: no list; and a
// string in a list for a keyword, no length (Chrome and Firefox).
const insetText = (inset) => (typeof inset === 'string' ? inset : listJoin(listMap(inset, insetValueText), ' '));
const insetValueText = (value) => (typeof value === 'string' ? dom.cssEscape(value) : styleValueText(value));
