// The structured clone's bindings. StructuredSerializeWithTransfer and StructuredDeserializeWithTransfer are the
// engine's (clone.rs): V8's serializer writes the JavaScript values, and the transfer list is checked and moved there.
// What is the bindings' is each platform object's own steps, which the engine calls (`hostSteps`): its serialization
// steps — what a [Serializable] object is as plain data, a DataCloneError for one that is not — and its deserialization
// steps; and a [Transferable] object's checks, its transfer steps and its transfer-receiving steps, and the form it
// crosses to another isolate in.

import { createFileList, filesOf } from './file-list.js';
import { Blob, File, blobByteArray, blobFileReference, blobType, fileLastModified, fileName, fileOfReference, isBlob, isFile } from './blob.js';
import { DOMException, dataCloneError, deserializeException, refusalInWordsOf, serializeException } from './dom-exception.js';
import { geometryFromRecord, geometryRecord } from './geometry.js';
import { cryptoKeyFromRecord, cryptoKeyRecord } from './webcrypto.js';
import {
  checkImageBitmapClone, checkOffscreenCanvasTransfer, cloneImageBitmap, closeImageBitmap, detachOffscreenCanvas,
  placeholderEnd, transferredOffscreenCanvas
} from './canvas.js';
import { closePort, isMessagePort, movePort, portDetached } from './message-port.js';
import {
  abandonedStreamPorts, checkStreamTransfer, receiveStream, streamsInterfaceOf, transferStream, transferredKind,
  transferredStreamOf
} from './streams.js';
import { hasSlots, interfaceCheck } from './webidl.js';
import { dom, hostSteps, isWindowProxy, listEach, listFrom, listMap, NO_ARGUMENTS, realmHooks } from './engine.js';
import { isSecure } from './platform-globals.js';
import { isDeclaration } from './style-proxy.js';
import {
  arrayIsArray, InternalSet, objectAssign, objectToString, reflectApply, reflectGetOwnPropertyDescriptor, stringSlice
} from './intrinsics.js';
import {
  WITHIN_AGENT, ACROSS_AGENTS, FOR_STORAGE, TRANSFERABLE_OTHER, TRANSFERABLE_PORT, TRANSFERABLE_STREAM
} from './generated/engine/clone.js';

// What a serialization is for (clone.rs `Mode`): a value read back within its agent, a message to another agent (a
// worker's or another window's isolate), or StructuredSerializeForStorage.
export { WITHIN_AGENT, ACROSS_AGENTS, FOR_STORAGE };
const NO_TRANSFER = Object.freeze([]);

const IS_EVENT_TARGET    = interfaceCheck('EventTarget');
const IS_EVENT           = interfaceCheck('Event');
const IS_DOM_EXCEPTION   = interfaceCheck('DOMException');
const isImageBitmap      = interfaceCheck('ImageBitmap');
const isOffscreenCanvas  = interfaceCheck('OffscreenCanvas');
// (…an exception's stack as its own: V8's own `stack` getter's answer, or a string it holds — nothing of a page's run)
const STACK_GETTER = reflectGetOwnPropertyDescriptor(new Error(), 'stack')?.get;
function ownStack(e) {
  const own = reflectGetOwnPropertyDescriptor(e, 'stack');
  if (own === undefined) return undefined;
  const stack = own.get !== undefined && own.get === STACK_GETTER ? reflectApply(STACK_GETTER, e, NO_ARGUMENTS) : own.value;
  return typeof stack === 'string' ? stack : undefined;
}

