// The Web Animations API's page-facing half — what `element.animate()`, `getAnimations()` and the
// constructors take as arguments, and where they go.
//
// The animations themselves are the STYLE ENGINE's (`web-animations-engine.js`): its `Animation`,
// `KeyframeEffect`, `CSSAnimation` and `CSSTransition` are handles on what it runs, on the same
// clock and in the same composite order as the CSS animations and transitions it runs beside them.
// What lives here is what every one of them shares — a keyframes argument read for the engine to process (keyframes.rs),
// a timing dictionary validated (web-animations §Processing a keyframes argument, §The EffectTiming dictionaries) —
// and the document timeline, plus the forwarders the cascade, the
// layout and the DOM ask the engine through. Registered rather than imported (`useEngineAnimations`):
// the engine imports THIS module for the processing, so the edge has to run the other way.
import { animationNow } from './animation.js';
import { idlAttributeOf } from './css-utils.js';
import {
  defineAnimationTimeline,
  defineDocumentTimeline,
  toTimelineRangeOffset
} from './generated/bindings.js';
import { percentOf } from './typed-om.js';
import { slotsOf } from './webidl.js';
import {
  builtList, dom, eachOf, listAppend, listConcat, listMap, listPush, listSort, newList, pageList
} from './engine.js';
import { InternalSet, objectKeys, stringStartsWith } from './intrinsics.js';

// ── Keyframes ────────────────────────────────────────────────────────────────────────────────
// The two forms a page may write, read for the engine, which processes them (keyframes.rs: validated, sorted, spaced,
// merged by offset, each declaration parsed):
//
//   object form   { blockSize: ['0px', '100px'], easing: 'linear' }
//   array form    [{ blockSize: '0px' }, { blockSize: '100px', easing: 'ease' }]
//
// The reading is the bindings' — the order a page observes through its getters (web-animations §Processing a
// keyframes argument, and the WPT tests that count their getter calls). The property names are IDL attributes, so
// `blockSize` is `block-size` and the two renamed ones — `cssOffset`, `cssFloat` — go back to the CSS names they had
// to be renamed away from.
const RESERVED = new InternalSet(['offset', 'easing', 'composite']);

// The members a keyframe-like object contributes, each with the CSS name of the property it is a keyframe property of —
// decided by the NAME alone, its getter never read for one that is none: the engine's (keyframes.rs `keyframe_property`)
// — in ASCENDING codepoint order of the member (web-animations §Processing a keyframe-like object step 2), the order a
// page can observe through its own getters.
function keyframeMembers(raw) {
  const members = newList();
  for (let i = 0, list = listSort(objectKeys(raw), (a, b) => (a < b ? -1 : 1)); i < list.length; i++) {
    const key = list[i];
    const property = RESERVED.has(key) ? null : dom.keyframeProperty(key);
    if (property !== null) listPush(members, [key, property]);
  }
  return builtList(members);
}

