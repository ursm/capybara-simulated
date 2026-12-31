// CSS Font Loading (FontFace / FontFaceSet), generated from their IDL. A downloaded face (`@font-face` with a `url()`
// src) begins loading the first time text needs it — the engine begins its download (font_files.rs), the way Chrome
// loads a web font on first use, and lays the text out with the fallback until it lands as a task — and `document.fonts`
// is the set of the document's CSS-connected faces plus what script added: its loading cycle the engine's
// (font_face_set.rs: `loading` as a face begins loading, `loaded` as the last one settles and its document is completely
// loaded, `ready` fulfilled then), its tasks — `loading`, then `loadingdone` / `loadingerror` with the faces — and its
// promises this side's; `load()` / `check()` take a font shorthand.
// A FontFace descriptor is parsed by its `@font-face` grammar, the engine's: setting an invalid value throws SyntaxError,
// and an invalid value passed to the CONSTRUCTOR errors the face (its `load()` rejects SyntaxError, its status is
// 'error') rather than throwing.

import { EventTarget, FontFaceSetLoadEvent, installEventHandlerAttrs } from './events.js';
import { fireEvent } from './dispatch.js';
import { askWantedFaces, fontFileFromBytes } from './font-metrics.js';
import { nidOf } from './node-identity.js';
import { foreignRealmOf, rareDataOf, REALM as NATIVE_REALM, sameObject } from './native-query-shadow.js';
import { apiBaseURL } from './platform-globals.js';
import { defineFontFace, defineFontFaceSet } from './generated/bindings.js';
import {
  Dictionary,
  IntrinsicPromise,
  PLATFORM,
  bufferSourceBytes,
  promiseAll,
  promiseResolvedWith,
  promiseThen,
  promiseThenChained,
  rejectedPromise,
  resolvedPromise,
  slotsOf
} from './webidl.js';
import { DOMException } from './dom-exception.js';
import {
  builtList, dom, engineOf, hooksOf, hostSteps, listConcat, listEach, listEvery, listFlatMap, listFrom, listMap, pageList,
  realmHooks
} from './engine.js';
import { InternalSet } from './intrinsics.js';
import { FAMILY, STATUS, ERROR_MESSAGE, RULE } from './generated/engine/font_face_state.js';
import { FACE_LOADED, FACE_LOADING, FACE_LANDED } from './generated/engine/font_resolve.js';
import { LOADING_EVENT } from './generated/engine/font_face_set.js';
import { UNLOADED, LOADING, LOADED } from './generated/engine/font_face_state.js';
import { LAY_OUT_SHOWN } from './generated/engine/walk_ops.js';

