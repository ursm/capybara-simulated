// The Geolocation API (W3C Geolocation) and the Permissions API's `query` (W3C Permissions), generated from their IDL:
// what a request answers and the permissions' states are the engine's (geolocation.rs) — from the position the driver
// session emulates (browser.rb `set_geolocation`), the engine's by the session's partition — and each
// callback is called in a task of its own (the geolocation task source), a watch's again whenever the emulated
// position moves (`geolocationChanged`): a notice every agent of the session is told — each window that watches,
// and each window or worker that holds a PermissionStatus (engine-notices.js) — its own to act on. A member called on
// another realm's object — a frame's Geolocation handed to this realm's `clearWatch` — runs as that realm's
// (webidl.js `ownRealm`): its watch ids and its statuses.

import { EventTarget, dispatchWithOnHandler, installEventHandlerAttrs, Event } from './events.js';
import {
  defineGeolocation,
  defineGeolocationCoordinates,
  defineGeolocationPosition,
  defineGeolocationPositionError,
  definePermissions,
  definePermissionStatus
} from './generated/bindings.js';
import { PLATFORM, ownRealm, slotsOf, toBoolean, toDOMString, toUSVString, exposeInterface } from './webidl.js';
import { joinAgent } from './engine-notices.js';
import { DOMException } from './dom-exception.js';
import { queueTask, platformDateNow } from './timers.js';
import { isSecure, reportError } from './platform-globals.js';
import { dom, hostObject, hostSteps, listEach, membersOf, newList } from './engine.js';
import { InternalMap, InternalSet, weakRefDeref } from './intrinsics.js';
import { MOVED } from './generated/engine/geolocation.js';

// The driver session whose emulated position a request reads (geolocation.rs `SOURCES`).
const session = () => hostObject.sessionPartition();

const coordinatesBinding = defineGeolocationCoordinates({
  init(s, fields) { s.fields = fields; },
  get_accuracy: (s) => s.fields[0],
  get_latitude: (s) => s.fields[1],
  get_longitude: (s) => s.fields[2],
  get_altitude: (s) => s.fields[3],
  get_altitudeAccuracy: (s) => s.fields[4],
  get_heading: (s) => s.fields[5],
  get_speed: (s) => s.fields[6]
});
const positionBinding = defineGeolocationPosition({
  init(s, fields) {
    s.coords = coordinatesBinding.create(fields);
    s.timestamp = fields[7];
  }
});
// GeolocationPositionError's messages, by code — Chrome's.
const ERROR_MESSAGES = [null, 'User denied Geolocation', 'Position unavailable', 'Timeout expired'];
const errorBinding = defineGeolocationPositionError({
  init(s, code) { s.code = code; },
  get_message: (s) => ERROR_MESSAGES[s.code]
});
const POSITION_UNAVAILABLE = 2;  // IDL: GeolocationPositionError
exposeInterface('GeolocationCoordinates', coordinatesBinding.interface);
exposeInterface('GeolocationPosition', positionBinding.interface);
exposeInterface('GeolocationPositionError', errorBinding.interface);

// "Call back with" a request's answer — a position, or an error's code — in a task: the success callback with a new
// GeolocationPosition, the error callback (where one was given) with a new GeolocationPositionError; what one throws
// reported. `live` says, as the task runs, whether it is still owed (a watch cleared since is not).
function callBack(answer, success, error, live = () => true) {
  queueTask(() => {
    if (!live()) return;
    const pair = typeof answer === 'number' ? [error, () => errorBinding.create(answer)] : [success, () => positionBinding.create(answer)];
    const callback = pair[0], arg = pair[1];
    if (callback === null) return;
    try { callback(arg()); } catch (e) { reportError(e, callback); }
  });
}
// "Request a position" (geolocation.rs `request`) — `watch` its watch's id, 0 for none: none for a document that is not
// fully active.
function requestPosition(options, watch = 0) {
  if (!dom.documentFullyActive()) return POSITION_UNAVAILABLE;
  // (…none for a context that is no secure one, Geolocation's permission denied: Chrome and Firefox on a LAN IP alike)
  if (!isSecure()) {
    if (watch) dom.geolocationClearWatch(watch);
    return PERMISSION_DENIED;
  }
  return dom.geolocationRequest(session(), watch, options.timeout, platformDateNow());
}

// A binding whose members run as the realm of the object they are called on (`ownRealm`): its slots name that realm.
const REALM = {};
const ownMembers = (name, members) => ({ init(s) { s.realm = REALM; }, ...ownRealm(REALM, name, (s) => s, members) });
// The notice an agent is told as the emulated position moves (geolocation.rs `MOVED`): this realm one of them as it first
// watches or holds a status.
const joinMoves = () => joinAgent(MOVED, MOVED, moved);

