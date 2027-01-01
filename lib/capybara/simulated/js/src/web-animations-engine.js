// The Web Animations API as handles on the style engine's model (ext/csim_native/src/animations.rs).
//
// An `Animation` / `KeyframeEffect` here holds the id the engine knows it by, and everything else — its timing, its
// state, the values it composites into the target's style — is the engine's. What stays on this side is what a
// binding is for: turning the page's arguments into the engine's (the keyframes and timing are processed as
// web-animations.js processes them, the same WebIDL rules), and turning the engine's signals back into the page's
// objects — a promise settled, an event dispatched.
//
// The engine makes animations of its own too: a CSS animation or transition is one style made (css_animations.rs,
// css_transitions.rs). Its handle — a `CSSAnimation` / `CSSTransition`, and a `KeyframeEffect` for its effect — is
// made when a page first meets it (`getAnimations()`, an event), and reads what style keeps up to date from the engine.
import { NODE_DOC, NODE_ELEMENT } from './constants.js';
import { AnimationPlaybackEvent, EventTarget, dispatchWithOnHandler, installEventHandlerAttrs } from './events.js';
import {
  defineAnimation,
  defineAnimationEffect,
  defineCSSAnimation,
  defineCSSTransition,
  defineKeyframeEffect
} from './generated/bindings.js';
import { IntrinsicPromise, ceEnter, ceLeave, createObject, makeSlots, promiseThen, registerInterface, slotsOf } from './webidl.js';
import { ownRealm } from './own-realm.js';
import { animationNow } from './animation.js';
import { feedStyleEngineSheets, flushStyleEngine } from './cascade.js';
import { numericValue, percentOf, styleValueText, timeOf, unitValue } from './typed-om.js';
import { engineTimeline, sweepTimelines, timelineObject } from './scroll-timelines.js';
import { setInlineStyleProperties } from './style-proxy.js';
import { REALM as NATIVE_REALM, arenaNid, foreignRealmOf, nodesByNid, nodeDocumentOf } from './native-query-shadow.js';
import {
  TIMING_DEFAULTS,
  documentTimeline,
  idlNameOf,
  readKeyframes,
  readTiming,
  useEngineAnimations
} from './web-animations.js';
import { DOMException } from './dom-exception.js';
import { COMMIT_NO_STYLE_ATTRIBUTE, COMMIT_NOT_RENDERED } from './generated/engine/animation_ops.js';
import { nodeTypeOf } from './node-identity.js';
import {
  builtList, dom, entriesOf, hostSteps, keysOf, listFilter, listMap, listPush, membersOf, newList, pageList,
  realmHooks
} from './engine.js';
import {
  InternalMap, InternalSet, objectAssign, objectKeys, typedArrayOf, weakRefDeref
} from './intrinsics.js';

// This realm's steps, which an animation or effect it made is asked by whichever realm's code has it (`realm` in its
// slots): the engine it names by an id, and the handles that id finds, are its own realm's. An animation's members run
// in that realm (own-realm.js `ownRealm`), as its promises and its events are of it; an effect's only ask its engine.
//
// What an element shows is its own document's engine's to compose. So an animation whose effect's target is in another
// realm's document has a `mirror` there: an animation of that engine's, of a copy of the effect, kept as this one
// stands (`mirrorMoved`), which signals nobody — this one's own engine times it, whatever becomes of that document.
const REALM = {};
NATIVE_REALM.animations = REALM;
// …the realm whose engine shows what is animated of `target`: its document's (this one's, of none).
const showingRealmOf = (target) => (target && foreignRealmOf(target)?.animations) || REALM;

// The realm's style engine, made (fed the document's sheets) if nothing has asked it anything yet.
const engine = () => {
  feedStyleEngineSheets();
  return dom;
};

// What the engine says of an animation, and of an effect, it does not have: those of a page that is gone, held by a window
// it opened, whose engine went with it (animation_ops.rs `with_engine`) — an animation idle, with no effect, and an effect
// of the initial timing and options, with no keyframes, that none plays.
const GONE = {
  state: ['idle', null, null, 1, false, 0, true, 0, false, 'active', false, false],
  timing: [0, 0, 'auto', 0, 1, 'auto', 'normal', 'linear'],
  computed: [null, null, null, 0, 0, 'idle', 0, 'none', false],
  options: [null, 'replace', 'replace'],
  range: ['normal', '0%', 'normal', '100%'],
  keyframes: [0]
};