// The FontFace attributes that reflect a descriptor, in the order the engine holds them (font_faces.rs
// `FACE_ATTRIBUTE_DESCRIPTORS`), and the face's other fields it reads (font_face_state.rs `ffField`).
const FONT_DESCRIPTORS = [
  'style', 'weight', 'width', 'unicodeRange', 'featureSettings', 'variationSettings', 'display', 'ascentOverride',
  'descentOverride', 'lineGapOverride', 'sizeAdjust'
];
const WIDTH = FONT_DESCRIPTORS.indexOf('width');
const STATUSES = ['unloaded', 'loading', 'loaded', 'error'];
// A FontFace's slots: its state, the engine's (font_face_state.rs: its family and descriptors, its source, its status,
// the error its constructor's arguments gave it, and for a CSS-connected face the rule it is of), its realm's global
// (whose hooks load and settle it, whichever realm calls), and its `loaded` promise and how to settle it — which resolves
// with the face itself (`owner`, its slots'). The sets that hold it, of whichever realm, are the engine's (`ffSets`).
const faceOf = (o) => slotsOf(o, 'FontFace');
const field = (s, f) => dom.ffField(s.state, f);
const statusOf = (s) => field(s, STATUS);
// Its `loaded` promise, made when first asked for — handled, as an `error` face rejects it and nobody has to listen.
function loadedOf(s) {
  if (!s.loaded) {
    let settle;
    s.loaded = new IntrinsicPromise((resolve, reject) => { settle = { resolve, reject }; });
    s.settle = settle;
    promiseThen(s.loaded, undefined, () => {});
  }
  return s.loaded;
}
// Loading: its status `loading` and each set that holds it told, the engine's (font_face_set.rs `face_moved`), whose
// `ready` the bindings settle. False where it was not `unloaded`.
function startFace(s) {
  const sets = dom.ffStart(s.state, s.owner);
  if (sets === false) return false;
  syncReadyOf(sets);
  return true;
}
// Settled: loaded or errored, its promise with it, and each set that holds it told. What text it lays out with is the
// engine's, which measures with its file from the download's landing on (font_files.rs).
function finishFace(s, ok, syntax = false) {
  const sets = dom.ffSettle(s.state, ok, s.owner);
  if (sets === false) return;
  loadedOf(s);
  if (ok) s.settle.resolve(s.owner);
  else s.settle.reject(new DOMException('A network error occurred.', syntax ? 'SyntaxError' : 'NetworkError'));
  syncReadyOf(sets);
}
// …a task later (`ffSettleTask`, queued on the event loop of the realm whose engine is asked).
hostSteps.finishFontFace = (face, ok, syntax) => finishFace(faceOf(face), ok, syntax);
// …and a CSS-connected face whose file layout already had starts settled — loaded, or failed.
function startSettled(s, ok) {
  dom.ffSettle(s.state, ok);
  s.loaded = ok ? resolvedPromise(s.owner) : rejectedPromise(new DOMException('A network error occurred.', 'NetworkError'));
  promiseThen(s.loaded, undefined, () => {});
}
// load(): the face `loading` — each set that holds it with it — its sources tried in order — a `url()` downloaded (a
// controlling service worker answers first), a `local()` one loaded where this machine has the font under the name —
// and the face settled by whether one gave a file native reads (font_files.rs `face_file`), as a task: CSS Font
// Loading "when the load operation completes … queue a task" — a download's landing (`fontFaceLanded`), else one of its
// own. A settled or loading face's promise as it is. (A face of `local()` sources alone where none is installed
// rejects `loaded` with a NetworkError, as Chrome does — `font-face-reject`.)
function loadFace(s) {
  if (!startFace(s)) return loadedOf(s);
  let file = null;
  try { file = hooksOf(s.global).faceFile(s.state, s.owner); } catch (_) { file = null; }
  if (file !== undefined) engineOf(s.global).ffSettleTask(s.state, s.owner, file !== null, false);
  return loadedOf(s);
}
// …a download it waited for landed (font-metrics.js `landFont`): settled by whether its sources gave a file.
export function fontFaceLanded(face, ok) {
  finishFace(faceOf(face), ok);
}
// A descriptor set: parsed by its grammar (a SyntaxError for what it refuses — a set never errors the face), serialized,
// and the document's set told, where it holds the face. The family's strictly, the setter's steps, which #6236 left as
// they were.
const setter = (name, f) => (face, v) => {
  if (!dom.ffSet(faceOf(face).state, f, v)) {
    throw new DOMException(`Failed to set the '${name}' property on 'FontFace': Failed to set '${v}' as a property value.`, 'SyntaxError');
  }
  descriptorChanged(face);
};
const descriptorAccessors = Object.fromEntries(listFlatMap(FONT_DESCRIPTORS, (name, i) => [
  [`get_${name}`, (f) => field(faceOf(f), i)],
  [`set_${name}`, setter(name, i)]
]));
export const FontFace = defineFontFace({
  construct(s, family, source, descriptors) {
    // (…its family, its descriptors and its `src` parsed by the engine — one that does not parse errors the face, which
    // is `error` at once and its `loaded` already rejected, whether or not `load()` is ever called: Chrome)
    s.state = new dom.FontFaceStateBase(
      family, typeof source === 'string' ? source : null, apiBaseURL(), listMap(FONT_DESCRIPTORS, (name) => (
        // (`stretch`, the alias, where no `width` is given)
        name === 'width' ? descriptors.width ?? descriptors.stretch : descriptors[name]
      ))
    );
    s.global = globalThis;
    s.loaded = null;
    s.settle = null;
    const error = field(s, ERROR_MESSAGE);
    if (error !== null) {
      loadedOf(s);
      s.settle.reject(new DOMException(error, 'SyntaxError'));
    } else if (typeof source !== 'string') {
      // A buffer source is the face's own bytes, parsed at construction: a buffer that is no font fails the face
      // (Chrome: `error`, `loaded` rejects with a SyntaxError).
      dom.ffStart(s.state);
      const path = fontFileFromBytes(bufferSourceBytes(source));
      dom.ffSetFile(s.state, path);
      dom.ffSettleTask(s.state, s.owner, path !== null, true);
    }
  },
  get_family: (f) => field(faceOf(f), FAMILY),
  set_family: setter('family', FAMILY),
  ...descriptorAccessors,
  get_stretch: descriptorAccessors.get_width,
  set_stretch: setter('stretch', WIDTH),
  // (the descriptor it was of is gone from css-fonts-4, whose draft's IDL has the attribute yet: `normal`, whatever it is set
  // to, as in Firefox; Chrome parses it still)
  get_variant: () => 'normal',
  set_variant() {},
  get_status: (f) => STATUSES[statusOf(faceOf(f))],
  get_loaded: (f) => loadedOf(faceOf(f)),
  load: (f) => loadFace(faceOf(f))
});
// A face the document's set holds matches by its descriptors, so rewriting one changes what the set holds as surely as
// adding the face does (`fontface-descriptor-updates-2`: a style swapped, a family renamed, and the next measure takes
// them) — every set's that holds it, another realm's too. The document's index was rebuilt on every DOM mutation until
// it keyed on what decides it, and so saw these only when a mutation happened to follow.
function descriptorChanged(face) {
  for (let i = 0, list = dom.ffSets(faceOf(face).state); i < list.length; i++) {
    const set = list[i];
    const t = setOf(set);
    dom.fsTouch(t.state);
    facesChanged(t);
  }
}