// The keyframes argument as the engine takes it: [0, count, then per keyframe: offset, easing, composite, declaration
// count, (property, value)…] for a list of keyframes — [1, then the offset, easing and composite lists, each its count
// and entries, then the property count and per property: its name, value count, values…] for a property-indexed one —
// each member converted as it is read: an offset a number, text or null (`offsetRead`), an easing a string or,
// absent, null, a composite one of its enumeration's or null; a property under its CSS name, its values strings.
export function readKeyframes(input) {
  if (input == null) return [0, 0];
  // (…web-animations "process a keyframes argument" step 3: GetMethod(object, @@iterator) — one that is neither undefined,
  // null nor callable a TypeError)
  const method = input[Symbol.iterator];
  if (method != null && typeof method !== 'function') throw new TypeError("The keyframes argument's @@iterator is not callable.");
  if (method != null) {
    // Each keyframe converted as it is read (a BaseKeyframe: `composite`, `easing`, `offset`, in the dictionary's
    // order), then its properties by ascending codepoint — the list's validity the engine's to say once all are read;
    // an item that is neither undefined, null nor an object a TypeError (step 4.3.1).
    const out = [0, 0];
    eachOf(input, (raw) => {
      if (raw != null && typeof raw !== 'object' && typeof raw !== 'function') throw new TypeError('A keyframe is not an object.');
      const k = raw == null ? {} : raw;
      const composite = compositeText(k.composite), easing = memberText(k.easing), offset = offsetRead(k.offset);
      const declared = listMap(keyframeMembers(k), (member) => [member[1], String(k[member[0]])]);
      listAppend(out, [offset, easing, composite, declared.length]);
      for (let i = 0; i < declared.length; i++) listAppend(out, declared[i]);
      out[1]++;
    }, method);
    return out;
  }
  // Object form (a BasePropertyIndexedKeyframe): its `composite`, `easing` and `offset` — each a value or a list of
  // them — converted as read, then every property (ONCE — a member is a getter a page can count the calls to), whose
  // list the engine spreads over the whole effect on its own.
  const composites = listMap(asList(input.composite), compositeText);
  const easings = listMap(asList(input.easing), memberText);
  const offsets = listMap(asList(input.offset), offsetRead);
  const values = listMap(keyframeMembers(input), (member) => [member[1], listMap(sequenceOf(input[member[0]]), String)]);
  const out = listConcat([1, offsets.length], offsets, easings.length, easings, composites.length, composites, values.length);
  for (let i = 0; i < values.length; i++) {
    const name = values[i][0], list = values[i][1];
    listAppend(out, [name, list.length]);
    listAppend(out, list);
  }
  return out;
}

// A member's value as Web IDL converts it to a union of a value and a sequence of them (`(DOMString or
// sequence<DOMString>)`, `(double? or sequence<double?>)`, …): an object with an @@iterator a sequence of what it gives,
// by its own protocol — an array, a generator, a Set alike (web-animations "process a keyframes argument") — any other
// value one; an object whose @@iterator is neither undefined, null nor callable a TypeError (GetMethod).
function sequenceOf(v) {
  if (v === null || (typeof v !== 'object' && typeof v !== 'function')) return [v];
  const method = v[Symbol.iterator];
  if (method == null) return [v];
  if (typeof method !== 'function') throw new TypeError("The member's @@iterator is not callable.");
  const out = newList();
  eachOf(v, (x) => { out[out.length] = x; }, method);
  return out;
}
// A member that is ABSENT contributes no list; an explicit `null` is a one-entry list, and a
// one-entry list of `null` is what makes `{composite: null}` a TypeError rather than a default.
const asList = (v) => (v === undefined ? pageList() : sequenceOf(v));
// An offset as the engine takes it, which refuses one that is no `<number>`, no percentage and of no timeline range, or
// outside [0, 1]: a number, null for none, or text — as CSS writes it (`offset: 'calc(0.5)'` is a half, Chrome-measured), or
// what a CSSNumericValue or a TimelineRangeOffset is.
function offsetRead(offset) {
  if (offset == null) return null;
  if (typeof offset === 'number') return offset;
  if (typeof offset !== 'object' && typeof offset !== 'function') return String(offset);
  if (slotsOf(offset, 'CSSStyleValue') !== undefined) return offsetText(offset);
  const { rangeName, offset: within } = toTimelineRangeOffset(offset, '');
  if (rangeName === null) throw new TypeError('The offset is in no timeline range');
  return `${rangeName ?? ''} ${offsetText(within)}`;
}
// (…a percentage, or no offset)
function offsetText(value) {
  if (value === undefined || slotsOf(value, 'CSSNumericValue') === undefined) throw new TypeError('The offset is no percentage');
  return `${percentOf(value)}%`;
}
// An easing as a string, or null where it is absent — an explicit `null` is a value (`{easing: null}` is a TypeError,
// Chrome-measured)…
const memberText = (value) => (value === undefined ? null : String(value));
// …and a composite, a CompositeOperationOrAuto: one that is none a TypeError as it is converted (WebIDL enumeration).
const COMPOSITES = new InternalSet(['replace', 'add', 'accumulate', 'auto']);
function compositeText(value) {
  if (value === undefined) return null;
  const text = String(value);
  if (!COMPOSITES.has(text)) {
    throw new TypeError(`The provided value '${text}' is not a valid enum value of type CompositeOperationOrAuto.`);
  }
  return text;
}