// A watch's callbacks, by its id (the engine's watch ids: `__dom.geolocationWatch`).
const watches = new InternalMap();
const geolocationBinding = defineGeolocation(ownMembers('Geolocation', {
  getCurrentPosition(_, success, error, options) {
    callBack(requestPosition(options), success, error);
  },
  // (…none for a document that is not fully active, whose request answers POSITION_UNAVAILABLE: 0)
  watchPosition(_, success, error, options) {
    if (!dom.documentFullyActive()) {
      callBack(POSITION_UNAVAILABLE, success, error);
      return 0;
    }
    joinMoves();
    const id = dom.geolocationWatch();
    watches.set(id, { success, error, options });
    watchRequest(id);
    return id;
  },
  clearWatch(_, id) {
    dom.geolocationClearWatch(id);
    watches.delete(id);
  }
}));
// …a watch's: called back while its id is among the watch ids — but for the denial that removes it, whose error it is
// called back with all the same.
const PERMISSION_DENIED = 1;  // IDL: GeolocationPositionError
function watchRequest(id) {
  const watch = watches.get(id), live = () => dom.geolocationWatches(id);
  const answer = requestPosition(watch.options, id);
  callBack(answer, watch.success, watch.error, answer === PERMISSION_DENIED ? undefined : live);
  if (!live()) watches.delete(id);
}
exposeInterface('Geolocation', geolocationBinding.interface);
export const geolocation = geolocationBinding.create();

// A PermissionStatus: the permission its descriptor names, what that says of what it needs (`member`), and the state it
// last had, which moves — `change` fired at it — when the emulated source does. Each a page holds is kept by a weak
// reference, to be told; one with a `change` listener by a strong one too (`listened`, events.js).
const statusOf = (o) => slotsOf(o, 'PermissionStatus');
const PermissionStatus = definePermissionStatus(EventTarget, {
  init(slots, name, member, state) {
    slots.name = name;
    slots.member = member;
    slots.state = state;
    slots.listened = pinListened;
  },
  installEventHandlers: installEventHandlerAttrs
});
exposeInterface('PermissionStatus', PermissionStatus);
const statuses = new InternalSet(), listenedStatuses = new InternalSet();
function pinListened(status, listened) {
  if (listened) listenedStatuses.add(status);
  else listenedStatuses.delete(status);
}
// …each still held, those let go of forgotten.
function heldStatuses() {
  const refs = membersOf(statuses), held = newList();
  for (let i = 0; i < refs.length; i++) {
    const status = weakRefDeref(refs[i]);
    if (status === undefined) statuses.delete(refs[i]);
    else held[held.length] = status;
  }
  return held;
}

// `query(permissionDesc)` (Permissions §7.1): none for a window whose document is not fully active — an
// InvalidStateError — else its descriptor's `name`, a required DOMString naming a powerful feature, and what that
// descriptor must say of it (geolocation.rs `Needs`) — a TypeError or NotSupportedError, as Chrome words them — and a
// PermissionStatus of its state, resolved in a task.
const QUERY_ERROR = "Failed to execute 'query' on 'Permissions': ";
const NAME_ERROR = QUERY_ERROR + "Failed to read the 'name' property from 'PermissionDescriptor': ";
const NOT_SUPPORTED = 0, WORDS = 1;
function permissionState(name, member) {
  return dom.permissionState(name, session(), member);
}
const permissionsBinding = definePermissions(ownMembers('Permissions', {
  query(_, descriptor) {
    if (globalThis.document !== undefined && !dom.documentFullyActive()) {
      throw new DOMException(QUERY_ERROR + 'The document is not active', 'InvalidStateError');
    }
    const raw = descriptor.name;
    if (raw === undefined) throw new TypeError(NAME_ERROR + 'Required member is undefined.');
    const name = toDOMString(raw, false, NAME_ERROR);
    const needs = dom.permissionMember(name);
    let member = null;
    if (needs !== undefined) {
      const v = descriptor[needs[0]];
      member = needs[1] ? String(toBoolean(v)) : v === undefined ? null : toUSVString(v, QUERY_ERROR);
    }
    const state = permissionState(name, member);
    if (typeof state !== 'string') {
      if (state[NOT_SUPPORTED]) throw new DOMException(QUERY_ERROR + state[WORDS], 'NotSupportedError');
      throw new TypeError(state[WORDS] ? QUERY_ERROR + state[WORDS] : NAME_ERROR + `The provided value '${name}' is not a valid enum value of type PermissionName.`);
    }
    joinMoves();
    return new Promise((resolve) => {
      queueTask(() => {
        const status = new PermissionStatus(PLATFORM, name, member, permissionState(name, member));
        heldStatuses();
        statuses.add(new WeakRef(status));
        resolve(status);
      });
    });
  }
}));
exposeInterface('Permissions', permissionsBinding.interface);
export const permissions = permissionsBinding.create();

// The emulated position moved (browser.rb `set_geolocation`): the session's `source` — JSON — and every agent of the
// session told (`__dom.geolocationMoved`).
hostSteps.geolocationChanged = (source) => dom.geolocationMoved(session(), source);
// …and told: each of this realm's watches called back with what a request answers now, and each PermissionStatus whose
// state moved told — `change` — none of it for a window whose document is not fully active (whose updates are "dropped
// on the floor").
function moved() {
  if (globalThis.document !== undefined && !dom.documentFullyActive()) return;
  for (let i = 0, list = dom.geolocationWatches(); i < list.length; i++) {
    const id = list[i];
    if (watches.has(id)) watchRequest(id);
  }
  listEach(heldStatuses(), (status) => {
    const s = statusOf(status), state = permissionState(s.name, s.member);
    if (state === s.state) return;
    s.state = state;
    queueTask(() => dispatchWithOnHandler(status, new Event('change')));
  });
}