// What font matching reads of a face: its state.
const faceStateOf = (face) => faceOf(face).state;

// A FontFaceSet's slots: its realm's global (whose hooks read its document's faces and run its loading cycle, whichever
// realm calls) and how that realm makes a face, its document (none for a worker's), its state, the engine's (font_face_set.rs: its CSS-connected faces, the faces script added and the
// generation of what script made it HOLD — a face added, deleted, or one of its descriptors rewritten — which the
// document's face list is handed by, font_faces.rs `hand`; and its loading cycle, the faces it waits on and
// whether its task is queued, and whether the rendering update owes its document a layout to load the faces its text
// needs: `fsUsedFontsDue`), and its `ready` promise and how to settle it.
const setOf = (o) => slotsOf(o, 'FontFaceSet');
// …how its realm makes a CSS-connected face, of its rule's family, `src` and descriptors (FONT_DESCRIPTORS' order, empty
// for one not declared) — `[face, state]`, for the engine (`fsConnect`). Its descriptors are its rule's alone (§2.2):
// none read off `Object.prototype`, where a page's property would name one, or its getter run mid-connect.
function makeConnected(family, src, attributes) {
  const desc = new Dictionary();
  listEach(FONT_DESCRIPTORS, (name, i) => { if (attributes[i]) desc[name] = attributes[i]; });
  const face = new FontFace(family, src, desc);
  return [face, faceOf(face).state];
}
// The CSS-connected faces, in stylesheet order — the engine's (font_face_set.rs `fsConnect`: a FontFace per applying rule
// of its realm's document whose `src` names a source this UA can use — Chrome: a rule of only
// `format("embedded-opentype")` sources is no face of the set — reused while the rule names the font it was made of, its
// attributes its rule's descriptors as they are now). A face made here starts at the status the engine says — loaded,
// failed or loading where text needed its file before script looked at `document.fonts` — but THE face `fontSetFace` is
// `materialising` for its own cycle, which settles there. Each is linked to the set, as a face its own `load()` settles
// through.
function connectedFaces(t, materialising = null) {
  const connected = engineOf(t.global).fsConnect(t.state, t.makeConnected, materialising);
  const faces = connected[0], made = connected[1], statuses = connected[2];
  for (let i = 0; i < made.length; i++) {
    const s = faceOf(made[i]), status = statuses[i];
    if (status === LOADING) startFace(s);
    else if (status !== UNLOADED) startSettled(s, status === LOADED);
  }
  return faces;
}
// Reading the set lays the document out first: Chrome has loaded the faces its rendered text needs by the time script
// looks, and layout is what loads them here — of what the page shows: those of text it skips once that is laid out (Chrome;
// Firefox loads them with the others, and css-fonts-4 §4.8.1 has them "only downloaded when used within a document").
function allFaces(t) {
  flushLayout(t);
  return listConcat(connectedFaces(t), dom.fsAdded(t.state));
}
// (…by the realm whose document it is, through no member a page may have replaced)
function flushLayout(t) {
  if (!t.doc) return;
  try { (foreignRealmOf(t.doc) ?? NATIVE_REALM).ensureLayout?.(LAY_OUT_SHOWN); } catch (_) {}
}
// (…what it holds moved — the engine's generation of it with it, font_face_set.rs: text is measured again)
function facesChanged(t) {
  hooksOf(t.global).rulesMoved?.();
}
// The engine reports what a face of the realm's list came to here — by the face (its rule's identity, or the FontFace
// script added), as it says (font_resolve.rs `settle`, `FACE_*`) — and the face goes through its loading: `loading` as its download begins,
// settled as it lands — or, its file there as it was first asked for, `loading` now and settled a task later (CSS Font Loading "load()": "when the load operation
// completes … queue a task"). Nothing here touches layout: a listener that mutates the DOM must not re-enter the pass
// that asked for the face; the set's events go out as tasks (`fireFontLoadEvents`).
export function fontSetFace(set, who, what) {
  const t = setOf(set);
  let face = null;
  if (typeof who === 'number') {
    face = engineOf(t.global).fsCssFace(t.state, who) ?? null;
    if (!face) {
      // Materialise the rule's face (no layout) as `unloaded`: THIS is its loading; other CSS faces still take their
      // status from what their downloads came to.
      connectedFaces(t, who);
      face = engineOf(t.global).fsCssFace(t.state, who) ?? null;
    }
  } else if (faceOf(who) !== undefined) face = who;
  if (!face) return;
  const s = faceOf(face);
  if (what === FACE_LOADING) {
    startFace(s);
    return;
  }
  const ok = (what & FACE_LOADED) !== 0;
  if (what & FACE_LANDED) {
    finishFace(s, ok);
    return;
  }
  startFace(s);
  engineOf(t.global).ffSettleTask(s.state, face, ok, false);
}
// The tasks a set's loading cycle queues (font_face_set.rs `queue_events`): its `loading` event, or its `loadingdone` and
// `loadingerror` with the faces that loaded or failed.
hostSteps.fireFontLoadEvents = (set, which) => {
  const t = setOf(set);
  if (which === LOADING_EVENT) {
    fireEvent(t.owner, new FontFaceSetLoadEvent('loading', { __proto__: null, fontfaces: pageList() }));
    return;
  }
  const lists = engineOf(t.global).fsTakeDone(t.state);
  fireEvent(t.owner, new FontFaceSetLoadEvent('loadingdone', { __proto__: null, fontfaces: builtList(lists[0]) }));
  if (lists[1].length) fireEvent(t.owner, new FontFaceSetLoadEvent('loadingerror', { __proto__: null, fontfaces: builtList(lists[1]) }));
};
// A set's loading cycle stepped: its `ready` promise as the engine has it (`fsReady`: which one, and whether fulfilled) —
// one made pending resolved where it is fulfilled, or replaced (a replaced one was fulfilled first).
// (…each of `sets`)
function syncReadyOf(sets) {
  for (let i = 0; i < sets.length; i++) syncReady(setOf(sets[i]));
}
function syncReady(t) {
  const ready = engineOf(t.global).fsReady(t.state), epoch = ready >>> 1, fulfilled = (ready & 1) === 1;
  if (t.readySettle !== null && (fulfilled || epoch !== t.readyEpoch)) {
    const settle = t.readySettle;
    t.readySettle = null;
    settle(t.owner);
  }
  if (epoch !== t.readyEpoch) {
    t.readyEpoch = epoch;
    t.readyPromise = null;
  }
  return fulfilled;
}
// The faces of a set that `font` and `text` match — `check()`'s and `load()`'s (CSS Font Loading "find the matching font
// faces"): the engine's font matching over their families and descriptors (font_faces.rs `matching`: the nearest
// stretch, the same style, the nearest weight, a `unicode-range` covering a character of `text`); a shorthand that does
// not parse is a SyntaxError. (…check()'s message its operation's, load()'s rejection the bare one: Chrome)
function matchingFaces(t, font, text, prefix) {
  const faces = allFaces(t);
  const picked = dom.fontFacesMatching(font, text, listMap(faces, faceStateOf));
  if (picked === null) throw new DOMException(`${prefix}Could not resolve '${font}' as a font.`, 'SyntaxError');
  return listFrom(picked, (i) => faces[i]);
}
function clearFaces(set) {
  const t = setOf(set);
  if (dom.fsClear(t.state).length) facesChanged(t);
  syncReady(t);
}
// …and a document's, where it has made its set, as the document is renewed — not through its `fonts`, which a page's
// element named `fonts` answers ([LegacyOverrideBuiltIns]).
realmHooks.clearDocumentFonts = (doc) => {
  const set = rareDataOf(doc)?.fontFaceSet;
  if (set) clearFaces(set);
};
export const FontFaceSet = defineFontFaceSet(EventTarget, {
  init(slots, doc) {
    slots.global = globalThis;
    slots.makeConnected = makeConnected;
    slots.doc = doc;
    // (…pending on the environment while its document — its realm's, which loads — is not yet completely loaded)
    const loading = doc !== null && doc === globalThis.document && !dom.docCompletelyLoaded(nidOf(doc));
    slots.state = new dom.FontFaceSetStateBase(slots.owner, loading);
    // (…the realm's own — its document's, a worker's — the one the faces it adds resolve families by: font_resolve.rs)
    if (doc === null ? realmHooks.isWorker === true : doc === globalThis.document) dom.fontSetOfRealm(slots.state);
    slots.readyPromise = null;
    slots.readySettle = null;
    slots.readyEpoch = 0;
  },
  // (…the set's faces, the CSS-connected ones first: setlike<FontFace> over them)
  setOf: (set) => new InternalSet(allFaces(setOf(set))),
  // add(): a face script made, once (a CSS-connected face is in the set already).
  add(set, font) {
    const t = setOf(set);
    if (!dom.fsAdd(t.state, font, faceOf(font).state)) return set;
    facesChanged(t);
    syncReady(t);
    return set;
  },
  delete(set, font) {
    const t = setOf(set);
    const had = dom.fsDelete(t.state, font);
    if (had) facesChanged(t);
    syncReady(t);
    return had;
  },
  clear: clearFaces,
  // load(): every face `font` and `text` match fetched, resolved with them once in — a face that failed rejects it
  // (NetworkError).
  load(set, font, text) {
    const t = setOf(set);
    const faces = matchingFaces(t, font, text, '');
    for (let i = 0; i < faces.length; i++) {
      const f = faces[i];
      const s = faceOf(f);
      if (statusOf(s) !== UNLOADED) continue;
      const rule = field(s, RULE);
      // (…a CSS-connected face's by the engine of its set's realm, which settles it: font_resolve.rs `fontFaceFile`)
      if (rule !== null) engineOf(t.global).fontFaceFile(rule);
      else loadFace(s);
    }
    return promiseThenChained(promiseAll(listMap(faces, (f) => loadedOf(faceOf(f)))), () => faces);
  },
  // check(): every face `font` and `text` match loaded — none to load among them, or none matched at all.
  check: (set, font, text) => listEvery(matchingFaces(setOf(set), font, text, "Failed to execute 'check' on 'FontFaceSet': "), (f) => statusOf(faceOf(f)) === LOADED),
  // ready: its [[ReadyPromise]] — the engine's to say which, and whether fulfilled (`syncReady`) — the document laid out
  // first, which begins the loads its rendered text needs, and its CSS-connected faces made, a face loading already
  // `loading` in the set (Chrome and Firefox: a new one at once as a face begins loading, csim-bench font7 `f6`, `f18`).
  get_ready(set) {
    const t = setOf(set);
    allFaces(t);
    const fulfilled = syncReady(t);
    if (!t.readyPromise) {
      t.readyPromise = fulfilled ? promiseResolvedWith(set) : new IntrinsicPromise((resolve) => { t.readySettle = resolve; });
    }
    return t.readyPromise;
  },
  // status: the engine's, its CSS-connected faces made first (a face loading already in it).
  get_status(set) {
    const t = setOf(set);
    connectedFaces(t);
    return dom.fsLoading(t.state) ? 'loading' : 'loaded';
  },
  installEventHandlers: installEventHandlerAttrs
});
// A document's set (`document.fonts`), or a worker's (`self.fonts`, of no document).
const newFontFaceSet = realmHooks.newFontFaceSet = (doc) => new FontFaceSet(PLATFORM, doc);
const documentFonts = realmHooks.documentFonts = sameObject('fontFaceSet', newFontFaceSet);