// Every animation by the engine's id, for its signals to find — weakly…
const HANDLES = new InternalMap();
// …but one the engine holds — one that plays, or one an event of which waits in the pending animation event queue
// (animations.rs `held`) — is held here too: a page that let go of its handle still finds it in `getAnimations()`, and
// its promises and events still reach their listeners.
const KEPT = new InternalSet();
// …the timeline the page set a CSS animation or transition on, by its id, for a handle made anew once its last was
// collected (the engine keeps no timeline object, only its origin time or its id)…
const CSS_TIMELINES = new InternalMap();
// …and every effect by its id, as weakly. A handle collected (an animation idle or over, so not kept) lets the engine
// let go of what it held — or, a CSS animation's that style still owns, keeps it for a handle made anew: swept at each
// rendering update (`sweep`) — not by a FinalizationRegistry, whose callbacks run only when the browser pumps the message
// loop after a settle, later than the rendering updates that ask.
const EFFECTS = new InternalMap();
function sweep() {
  for (let i = 0, list = [[HANDLES, 'animation'], [EFFECTS, 'effect']]; i < list.length; i++) {
    const held = list[i];
    const map = held[0], kind = held[1];
    for (let j = 0, items = entriesOf(map); j < items.length; j++) {
      const pair = items[j];
      const id = pair[0], ref = pair[1];
      if (weakRefDeref(ref)) continue;
      map.delete(id);
      dom.animDrop(kind, id);
    }
  }
  // (…and the timeline of a CSS animation the engine no longer has, its handle gone)
  for (let i = 0, list = entriesOf(CSS_TIMELINES); i < list.length; i++) {
    const pair = list[i];
    const id = pair[0];
    if (!HANDLES.has(id) && !dom.animState(id)) CSS_TIMELINES.delete(id);
  }
  sweepTimelines();
}
// …and what the engine answers where the keyframes or the timing it was handed are refused: the TypeError's message.
function refused(answer) {
  if (typeof answer === 'string') throw new TypeError(answer);
  return answer;
}

const targetId = (target) => (target && nodeTypeOf(target) === NODE_ELEMENT ? arenaNid(target) : -1);

// Whether an animation is held (`KEPT`), as it stands after whatever moved it (a read moves the timeline to the page's
// clock, which can finish it: what that queued is taken).
function reconsider(anim) {
  const held = engine().animHeld(animationOf(anim).engineId);
  drain();
  if (held) KEPT.add(anim);
  else KEPT.delete(anim);
}

// What each element's animations set looked at again — the engine's to keep, and to move the rule set's generation by
// where a custom property, `display` or `visibility` is newly animated (animation_ops.rs `animReconcile`). (What an
// animation op moves of what an element shows the op marks: animation_ops.rs `with_engine_marking`.)
function reconcileProperties(targets) {
  const nids = newList();
  for (let i = 0; i < targets.length; i++) {
    const target = targets[i];
    if (!target || nodeTypeOf(target) !== NODE_ELEMENT) continue;
    const nid = arenaNid(target);
    if (nid >= 0) listPush(nids, nid);
  }
  if (nids.length) engine().animReconcile(typedArrayOf(Float64Array, nids));
}
REALM.reconcileProperties = reconcileProperties;

function throwFor(error, method) {
  if (!error) return;
  if (error === 'TypeError') throw new TypeError(`Failed to execute '${method}' on 'Animation'`);
  throw new DOMException(`Failed to execute '${method}' on 'Animation'`, error);
}

// ── Effects ─────────────────────────────────────────────────────────────────────────────────
// AnimationEffect and KeyframeEffect (web-animations §6.1, §6.4), generated from their IDL. An effect's slots: the realm
// whose engine has it, the id that engine knows it by, its target, the animation playing it, and the copies of it other
// realms' engines have (`effectIn`). Its timing, keyframes, pseudo-element and composite operations are the engine's,
// which keeps a script's as it wrote them (a CSS animation's style keeps up to date there), and are read from there.
const effectOf = (o) => slotsOf(o, 'AnimationEffect');
REALM.engine = engine;
const engineOf = (e) => e.realm.engine();
// What an effect's pseudo-element and composite operations are, the engine's (`animEffectOptions`).
const optionsOf = (e) => engineOf(e).animEffectOptions(e.engineId) ?? GONE.options;
// What an effect's timing is, the engine's: as the page wrote it, or as style gave it a CSS animation's.
function timingOf(e) {
  const t = engineOf(e).animEffectTiming(e.engineId) ?? GONE.timing;
  return { delay: t[0], direction: t[6], duration: t[5], easing: t[7], endDelay: t[1], fill: t[2], iterationStart: t[3], iterations: t[4] };
}
// The id `realm`'s engine knows an effect by: its own realm's, or that of a copy of it there, made as first asked for.
function effectIn(e, realm) {
  if (realm === e.realm) return e.engineId;
  if (e.copies === null) e.copies = new InternalMap();
  if (!e.copies.has(realm)) e.copies.set(realm, realm.copyEffect(e));
  return e.copies.get(realm);
}
// …this realm's engine's copy of an effect: its keyframes as its own engine reports them, its target this engine's
// where it is in this realm's document; let go of with the effect's object, as the effect is.
REALM.copyEffect = (e) => {
  const options = optionsOf(e), keyframes = e.realm === REALM ? e.engineId : readKeyframes(engineKeyframes(e));
  const id = refused(engine().animEffect(targetId(e.target), options[0], readTiming(timingOf(e)), options[1], options[2], keyframes));
  EFFECTS.set(id, new WeakRef(e.owner));
  return id;
};
// What is set of an effect (`member`: 'timing', 'target', …), set by each engine that has it — and what it moved of the
// animation playing it.
REALM.setEffect = (id, member, value, extra) => {
  const answer = engine().animEffectSet(id, member, member === 'target' ? targetId(value) : value, extra);
  drain();
  return answer;
};
function setEffect(e, member, value, extra) {
  refused(e.realm.setEffect(e.engineId, member, value, extra));
  if (e.copies !== null) {
    for (let i = 0, list = entriesOf(e.copies); i < list.length; i++) list[i][0].setEffect(list[i][1], member, value, extra);
  }
  if (e.animation) animationOf(e.animation).realm.effectMoved(e.animation);
}
// Elements an effect here targets were adopted into another realm's document, whose engine shows them from now on: each
// such effect's target set anew, in every engine that has it.
REALM.targetsLeft = () => {
  const strayed = dom.animStrayed();
  for (let i = 0; strayed !== undefined && i < strayed.length; i++) {
    const effect = EFFECTS.has(strayed[i]) ? weakRefDeref(EFFECTS.get(strayed[i])) : undefined;
    if (effect) setEffect(effectOf(effect), 'target', effectOf(effect).target, optionsOf(effectOf(effect))[0]);
  }
};
const showingPropertiesOf = (target) => showingRealmOf(target).reconcileProperties([target]);
export const AnimationEffect = defineAnimationEffect({
  getTiming: (effect) => timingOf(effectOf(effect)),
  // (…the members given — those the dictionary has — merged into its timing by the engine, which validates it whole)
  updateTiming(effect, update) {
    setEffect(effectOf(effect), 'timing', readTiming(update), listFilter(objectKeys(TIMING_DEFAULTS), (key) => update[key] !== undefined));
  },
  getComputedTiming(effect) {
    const e = effectOf(effect);
    const timing = timingOf(e);
    // (…by the engine that times the animation playing it)
    const realm = e.animation ? animationOf(e.animation).realm : e.realm;
    const computed = realm.engine().animTiming(effectIn(e, realm)) ?? GONE.computed;
    const progress = computed[1], currentIteration = computed[2], fill = computed[7], inPercent = computed[8];
    const localTime = timeValue(computed[0], inPercent), activeDuration = timeValue(computed[3], inPercent);
    const endTime = timeValue(computed[4], inPercent), duration = timeValue(computed[6], inPercent);
    // (…its own members after the EffectTiming ones, in the dictionary's order; its duration and fill as resolved, its start
    // time that of an effect in no group)
    return objectAssign(timing, { duration, fill, activeDuration, currentIteration, endTime, localTime, progress, startTime: timeValue(0, inPercent) });
  }
});