// ── The serialization steps ──────────────────────────────────────────────────────────────────────────────────────────
// What a platform object of any realm serializes to, as plain data the engine writes in its place — a record told by its
// `__csimType`: a Blob's or a File's bytes and attributes, a FileList's files (the pair `[record, named]` of one that
// names platform objects: the engine puts each of `named` as its place among the value's platform objects, so a File the
// value holds besides, or another FileList holds, is one object read back), a DOMException's name, message and stack, a geometry object's
// numbers, an ImageData's or an ImageBitmap's pixels, a CryptoKey's slots. Undefined for an object that is no platform
// object (a page's class instance, another realm's ordinary object: the engine writes those), and a DataCloneError for
// one no structured clone takes: an EventTarget, an Event, a Range, any other the bindings made — whose state is no
// [Serializable] interface's — and a stream not being transferred, or any other object of the streams polyfill's.
hostSteps.cloneDescribe = describe;
// …and the refusal of an object V8 writes nothing of, unasked — a Proxy, a window, a function, which the engine finds
// again in the value (clone.rs `RefusalWalk`): a DataCloneError in the words Chrome and Firefox have where it is a
// platform object — a legacy platform object, a WindowProxy, a style declaration — and nothing where it is a page's own,
// whose refusal V8's words name.
// (…by its brand alone: one V8 refused may be a page's Proxy, whose traps a read of it would run — a revoked one's throw;
// a window in Chrome 158's words, its own `#<Window>` and another's `[object Window]`, where Firefox 162 names every
// window a "Proxy object" — measured 2026-12-11)
hostSteps.cloneRefused = (v) => {
  if (v === globalThis) throw dataCloneError('#<Window> could not be cloned.');
  if (isWindowProxy(v)) throw dataCloneError('[object Window] could not be cloned.');
  if (isDeclaration(v) || IS_EVENT_TARGET(v) || IS_EVENT(v) || hasSlots(v) || dom.isRange(v)) refuse(v);
};
// (…an object of interface X: "X object could not be cloned.")
function refuse(v) {
  throw dataCloneError(`${stringSlice(reflectApply(objectToString, v, NO_ARGUMENTS), 8, -1)} object could not be cloned.`);
}
// …and of each of a list's — a FileList's files the value holds nowhere else — in one call.
hostSteps.cloneDescribeAll = (list) => listMap(list, describe);
function describe(v) {
  if (isBlob(v)) {
    // (…a picked File by what names its file, unread: its clone is a File of that file, which reads — or fails to — as
    // the one cloned does; any other blob's bytes read now, a read that fails the clone's own failure)
    const picked = isFile(v) ? blobFileReference(v) : null;
    const record = { __csimType: isFile(v) ? 'File' : 'Blob', type: blobType(v), bytes: picked === null ? blobByteArray(v) : null, picked };
    return isFile(v) ? objectAssign(record, { name: fileName(v), lastModified: fileLastModified(v) }) : record;
  }
  const files = filesOf(v);
  if (files !== undefined) return [{ __csimType: 'FileList' }, listFrom(files)];
  if (IS_DOM_EXCEPTION(v)) return { __csimType: 'DOMException', ...serializeException(v), stack: ownStack(v) };
  if (hasSlots(v)) {
    const record = geometryRecord(v) ?? realmHooks.canvasSerialization.record(v) ?? cryptoKeyRecord(v);
    if (record !== undefined) return record;
  }
  if (IS_EVENT_TARGET(v) || IS_EVENT(v) || hasSlots(v) || dom.isRange(v)) refuse(v);
  // (…an object of the polyfill's by its brand, which holds the interface's name: a stream refused as one no transfer
  // listed; a reader, a writer, a controller, a queuing strategy — none [Serializable] or [Transferable] — as any other
  // platform object, where it would write a plain object of its own properties)
  const streams = streamsInterfaceOf(v);
  if (streams === 'ReadableStream' || streams === 'WritableStream' || streams === 'TransformStream') {
    throw dataCloneError(`A ${streams} could not be cloned because it was not transferred.`);
  }
  if (streams !== undefined) throw dataCloneError(`${streams} object could not be cloned.`);
  return undefined;
}
// …and the deserialization steps: the platform objects of this realm the records make, into `made` by their places, in
// `order` (undefined for the records' own) — each after those it names (a pair's `named`, their places), which it is made
// with.
hostSteps.cloneMake = function (records, order, made) {
  for (let i = 0; i < records.length; i++) {
    const place = order === undefined ? i : order[i];
    const r = records[place];
    made[place] = arrayIsArray(r) ? namingObjectOf(r[0], listMap(r[1], (named) => made[named])) : platformObjectOf(r);
  }
};
// (…one whose data names others, made of them: a FileList, the one that does)
function namingObjectOf(r, named) {
  if (r.__csimType === 'FileList') return createFileList(named);
  throw dataCloneError('An object could not be read back.');
}
function platformObjectOf(r) {
  switch (r.__csimType) {
    case 'Blob': return new Blob([r.bytes], { type: r.type });
    case 'File': return r.picked ? fileOfReference(r.picked, r.name, r.type, r.lastModified) : new File([r.bytes], r.name, { type: r.type, lastModified: r.lastModified });
    case 'DOMException': {
      const e = deserializeException(r);
      if (typeof r.stack === 'string') { try { e.stack = r.stack; } catch (_) {} }
      return e;
    }
    case 'Geometry': return geometryFromRecord(r);
    // (…whose interface is a secure context's alone: HTML StructuredDeserialize, "not exposed in targetRealm")
    case 'CryptoKey':
      if (!isSecure()) throw dataCloneError('CryptoKey object could not be read back in an insecure context.');
      return cryptoKeyFromRecord(r);
    default: return realmHooks.canvasSerialization.fromRecord(r);
  }
}