// At each rendering update, after its style update (timers.js `RENDER_RESOURCES`), load the faces this realm's rendered
// text needs — a browser loads a used font at the update's layout even if no script measured it (`font-face-reject`
// relies on it) — by laying its document out where the engine says that may begin one (font_face_set.rs
// `fsUsedFontsDue`: a face added, the document's `@font-face` rules moved, once initially, or a face of the list nothing
// has asked for yet, which text changed since the last layout may use), so a page whose faces have all been asked for
// pays nothing, and one with a face unasked only a layout its changes owed anyway; and the faces of a `unicode-range` split its text
// asked for since begun (`askWantedFaces`). And once more as the document's load is about to fire (bridge.entry.js
// `fireWindowLoad`): the faces its text needs begun loading before it, which it waits for (Chrome and Firefox: a page
// whose text uses a face fires its `load` once the face is in, whatever script did or did not read — csim-bench font7
// `f11`).
function loadUsedFonts() {
  const doc = globalThis.document;
  if (!doc) return;
  let set = rareDataOf(doc)?.fontFaceSet;
  if (!set) {
    // (…a page that declares an `@font-face` its rendered text uses loads it with no script at all: its set made — its
    // first update owed — only where it declares one, so a page with none pays nothing)
    if (!dom.fontsDeclared()) return;
    set = documentFonts(doc);
  }
  const t = setOf(set);
  if (dom.fsUsedFontsDue(t.state)) flushLayout(t);
  askWantedFaces();
}
realmHooks.loadUsedFonts = loadUsedFonts;
// …and the document completely loaded (bridge.entry.js `fireWindowLoad`): its set pending on the environment no more —
// switched to loaded where it was stuck on it (font_face_set.rs `fsEnvironmentSettled`).
realmHooks.fontsEnvironmentSettled = (doc) => {
  const set = rareDataOf(doc)?.fontFaceSet;
  if (!set) return;
  const t = setOf(set);
  dom.fsEnvironmentSettled(t.state);
  syncReady(t);
};