// A KeyframeEffect object for `target`, its engine's id none yet…
function effectObject(newTarget, target) {
  const e = makeSlots(createObject(newTarget), 'AnimationEffect');
  e.realm = REALM;
  e.engineId = 0;
  e.target = target;
  e.animation = null;
  e.copies = null;
  e.KeyframeEffect = true;
  return e;
}
// …and it the handle of the engine's effect `id`.
function effectHandle(e, id) {
  e.engineId = id;
  EFFECTS.set(id, new WeakRef(e.owner));
  return e.owner;
}
// One of a target, keyframes and options, converted: a page's constructor call's, or `element.animate()`'s.
function keyframeEffect(newTarget, target, keyframes, options) {
  const e = effectObject(newTarget, target);
  // (…the timing checked before the keyframes are read: the constructor updates the timing properties before it
  // sets the keyframes — Chrome reports a bad iteration count before a bad keyframe)
  const timing = readTiming(options);
  refused(engine().animTimingCheck(timing));
  const read = readKeyframes(keyframes);
  const { pseudoElement = null, composite = 'replace', iterationComposite = 'replace' } = typeof options === 'object' ? options : NO_OPTIONS;
  return effectHandle(e, refused(engine().animEffect(targetId(target), pseudoElementOf(pseudoElement), timing, composite, iterationComposite, read)));
}
// A pseudo-element a page names an effect's target by: null for none, or a <pseudo-element-selector>, as it reads back
// (selector.rs `effect_pseudo_element`) — a SyntaxError otherwise (web-animations §6.5.3).
function pseudoElementOf(text) {
  if (text === null) return null;
  const pseudo = dom.effectPseudoElement(text);
  if (pseudo === null) throw new DOMException(`'${text}' is not a valid pseudo-element.`, 'SyntaxError');
  return pseudo;
}
const NO_OPTIONS = { __proto__: null };
export const KeyframeEffect = defineKeyframeEffect(AnimationEffect, {
  brand: (o) => slotsOf(o, 'KeyframeEffect') !== undefined,
  construct_target_keyframes_options: keyframeEffect,
  // The copy constructor: the same target, keyframes, timing and options, in an effect of its own.
  construct_source(newTarget, sourceEffect) {
    const source = effectOf(sourceEffect);
    return effectHandle(effectObject(newTarget, source.target), REALM.copyEffect(source));
  },
  set_target(effect, target) {
    const e = effectOf(effect);
    e.target = target;
    setEffect(e, 'target', target, optionsOf(e)[0]);
    showingPropertiesOf(target);
  },
  get_pseudoElement: (effect) => optionsOf(effectOf(effect))[0],
  set_pseudoElement(effect, pseudoElement) {
    const e = effectOf(effect);
    setEffect(e, 'target', e.target, pseudoElementOf(pseudoElement));
  },
  get_composite: (effect) => optionsOf(effectOf(effect))[1],
  set_composite(effect, composite) {
    setEffect(effectOf(effect), 'composite', composite);
  },
  get_iterationComposite: (effect) => optionsOf(effectOf(effect))[2],
  set_iterationComposite(effect, iterationComposite) {
    setEffect(effectOf(effect), 'iterationComposite', iterationComposite);
  },
  // (…style applied first for a CSS animation's or transition's, whose keyframes are its rule's as it stands)
  getKeyframes(effect) {
    const e = effectOf(effect);
    if (e.animation && animationOf(e.animation).css) flushStyleEngine();
    return engineKeyframes(e);
  },
  setKeyframes(effect, keyframes) {
    const e = effectOf(effect);
    setEffect(e, 'keyframes', readKeyframes(keyframes));
    showingPropertiesOf(e.target);
  }
});