// ── The transfer steps ───────────────────────────────────────────────────────────────────────────────────────────────
// Whether `t`, a transferable of the bindings' of any realm, is one in a usable (non-detached) state — of its kind
// (clone.rs `Transferable`): a MessagePort, which a message event lists; a stream, moved onto MessagePorts; another — a
// DataCloneError otherwise (an ArrayBuffer is the engine's own): StructuredSerializeWithTransfer's checks, before the
// value is serialized and again after, a getter having moved one meanwhile.
hostSteps.transferCheck = function (t) {
  if (isMessagePort(t)) {
    if (portDetached(t)) throw dataCloneError('A detached MessagePort could not be transferred.');
    return TRANSFERABLE_PORT;
  }
  if (isImageBitmap(t)) {
    checkImageBitmapClone(t, 'transferred');
    return TRANSFERABLE_OTHER;
  }
  if (isOffscreenCanvas(t)) {
    checkOffscreenCanvasTransfer(t);
    return TRANSFERABLE_OTHER;
  }
  if (checkStreamTransfer(t)) return TRANSFERABLE_STREAM;
  throw dataCloneError('Value is not a transferable object.');
};
// …its transfer steps: the counterpart it is moved onto, the source detached — a MessagePort onto a fresh entangled one,
// its held messages and enabled state with it; an ImageBitmap's pixels into a new one, and an OffscreenCanvas's size, the
// source closed; a stream onto the ports of its cross-realm transform (streams.js `transferStream`), which locks it.
hostSteps.transferMove = function (t) {
  if (isMessagePort(t)) return movePort(t);
  if (isImageBitmap(t)) {
    const moved = cloneImageBitmap(t);
    closeImageBitmap(t);
    return moved;
  }
  if (isOffscreenCanvas(t)) {
    const moved = transferredOffscreenCanvas(t);
    detachOffscreenCanvas(t);
    return moved;
  }
  return transferStream(t);
};
// …its transfer-receiving steps: the counterpart made this realm's — moved again where another realm of the isolate
// moved it (`here` false), and a stream made of its ports, moved likewise.
hostSteps.transferReceive = function (moved, here) {
  const kind = transferredKind(moved);
  if (kind !== undefined) return receiveStream(kind, here ? moved.ports : listMap(moved.ports, movePort));
  if (here) return moved;
  if (isMessagePort(moved)) return movePort(moved);
  if (isImageBitmap(moved)) {
    const received = cloneImageBitmap(moved);
    closeImageBitmap(moved);
    return received;
  }
  const received = transferredOffscreenCanvas(moved);
  detachOffscreenCanvas(moved);
  return received;
};
// …a MessagePort a message moved that no realm will read: closed, else it held on to what its peer is sent, unread; and
// a stream's ports likewise — its moved form's, or those of a stream read back of it in a read that then failed — else
// each held the pipe at its far end, and the stream it reads, for good.
hostSteps.transferAbandon = (moved) => {
  if (isMessagePort(moved)) closePort(moved);
  else listEach(abandonedStreamPorts(moved), closePort);
};
// …and the form a counterpart crosses to another isolate in, as data — a MessagePort its channel end (message-port.js
// `portToEnd`), a stream the ends of its ports, an ImageBitmap or an OffscreenCanvas its record, pixels and all, with the end
// of the channel to the <canvas> that shows it — and
// the object of this realm a form makes.
hostSteps.transferForm = function (moved) {
  if (isMessagePort(moved)) return { port: realmHooks.portToEnd(moved) };
  const kind = transferredKind(moved);
  if (kind !== undefined) return { stream: kind, ends: listMap(moved.ports, realmHooks.portToEnd) };
  const record = realmHooks.canvasSerialization.record(moved, new InternalSet([moved]));
  return isOffscreenCanvas(moved) ? { record, placeholder: placeholderEnd(moved) } : { record };
};
hostSteps.transferFromForm = function (form) {
  if (form.port != null) return realmHooks.endToPort(form.port);
  if (form.stream != null) return transferredStreamOf(form.stream, listMap(form.ends, realmHooks.endToPort));
  return realmHooks.canvasSerialization.fromRecord(form.record, form.placeholder);
};