// ── Timing ───────────────────────────────────────────────────────────────────────────────────
// An effect's timing (EffectTiming), its members in the dictionary's order — what `getTiming()` reports them in.
export const TIMING_DEFAULTS = {
  delay: 0, direction: 'normal', duration: 'auto', easing: 'linear', endDelay: 0, fill: 'auto', iterationStart: 0,
  iterations: 1
};

// The timing `options` give — an (unrestricted double or EffectTiming) the bindings converted: the duration, or the
// members given over the defaults — as the engine takes it, which checks it (animation_ops.rs `timing_arg`):
// [delay, endDelay, fill, iterationStart, iterations, duration, direction, easing].
const TIMING_KEYS = Object.keys(TIMING_DEFAULTS);
export function readTiming(options) {
  const t = { ...TIMING_DEFAULTS };
  if (typeof options === 'number') t.duration = options;
  else {
    for (let i = 0; i < TIMING_KEYS.length; i++) {
      const key = TIMING_KEYS[i];
      if (options[key] !== undefined) t[key] = options[key];
    }
  }
  // (…a CSSNumericValue one neither, on a progress-based timeline too: Chrome 159 and Firefox 162, where web-animations-2 has it)
  if (typeof t.duration === 'object') throw new TypeError('The duration is neither a number nor "auto"');
  return [t.delay, t.endDelay, t.fill, t.iterationStart, t.iterations, t.duration, t.direction, t.easing];
}

// web-animations "animation property name to IDL attribute name": the property's CSSOM attribute — `cssFloat` and
// `cssOffset` for the two renamed ones — and a custom property its own name.
export function idlNameOf(prop) {
  if (prop === 'float')  return 'cssFloat';
  if (prop === 'offset') return 'cssOffset';
  return stringStartsWith(prop, '--') ? prop : idlAttributeOf(prop);
}


// ── The timeline ─────────────────────────────────────────────────────────────────────────────
// AnimationTimeline and DocumentTimeline (web-animations §4.3), generated from their IDL. A document timeline's current
// time is the driver's own clock — the one the engine runs every animation on, so an `element.animate()` and an
// `@keyframes` on the same page stay in step — less its origin time, a constructor's `originTime` (the default
// timeline's being zero), which the engine takes for each animation on it. It never ends: its duration is null. A progress
// timeline's are what its slots' `progress` answers (scroll-timelines.js).
const timelineOf = (o) => slotsOf(o, 'AnimationTimeline');
export const AnimationTimeline = defineAnimationTimeline({
  // (…none once the document is fully active no more: the timeline is inactive)
  get_currentTime(timeline) {
    const { originTime, progress } = timelineOf(timeline);
    if (progress !== undefined) return progress.time();
    const now = animationNow();
    return now === null ? null : now - originTime;
  },
  get_duration: (timeline) => timelineOf(timeline).progress?.duration() ?? null
});
export const DocumentTimeline = defineDocumentTimeline(AnimationTimeline, {
  construct(s, options) { s.originTime = options.originTime; }
});
export const documentTimeline = new DocumentTimeline();

// ── The engine's animations, as the rest of the driver asks for them ────────────────────────
// Installed in a document realm (`installEngineAnimations`); a realm without a style engine — a
// worker — has no animation to report.
const NO_ENGINE = { animate: () => null, on: () => pageList(), in: () => pageList() };
let ENGINE = NO_ENGINE;
export function useEngineAnimations(engine) {
  ENGINE = engine;
}

// `element.getAnimations()` — this element's (and with `{subtree: true}` its descendants'), or those of the pseudo-element
// `{pseudoElement}` names, in composite order.
export function animationsForElement(el, options) { return ENGINE.on(el, options); }
// `document.getAnimations()` / `shadowRoot.getAnimations()` — every animation whose target is in this tree.
export function animationsForRoot(root) { return ENGINE.in(root); }
// `element.animate(keyframes, options)`: an effect, an animation of it on the options' timeline, played.
export function animateElement(el, keyframes, options) { return ENGINE.animate(el, keyframes, options); }