// An effect's keyframes as `getKeyframes()` reports them (offset, easing, composite, then each declaration under its
// IDL name, then the computed offset): a script's as it wrote them, a CSS animation's as its `@keyframes` rule declares
// them.
function engineKeyframes(e) {
  const flat = engineOf(e).animKeyframes(e.engineId) ?? GONE.keyframes;
  const out = newList();
  for (let i = 1, n = 0; n < flat[0]; n++) {
    const range = flat[i], within = flat[i + 1];
    const offset = range === null ? within : { rangeName: range, offset: unitValue('percent', within) };
    const frame = { offset, easing: flat[i + 3], composite: flat[i + 4] || 'auto' };
    const computedOffset = flat[i + 2], count = flat[i + 5];
    i += 6;
    for (let d = 0; d < count; d++, i += 2) frame[idlNameOf(flat[i])] = flat[i + 1];
    frame.computedOffset = computedOffset;
    listPush(out, frame);
  }
  return builtList(out);
}

// ── Animations ──────────────────────────────────────────────────────────────────────────────
// Animation (web-animations §4.4), generated from its IDL. An animation's slots: the realm whose engine has it, the id
// that engine knows it by, its id string, effect and timeline, the generations of its ready and finished promises the
// page has asked for, its `mirror` in another realm's engine (that realm, and the id there), and — a CSS animation's or
// transition's — that style made it, which is applied first (`flushedStateOf`).
const animationOf = (o) => slotsOf(o, 'Animation');
// (…its slots `a` as it is made: no engine animation yet, the document's timeline)
function initAnimation(a) {
  a.realm = REALM;
  a.engineId = 0;
  a.id = '';
  a.effect = null;
  a.timeline = documentTimeline;
  a.ready = null;
  a.finished = null;
  a.mirror = null;
  a.css = false;
}
// …an animation the engine made: its id, its timeline (the document's, unless the page set another), and its effect's
// handle made with it — the target of the effect `effectId` (0: none) `target`…
function adoptAnimation(a, id, effectId, target) {
  initAnimation(a);
  a.engineId = id;
  a.css = true;
  if (CSS_TIMELINES.has(id)) a.timeline = CSS_TIMELINES.get(id);
  a.effect = effectId ? effectHandle(effectObject(KeyframeEffect, target), effectId) : null;
  holdAnimation(a);
}
// …and either kind, its effect's, and held by the engine's id.
function holdAnimation(a) {
  const self = a.owner;
  if (a.effect) effectOf(a.effect).animation = self;
  HANDLES.set(a.engineId, new WeakRef(self));
  reconsider(self);
  drain();
}

// What an animation shows in another realm's document: its effect as it is now played there by a mirror — made, or taken
// down, as the effect's target is in that document or no more — which stands as this one does.
function mirrorMoved(a) {
  const e = a.effect && effectOf(a.effect), realm = showingRealmOf(e && e.target), mirror = a.mirror;
  if (mirror !== null && mirror.realm !== realm) {
    mirror.realm.mirrorDropped(mirror.id);
    a.mirror = null;
  }
  if (realm === REALM) return;
  if (a.mirror === null) a.mirror = { realm, id: realm.mirrorMade(a.owner) };
  realm.mirrorSet(a.mirror.id, effectIn(e, realm), timelineOfAnimation(a), engine().animRange(a.engineId) ?? GONE.range, stateIn(REALM, a.engineId), animationNow());
}
// …this realm's engine the one that shows it: the mirror's handle the animation itself, which `getAnimations()` finds.
REALM.mirrorMade = (anim) => {
  const id = engine().animNew(0, 0);
  HANDLES.set(id, new WeakRef(anim));
  return id;
};
REALM.mirrorDropped = (id) => {
  HANDLES.delete(id);
  engine().animCall(id, 'cancel');
  engine().animDrop('animation', id);
  drain();
};
// (…`now` the time on its document's timeline, as this one's document has another)
REALM.mirrorSet = (id, effect, timeline, range, state, now) => {
  const playState = state[0], current = state[1], start = state[2], inPercent = state[11];
  const set = (method, arg, other) => engine().animCall(id, method, arg, other);
  const on = engineTimeline(timeline);
  set('effect', effect);
  set('timeline', on[0], on[1]);
  set('rangeStart', rangeEdgeText(range[0], range[1]));
  set('rangeEnd', rangeEdgeText(range[2], range[3]));
  set('playbackRate', state[3]);
  if (current === null) set('cancel');
  else if (start !== null && playState !== 'paused') set('startTime', inPercent ? start : start + animationNow() - now);
  else {
    // (…a running mirror sought runs on: one paused is paused first, its pause over as it is sought)
    if (playState === 'paused') set('pause');
    set('currentTime', current);
    if (playState === 'running') set('play');
  }
  drain();
  realmHooks.wakeForRendering();
};
// (…its effect's moved, or which effect it plays)
REALM.effectMoved = (anim) => {
  mirrorMoved(animationOf(anim));
  reconsider(anim);
};