// ── The operations ───────────────────────────────────────────────────────────────────────────────────────────────────
// StructuredSerializeWithTransfer `value` with `transferList` (none where it is no array), for `mode`: the
// serialization's number, which any realm of the isolate reads back (`deserializeWithTransfer`) or lets go of
// (`discardSerialization`).
export const serializeWithTransfer = (value, transferList, mode = WITHIN_AGENT) => dom.structuredSerialize(value, transferList, mode);
// …StructuredDeserializeWithTransfer it in this realm: the value, and the MessagePorts it transferred — a message
// event's `ports`. A DataCloneError where it cannot be read back here, the ports it moved closed.
export function deserializeWithTransfer(serialized) {
  const read = dom.structuredDeserialize(serialized, true);
  return { data: read[0], ports: read[1] };
}
export const discardSerialization = (serialized) => dom.structuredDiscard(serialized);
// …a message read back in this realm — or, one that cannot be, whatever StructuredDeserializeWithTransfer threw (a
// WebAssembly.Module of another agent cluster, a platform object its steps could not make), `failed`: its event a
// `messageerror` with no data and no ports (HTML "message port post message steps", "window post message steps").
export const FAILED_READ = Object.freeze({ data: null, ports: Object.freeze([]), failed: true });
export function readMessage(serialized) {
  try {
    return deserializeWithTransfer(serialized);
  } catch (_) {
    return FAILED_READ;
  }
}
realmHooks.readMessage = readMessage;

// WindowOrWorkerGlobalScope's `structuredClone` (window.js, which converted `options`; a worker's scope).
export const structuredClone = (v, options) =>
  dom.structuredDeserialize(dom.structuredSerialize(v, options && options.transfer, WITHIN_AGENT), false);
realmHooks.structuredClone = structuredClone;
// …as an operation the bindings expose clones: a DataCloneError in its words (`Failed to execute 'structuredClone' on
// 'Window': ` and then V8's or the bindings' message, Chrome's).
export const cloneFor = (prefix, value, options) => inWordsOf(prefix, () => structuredClone(value, options));
function inWordsOf(prefix, clone) {
  try {
    return clone();
  } catch (e) {
    throw refusalInWordsOf(e, prefix);
  }
}
// StructuredSerializeForStorage `value` (HTML): a serialization kept past the realm that made it — a session history
// entry's classic history API state, a document's persisted form state — as the bytes the host keeps; a DataCloneError in
// `prefix`'s words. …and StructuredDeserialize of such bytes, in this realm.
export const serializeForStorage = (value, prefix = '') =>
  dom.structuredBytes(inWordsOf(prefix, () => dom.structuredSerialize(value, NO_TRANSFER, FOR_STORAGE)));
export const deserializeFromStorage = (bytes) => dom.structuredDeserialize(dom.structuredFromBytes(bytes), false);
// …and both in this realm, a value as storage would keep it (IndexedDB "clone a value"), a DataCloneError in `prefix`'s
// words.
export const cloneForStorage = (value, prefix = '') =>
  dom.structuredDeserialize(inWordsOf(prefix, () => dom.structuredSerialize(value, NO_TRANSFER, FOR_STORAGE)), false);