// What the engine says of an animation: [playState, currentTime, startTime, playbackRate, pending, readyGeneration,
// readySettled, finishedGeneration, finishedSettled, replaceState, finishNotificationQueued, whether its times are
// in percent]. (A read moves the timeline to the page's clock, which can finish the animation: what that queued — a finish
// notification — is taken now, for the next microtask checkpoint.)
const stateIn = (realm, id) => realm.engine().animState(id) ?? GONE.state;
function stateOf(anim) {
  const state = stateIn(REALM, animationOf(anim).engineId);
  drain();
  return state;
}
// …and a CSS animation's or transition's, with what style says of it — its play state above all — applied first, as
// Gecko flushes before a page's call or read takes it.
function flushedStateOf(anim) {
  if (animationOf(anim).css) flushStyleEngine();
  return stateOf(anim);
}
// A time as the engine has it, as a page is given it: milliseconds, or a CSSUnitValue in percent (web-animations-2 §2.4).
const timeValue = (time, inPercent) => (inPercent && time !== null ? unitValue('percent', time) : time);
// …and one a page gives, as the engine takes it for the animation's timeline.
const engineTime = (anim, time) => (stateOf(anim)[11] ? percentOf(time) : timeOf(time));
// The timeline of an animation: what style has a CSS animation on, as it was last styled — neither Chrome nor Firefox applies
// the style for it — until a script sets another.
function timelineOfAnimation(a) {
  if (!a.css || CSS_TIMELINES.has(a.engineId)) return a.timeline;
  const id = engine().animTimeline(a.engineId);
  if (id === undefined || id === -1) return documentTimeline;
  return id === null ? null : timelineObject(id);
}
// What of its timeline an animation runs along (web-animations-2 `rangeStart`, `rangeEnd`), from or to: `normal`, or the
// timeline range it is in, null for the timeline's own, and the offset there; a CSS animation's as it was last styled, as its
// timeline is…
function rangeEdge(anim, at) {
  const range = engine().animRange(animationOf(anim).engineId) ?? GONE.range;
  return range[at] === 'normal' ? 'normal' : { rangeName: range[at], offset: numericValue(range[at + 1]) };
}
// …as `animation-range-start` writes it, the engine's to parse, …
const rangeEdgeText = (name, offset) => (name === 'normal' ? name : `${name ?? ''} ${offset}`);
// …and one a page gives: a string, a style value — a keyword `normal` alone (Firefox, Chrome having a range's name do) — or a
// TimelineRangeOffset, `normal` where that has nothing (Firefox; Chrome starts at 0%).
function rangeText(edge) {
  if (typeof edge === 'string') return edge;
  if (slotsOf(edge, 'CSSStyleValue') === undefined) {
    if (edge.rangeName === undefined && edge.offset === undefined) return 'normal';
    return rangeEdgeText(edge.rangeName, edge.offset === undefined ? '' : styleValueText(edge.offset));
  }
  const text = styleValueText(edge);
  if (slotsOf(edge, 'CSSKeywordValue') !== undefined && text !== 'normal') throw new TypeError(`'${text}' is no offset in a timeline`);
  return text;
}
// The engine's `method` of an animation, with `arg` (and `other`): what it moved shown, held or let go — and the error it
// reports thrown.
function call(anim, method, arg, other) {
  const a = animationOf(anim);
  const error = engine().animCall(a.engineId, method, arg, other);
  if (a.mirror !== null) mirrorMoved(a);
  drain();
  realmHooks.wakeForRendering();
  reconsider(anim);
  throwFor(error, method);
}

// The promise of an animation's slot `slot` the engine's generation `state[at]` is, the state as `read` gives it: made
// when the page first asks, settled at once if the engine says it is (a rejection is always followed by a new
// generation, so a settled current one is resolved).
function promiseOf(anim, slot, at, read) {
  const state = read(anim);
  const a = animationOf(anim);
  let entry = a[slot];
  if (!entry || entry.generation !== state[at]) {
    entry = { generation: state[at] };
    entry.promise = new IntrinsicPromise((resolve, reject) => {
      entry.resolve = resolve;
      entry.reject = reject;
    });
    // (A promise nobody waits on still rejects somewhere.)
    promiseThen(entry.promise, undefined, () => {});
    if (state[at + 1]) entry.resolve(anim);
    a[slot] = entry;
  }
  return entry.promise;
}
function settle(anim, slot, generation, rejected) {
  const entry = animationOf(anim)[slot];
  if (!entry || entry.generation !== generation) return;
  if (rejected) entry.reject(new DOMException('The user aborted a request.', 'AbortError'));
  else entry.resolve(anim);
}

export const Animation = defineAnimation(EventTarget, ownRealm(REALM, 'Animation', animationOf, {
  // The Animation() constructor (web-animations §6.6.1): an animation of `effect` on `timeline` (the document's where
  // none is given), the effect taken from the animation that had it.
  construct(a, effect, timeline = documentTimeline) {
    initAnimation(a);
    if (effect) releaseEffect(effect);
    a.effect = effect;
    a.timeline = timeline;
    const on = engineTimeline(timeline);
    a.engineId = engine().animNew(effect ? effectIn(effectOf(effect), REALM) : 0, on[0], on[1]);
    if (effect) showingPropertiesOf(effectOf(effect).target);
    holdAnimation(a);
    mirrorMoved(a);
  },
  set_id(anim, id) {
    animationOf(anim).id = id;
  },
  set_effect(anim, effect) {
    const a = animationOf(anim);
    if (effect === a.effect) return;
    if (effect) releaseEffect(effect);
    if (a.effect) effectOf(a.effect).animation = null;
    a.effect = effect;
    if (effect) effectOf(effect).animation = anim;
    call(anim, 'effect', effect ? effectIn(effectOf(effect), REALM) : 0);
    mirrorMoved(a);
    if (effect) showingPropertiesOf(effectOf(effect).target);
  },
  // §4.4.1 "setting the timeline of an animation": nothing where it is the same one; the engine's steps otherwise, on
  // the new one.
  get_timeline: (anim) => timelineOfAnimation(animationOf(anim)),
  set_timeline(anim, timeline) {
    const a = animationOf(anim);
    if (timeline === timelineOfAnimation(a)) return;
    a.timeline = timeline;
    if (a.css) CSS_TIMELINES.set(a.engineId, timeline);
    const on = engineTimeline(timeline);
    call(anim, 'timeline', on[0], on[1]);
  },
  get_rangeStart: (anim) => rangeEdge(anim, 0),
  set_rangeStart(anim, edge) {
    call(anim, 'rangeStart', rangeText(edge));
  },
  get_rangeEnd: (anim) => rangeEdge(anim, 2),
  set_rangeEnd(anim, edge) {
    call(anim, 'rangeEnd', rangeText(edge));
  },
  get_playState: (anim) => flushedStateOf(anim)[0],
  get_currentTime(anim) {
    const state = stateOf(anim);
    return timeValue(state[1], state[11]);
  },
  set_currentTime(anim, time) {
    call(anim, 'currentTime', engineTime(anim, time));
  },
  get_startTime(anim) {
    const state = stateOf(anim);
    return timeValue(state[2], state[11]);
  },
  set_startTime(anim, time) {
    call(anim, 'startTime', engineTime(anim, time));
  },
  get_playbackRate: (anim) => stateOf(anim)[3],
  set_playbackRate(anim, rate) {
    call(anim, 'playbackRate', rate);
  },
  get_pending: (anim) => flushedStateOf(anim)[4],
  // (…replaced among the animations of its target: those of the engine that shows it)
  get_replaceState(anim) {
    const { mirror } = animationOf(anim);
    return mirror === null ? stateOf(anim)[9] : stateIn(mirror.realm, mirror.id)[9];
  },
  // (…style applied first for `ready`, as Gecko does; not for `finished`, which neither Chrome nor Firefox flushes for)
  get_ready: (anim) => promiseOf(anim, 'ready', 5, flushedStateOf),
  get_finished: (anim) => promiseOf(anim, 'finished', 7, stateOf),
  // (web-animations-2 §4.4.18, the engine's: animations.rs `overall_progress` — what reading it moved told, as a state
  // read tells it)
  get_overallProgress(anim) {
    const progress = engine().animOverallProgress(animationOf(anim).engineId) ?? null;
    drain();
    return progress;
  },
  play(anim) {
    if (animationOf(anim).css) flushStyleEngine();
    call(anim, 'play');
  },
  pause(anim) {
    if (animationOf(anim).css) flushStyleEngine();
    call(anim, 'pause');
  },
  finish: (anim) => call(anim, 'finish'),
  cancel: (anim) => call(anim, 'cancel'),
  reverse: (anim) => call(anim, 'reverse'),
  updatePlaybackRate(anim, rate) {
    call(anim, 'updatePlaybackRate', rate);
  },
  persist(anim) {
    const { mirror } = animationOf(anim);
    call(anim, 'persist');
    if (mirror !== null) mirror.realm.engine().animCall(mirror.id, 'persist');
  },
  // What the animation shows now, written into the target's own inline style (web-animations §4.4.19): its effect
  // stack up to and including it, composited over the target's own values — the engine's to compose, after the pending
  // style changes are applied (an effect made in this task has its keyframes computed then), and with the page laid out
  // where a value needs the target's box — and the engine's to refuse: a target that cannot have a style attribute,
  // one not rendered (animation_ops.rs `animCommitValues`).
  commitStyles(anim) {
    const a = animationOf(anim);
    const values = a.mirror === null ? REALM.commitValues(a.engineId) : a.mirror.realm.commitValues(a.mirror.id);
    if (values === COMMIT_NO_STYLE_ATTRIBUTE) {
      throw new DOMException("Failed to execute 'commitStyles' on 'Animation': the target has no style attribute.", 'NoModificationAllowedError');
    }
    if (values === COMMIT_NOT_RENDERED) {
      throw new DOMException("Failed to execute 'commitStyles' on 'Animation': the target is not rendered.", 'InvalidStateError');
    }
    // (…none for an animation with no effect, or no target: nothing to write)
    if (values.length === 0) return;
    const target = effectOf(a.effect).target;
    // (…an attribute change a custom element hears of before the call returns, as in Chrome and Firefox: its IDL says nothing)
    const ce = ceEnter();
    try { setInlineStyleProperties(target, values); } finally { ceLeave(ce); }
  },
  installEventHandlers: installEventHandlerAttrs
}));
REALM.commitValues = (id) => {
  flushStyleEngine();
  const values = engine().animCommitValues(id, false);
  if (values !== null) return values;
  NATIVE_REALM.ensureLayout();
  return engine().animCommitValues(id, true);
};
// An effect another animation is to play, let go of by the one that had it, whichever realm's.
function releaseEffect(effect) {
  const { animation } = effectOf(effect);
  if (animation) animationOf(animation).realm.Animation.set_effect(animation, null);
}

// A CSS animation (css-animations-2 §3) and a CSS transition (css-transitions-2 §4), generated from their IDL (`classOnly`):
// made by style, never by a page — the name style gave each in a slot (`handleFor`).
registerInterface('CSSAnimation', (o) => slotsOf(o, 'CSSAnimation') !== undefined);
const CSSAnimation = defineCSSAnimation(Animation, {});
registerInterface('CSSTransition', (o) => slotsOf(o, 'CSSTransition') !== undefined);
const CSSTransition = defineCSSTransition(Animation, {});

// The handle of engine animation `id`, made if the page has none yet — its effect's target `element` where the
// caller has it, else found by `resolve` (a nid to its element).
function handleFor(id, element, resolve) {
  const ref = HANDLES.get(id), held = ref && weakRefDeref(ref);
  if (held) return held;
  const info = engine().animAdopt(id);
  if (!info) return null;
  const target = element || (info[1] >= 0 ? resolve(info[1]) : null);
  const transition = info[3] === 'transition';
  const a = makeSlots(createObject(transition ? CSSTransition : CSSAnimation), 'Animation');
  adoptAnimation(a, id, info[0], target || null);
  if (transition) makeSlots(a.owner, 'CSSTransition').transitionProperty = info[2];
  else makeSlots(a.owner, 'CSSAnimation').animationName = info[2];
  return a.owner;
}

// ── Signals ─────────────────────────────────────────────────────────────────────────────────
// What the engine told the handles to do since the last look: settle a promise (microtasks, at once), run a finish
// notification at the next microtask checkpoint, or hold a handle while an event of its animation waits in the
// engine's pending animation event queue (until the rendering update after the one that dispatches it lets it go).
function drain() {
  const signals = engine().animSignals();
  if (!signals || !signals.length) return;
  for (let i = 0; i < signals.length; i += 3) {
    const kind = signals[i], id = signals[i + 1], generation = signals[i + 2];
    const handle = HANDLES.get(id);
    const anim = handle && weakRefDeref(handle);
    if (!anim || animationOf(anim).realm !== REALM) continue;   // (…a mirror's: its own engine's to tell)
    switch (kind) {
      case 'ready':
        // (…a start time and a playback rate pending until now, its mirror's too)
        if (animationOf(anim).mirror !== null) mirrorMoved(animationOf(anim));
        settle(anim, 'ready', generation, false);
        break;
      case 'readyReject': settle(anim, 'ready', generation, true); break;
      case 'finished': settle(anim, 'finished', generation, false); break;
      case 'finishedReject': settle(anim, 'finished', generation, true); break;
      case 'finishNotification':
        if (!NOTIFICATIONS.size) realmHooks.queueMicrotask(runNotifications);
        NOTIFICATIONS.set(id, anim);
        break;
      case 'eventQueued': KEPT.add(anim); break;
    }
  }
}

// (…and taken by the rendering update as it commits the animations pending, after its animation frame callbacks: their
// `ready` settled in the update that started them — timers.js)
realmHooks.animationSignals = drain;

// The finish notifications queued for the next microtask checkpoint (web-animations §4.4.2) — and run by the
// rendering update before it dispatches, which is the checkpoint "update animations and send events" has there.
const NOTIFICATIONS = new InternalMap();
function runNotifications() {
  if (!NOTIFICATIONS.size) return;
  const ids = keysOf(NOTIFICATIONS);
  NOTIFICATIONS.clear();
  for (let i = 0; i < ids.length; i++) { const id = ids[i]; engine().animCall(id, 'finishNotification', null); }
  drain();
}

// The rendering update's half (web-animations §4.2 "update animations and send events"): the engine has moved the
// timeline (`__dom.styleTick`), the microtask checkpoint runs, and then the document's pending animation events — the
// CSS animation and transition events and the Web Animations' playback events, in ONE queue, what that checkpoint
// queued among them (step 4: a `finish()` or `cancel()` in a `ready` reaction fires before this frame's animation frame
// callbacks) — are dispatched, in the order the engine sorts them (style.rs `take_animation_events`): a script
// animation's `finish` after the `transitionend` and `animationend` due with it, as in Chrome, and each animation's
// `cancel` with its own CSS cancel event, the playback one first. A CSS event is fired by `fireCss`, given the events
// and its index. What a listener queues while they are dispatched is the next update's.
export function dispatchEngineAnimationEvents(fireCss) {
  drain();
  runNotifications();
  // (…and that checkpoint's microtasks — the promises those settled — run before the events are dispatched.)
  const checkpoint = hostSteps.yield;
  if (checkpoint) checkpoint();
  drain();
  runNotifications();
  // (…and what ran out since the last frame, or was canceled, is no longer held — one whose event waits, until it is
  // dispatched; what nothing holds any more goes.)
  for (let i = 0, list = membersOf(KEPT); i < list.length; i++) { const anim = list[i]; reconsider(anim); }
  sweep();
  const events = engine().styleTakeAnimationEvents();
  if (!events || !events.length) return;
  // (…each followed by the microtask checkpoint its listeners' "clean up after running script" performs — what a
  // listener's promise resolved runs before the next event, and before this frame's animation frame callbacks.)
  for (let i = 0; i < events.length; i += 7) {
    if (events[i + 1] === null) {
      // (…a mirror's removal its animation's, the rest its own engine's to tell)
      const handle = HANDLES.get(events[i + 5]), anim = handle && weakRefDeref(handle), realm = anim && animationOf(anim).realm;
      if (anim && (realm === REALM || events[i] === 'remove')) realm.firePlaybackEvent(anim, events[i], events[i + 4], events[i + 6], events[i + 3] === 'percent');
    } else {
      fireCss(events, i);
    }
    if (checkpoint) checkpoint();
  }
}

REALM.firePlaybackEvent = (anim, type, currentTime, timelineTime, inPercent) => {
  const init = { __proto__: null, currentTime: timeValue(currentTime, inPercent), timelineTime: timeValue(timelineTime, inPercent) };
  dispatchWithOnHandler(anim, new AnimationPlaybackEvent(type, init));
};

// The handle a CSS animation's event carries — made now if the page has none yet, for the element the event is fired
// at (the animation's owner, the originating element of a pseudo-element's).
export function engineAnimationHandle(id, element) {
  return (id && handleFor(id, element)) || null;
}

// ── What a page asks of an element / the document ───────────────────────────────────────────
// The relevant animations (§5.3), in composite order — the engine's answer, after the style changes pending are
// applied (a CSS animation declared in this task is one). With `subtree`, its pseudo-elements' and its descendants'
// too, whose targets are found as the document's are.
export function engineAnimationsOn(el, options) {
  const { subtree, pseudoElement } = options;
  const pseudo = pseudoElementOf(pseudoElement);
  const realm = showingRealmOf(el);
  if (realm !== REALM) return realm.animationsOn(el, options);
  const nid = arenaNid(el);
  if (nid < 0) return pageList();
  flushStyleEngine();
  const ids = engine().animList(nid, pseudo, subtree) ?? newList();
  if (!subtree) return listFilter(listMap(ids, (id) => handleFor(id, el)), Boolean);
  return listFilter(listMap(ids, (id) => handleFor(id, null, targetFinder(el))), Boolean);
}

// …and of a document or a shadow root: the animations whose target is a descendant of it — in its own tree, so a shadow
// tree's are its shadow root's and not the document's.
export function engineAnimationsIn(root) {
  const realm = showingRealmOf(root);
  if (realm !== REALM) return realm.animationsIn(root);
  const doc = nodeTypeOf(root) === NODE_DOC ? root : nodeDocumentOf(root);
  if (doc !== globalThis.document) return pageList();
  flushStyleEngine();
  const find = targetFinder(doc);
  return listFilter(listMap(engine().animList(arenaNid(root), null, true) ?? newList(), (id) => handleFor(id, null, find)), Boolean);
}

REALM.animationsOn = engineAnimationsOn;
REALM.animationsIn = engineAnimationsIn;

// The element of a nid under `root` — for the targets of animations the page has no handle for yet, the engine's answer.
function targetFinder(root) {
  return (nid) => {
    const node = nodesByNid(root, typedArrayOf(Float64Array, [nid])).get(nid);
    return node && nodeTypeOf(node) === NODE_ELEMENT ? node : undefined;
  };
}

// `element.animate(keyframes, options)` — the arguments the Element bindings converted: an effect, an animation of it
// on the options' timeline where they give one — null too — else the document's, played. (Its `id` and its play the
// animation's own, not the members a page may have put on Animation.prototype.)
export function animateWithEngine(el, keyframes, options) {
  const dict = typeof options === 'object';
  const timeline = dict && options.timeline !== undefined ? options.timeline : documentTimeline;
  const anim = new Animation(keyframeEffect(KeyframeEffect, el, keyframes, options), timeline);
  if (dict) {
    animationOf(anim).id = options.id;
    if (options.rangeStart !== 'normal') call(anim, 'rangeStart', rangeText(options.rangeStart));
    if (options.rangeEnd !== 'normal') call(anim, 'rangeEnd', rangeText(options.rangeEnd));
  }
  call(anim, 'play');
  return anim;
}

// The page's animations are the engine's (in a document realm, `enableStylo`): these are the constructors a page
// sees, and what `element.animate` / `getAnimations` answer with.
export function installEngineAnimations() {
  realmHooks.updateStyle = flushStyleEngine;
  useEngineAnimations({ animate: animateWithEngine, on: engineAnimationsOn, in: engineAnimationsIn });
}
