// WHATWG Streams. The stream classes themselves are pure JS over promises +
// microtask queuing (which our event loop models), so they're a polyfill, not an
// unmodeled subsystem — backed by web-streams-polyfill in the vendor bundle
// (`__csimVendor.streams`, taken here as the snapshot is made, and gone from the
// global then). We expose the standard globals and layer the encoding
// transform streams (TextDecoderStream / TextEncoderStream) over TransformStream
// + the Encoding Standard's codecs (encoding.js).
import { signalAborted, signalOf, signalReason } from './abort.js';
import { decodeWith, fillDecoder } from './encoding.js';
import { addAbortAlgorithm, removeAbortAlgorithm } from './events.js';
import { ERROR_PROTOTYPES, ownError } from './own-realm.js';
import { dataCloneError, retiredCallbackError } from './dom-exception.js';
import { closePort, newEntangledPorts, postPlatformMessage, receiveOn } from './message-port.js';
import { defineCompressionStream, defineDecompressionStream, defineTextDecoderStream, defineTextEncoderStream } from './generated/bindings.js';
import { INVALID, TRAILING, TRUNCATED } from './generated/engine/compression_streams.js';
import {
  IntrinsicPromise,
  Stamp,
  callbackRetired,
  exposeInterface,
  promiseResolvedWith,
  promiseThen,
  registerInterface,
  slotsOf,
  toAllowSharedBufferSource,
  toBufferSource,
  toDOMString
} from './webidl.js';
import { dom, hooksOf, hostNamespace, NO_ARGUMENTS, realmHooks } from './engine.js';
import {
  InternalWeakMap,
  objectDefineProperty,
  objectFreeze,
  objectGetOwnPropertyDescriptor,
  objectGetOwnPropertyDescriptors,
  objectGetPrototypeOf,
  objectHasOwn,
  objectSetPrototypeOf,
  reflectApply,
  reflectConstruct,
  reflectDeleteProperty,
  reflectOwnKeys,
  stringToLowerCase,
  unwatchCollection,
  watchCollection
} from './intrinsics.js';

const V = globalThis.__csimVendor && globalThis.__csimVendor.streams;
const brandOf = globalThis.__csimVendor && globalThis.__csimVendor.brandOf;
delete globalThis.__csimVendor;
// (…the hooks of the realm `o` is of, where that is another realm of the isolate, and undefined where it is this one —
// this realm's number asked once, as the realm first runs one, not as the snapshot is made)
let realmId = null;
function otherRealmHooks(o) {
  const id = hostNamespace.contextOf(o);
  realmId ??= hostNamespace.contextOf(globalThis);
  if (id == null || id === realmId) return undefined;
  return hooksOf(hostNamespace.contextGlobal(id));
}
// The members of a stream or a reader that make something of it — a reader, a writer, a tee's branches, an iterator, a read's
// promise and its result — run as its own realm's do, whichever realm's prototype a script took them from (Web IDL: made in
// the relevant realm of their `this`; WPT streams/readable-streams/global.html, encoding/streams/realms.window.js; Chrome 159
// and Firefox 162): the polyfill's member of that realm, whose brand check and slots any realm's object passes
// (vendor/src/platform.js). What it throws is the caller's realm's (`ownError`) — and one that is `spent`, a stream locked or a
// reader released, is refused here, a rejected promise its caller's realm's too (both engines).
const OWN_MEMBERS = realmHooks.streamMembers = { __proto__: null };
realmHooks.streamErrors = ERROR_PROTOTYPES;
function runInOwnRealm(iface, name, spent) {
  const proto = V[iface].prototype, member = objectGetOwnPropertyDescriptor(proto, name);
  const steps = member.value, key = `${iface}.${name}`;
  OWN_MEMBERS[key] = steps;
  member.value = {
    [name]() {
      const hooks = streamsInterfaceOf(this) !== iface || spent(this) ? undefined : otherRealmHooks(this);
      if (hooks === undefined) return reflectApply(steps, this, arguments);
      try {
        return reflectApply(hooks.streamMembers[key], this, arguments);
      } catch (e) {
        throw ownError(e, hooks.streamErrors);
      }
    }
  }[name];
  objectDefineProperty(member.value, 'length', { __proto__: null, value: steps.length, configurable: true });
  objectDefineProperty(proto, name, member);
  return member.value;
}
// (…a stream the polyfill made — told by its brand, as the polyfill's own brand check tells it (vendor/src/platform.js) —
// of ANY realm's polyfill: a platform object of another realm is one still, as a top window's stream a frame's fetch()
// uploads — not by a global a page may replace: a BodyInit's, a beacon's data, a value cloned)
export const streamsInterfaceOf = (o) => (o !== null && typeof o === 'object' ? brandOf(o) : undefined);
// (…and, as the polyfill's own brand check asks, one holding its controller still: the polyfill's slots are a page's to
// delete, and a stream that lost one is none of its methods')
export const isReadableStream = (o) => streamsInterfaceOf(o) === 'ReadableStream' && objectHasOwn(o, '_readableStreamController');
registerInterface('ReadableStream', isReadableStream);
// …whether such a stream is a byte stream (its controller a ReadableByteStreamController).
export const isReadableByteStream = (stream) => streamsInterfaceOf(stream._readableStreamController) === 'ReadableByteStreamController';

// The classes the driver's own code makes streams of — the polyfill's, not the globals a page may replace.
export const ReadableStream = V ? V.ReadableStream : undefined;
// …and the dictionary of no members it hands one where a queuing strategy's defaults will do, and a page's stream for one
// omitted (`CONSTRUCTED_OF` below): of no prototype. The polyfill reads an omitted one as `{}`, through Object.prototype,
// where a page's `highWaterMark` or `size` would be read (Web IDL reads none of an undefined dictionary's members) — as
// it reads an underlying source, which is of no prototype either.
export const NO_MEMBERS = objectFreeze({ __proto__: null });
// …and the members of a ReadableStream's the bindings read of one, a page's or theirs: the polyfill's, taken as it loads —
// its prototype is the global interface's, whose members a page may replace.
const STREAM_LOCKED = ReadableStream && objectGetOwnPropertyDescriptor(ReadableStream.prototype, 'locked').get;
const STREAM_CANCEL = ReadableStream?.prototype.cancel;
export const streamLocked = (stream) => reflectApply(STREAM_LOCKED, stream, NO_ARGUMENTS);
export const streamCancel = (stream, reason) => reflectApply(STREAM_CANCEL, stream, [reason]);
// A chunk read of a default reader's stream by a read request of the bindings' (Streams "ReadableStreamDefaultReaderRead"):
// `_chunkSteps(chunk)`, `_closeSteps()` or `_errorSteps(reason)` of it run, at once where the chunk is queued.
export const streamRead = V ? V.readerRead : undefined;
// The abort of a fetch's body stream the bindings feed — a service worker's answer streaming in (sw-client.js) — beyond
// its public `cancel()`, which a stream a page's reader locked refuses: run as the fetch is aborted (fetch.js), by the
// stream, no member of it a page could see or call.
export const streamAborts = new InternalWeakMap();
const TransformStream = V ? V.TransformStream : undefined;
export const WritableStream = V ? V.WritableStream : undefined;
// …and a WritableStream and a TransformStream of any realm's polyfill, told as a ReadableStream is; a TransformStream's
// two sides its own slots'.
export const isWritableStream = (o) => streamsInterfaceOf(o) === 'WritableStream' && objectHasOwn(o, '_writableStreamController');
export const isTransformStream = (o) => streamsInterfaceOf(o) === 'TransformStream' && objectHasOwn(o, '_transformStreamController');
const STREAM_PIPE_TO = ReadableStream?.prototype.pipeTo;
const CONTROLLER_ENQUEUE = V?.ReadableStreamDefaultController.prototype.enqueue;
const CONTROLLER_CLOSE = V?.ReadableStreamDefaultController.prototype.close;
const CONTROLLER_ERROR = V?.ReadableStreamDefaultController.prototype.error;
const TRANSFORM_CONTROLLER_ENQUEUE = V?.TransformStreamDefaultController.prototype.enqueue;
const WRITABLE_CONTROLLER_ERROR = V?.WritableStreamDefaultController.prototype.error;
export const writableError = (controller, reason) => reflectApply(WRITABLE_CONTROLLER_ERROR, controller, [reason]);

// The Encoding Standard's transform streams (§8.3, §8.4), generated from their IDL: a TransformStream of this realm's
// polyfill in their slots (`newTransform`), its readable and writable sides theirs (GenericTransformStream).
//
// TextDecoderStream decodes as TextDecoder does — its slots a decoder's (`fillDecoder`), one native decoder open across
// its chunks and flushed as the stream closes — each chunk converted to an AllowSharedBufferSource (a TypeError, which
// errors the stream, for anything else: undefined too), and only text that is there enqueued.
const decoderStreamOf = (o) => slotsOf(o, 'TextDecoderStream');
export const TextDecoderStream = defineTextDecoderStream({
  construct(s, label, options) {
    fillDecoder(s, 'TextDecoderStream', label, options);
    s.transform = newTransform(
      (chunk, controller) => {
        const input = toAllowSharedBufferSource(chunk, "Failed to execute 'transform' on 'TextDecoderStream': ");
        enqueueNonEmpty(controller, decodeWith(s, input, true));
      },
      (controller) => enqueueNonEmpty(controller, decodeWith(s, undefined, false))
    );
  },
  get_encoding: (stream) => stringToLowerCase(decoderStreamOf(stream).name),
  get_readable: (stream) => decoderStreamOf(stream).transform.readable,
  get_writable: (stream) => decoderStreamOf(stream).transform.writable
});

// TextEncoderStream encodes each chunk, converted to a DOMString, as UTF-8 — the engine's (text_codec.rs
// `utf8EncodeChunk`), handed the "leading surrogate" the last one ended with, which it keeps — and a lead still held as
// the stream closes U+FFFD.
const encoderStreamOf = (o) => slotsOf(o, 'TextEncoderStream');
export const TextEncoderStream = defineTextEncoderStream({
  construct(s) {
    s.leadingSurrogate = 0;
    s.transform = null;
    const encode = (controller, chunk, last) => {
      const encoded = dom.utf8EncodeChunk(chunk, s.leadingSurrogate, last);
      s.leadingSurrogate = encoded[1];
      enqueueNonEmpty(controller, encoded[0]);
    };
    s.transform = newTransform(
      (chunk, controller) => {
        encode(controller, toDOMString(chunk, false, "Failed to execute 'transform' on 'TextEncoderStream': "), false);
      },
      (controller) => encode(controller, '', true)
    );
  },
  get_encoding: () => 'utf-8',
  get_readable: (stream) => encoderStreamOf(stream).transform.readable,
  get_writable: (stream) => encoderStreamOf(stream).transform.writable
});

// The Compression Standard's transform streams, generated from their IDL: each chunk a BufferSource (a TypeError, which
// errors the stream, for anything else: a shared buffer too), compressed or decompressed by a native context kept open
// across them (compression_streams.rs) and finished as the stream closes — what comes out of each enqueued as it does,
// then the TypeError the input is, where it is one.
const openCompressions = new FinalizationRegistry((id) => { if (dom) dom.compressionClose(id); });
const COMPRESSION_ERRORS = {
  __proto__: null,
  [INVALID]:   'The compressed data was not valid.',
  [TRAILING]:  'Junk found after end of compressed data.',
  [TRUNCATED]: 'Compressed input was truncated.'
};
const compressionStream = (iface, define, decompress) => {
  const streamOf = (o) => slotsOf(o, iface);
  return define({
    construct(s, format) {
      const context = dom.compressionOpen(format, decompress);
      if (context === 0) throw new TypeError(`Failed to construct '${iface}': Unsupported compression format: '${format}'`);
      watchCollection(openCompressions, s.owner, context);
      const push = (controller, input, last) => {
        const answer = dom.compressionPush(context, input, last), pieces = answer[0], error = answer[1];
        if (last || error !== 0) unwatchCollection(openCompressions, s.owner);
        for (let i = 0; i < pieces.length; i++) enqueue(controller, pieces[i]);
        if (error !== 0) throw new TypeError(COMPRESSION_ERRORS[error]);
      };
      s.transform = newTransform(
        (chunk, controller) => push(controller, toBufferSource(chunk, `Failed to execute 'transform' on '${iface}': `), false),
        (controller) => push(controller, undefined, true)
      );
    },
    get_readable: (stream) => streamOf(stream).transform.readable,
    get_writable: (stream) => streamOf(stream).transform.writable
  });
};
export const CompressionStream = compressionStream('CompressionStream', defineCompressionStream, false);
export const DecompressionStream = compressionStream('DecompressionStream', defineDecompressionStream, true);

// "Set up" a TransformStream with these algorithms (Streams §6.4.3): its transformer and its two queuing strategies
// objects of the platform's own — null-prototyped, so a page's `Object.prototype.start` or `.highWaterMark` is none of
// theirs — the writable side's high-water mark 1, the readable side's 0.
function newTransform(transform, flush) {
  return new TransformStream(
    { __proto__: null, transform, flush },
    { __proto__: null, highWaterMark: 1 },
    { __proto__: null, highWaterMark: 0 }
  );
}

function enqueue(controller, chunk) {
  reflectApply(TRANSFORM_CONTROLLER_ENQUEUE, controller, [chunk]);
}
function enqueueNonEmpty(controller, chunk) {
  if (chunk.length) enqueue(controller, chunk);
}

// ── Transferable streams (Streams §8.2) ──────────────────────────────────────────────────────────────────────────────
// A stream is transferred as a cross-realm transform: an identity transform whose writable side is in one realm and whose
// readable side in another, the two talking over a pair of entangled MessagePorts of the platform's own — chunks,
// `pull`s, the close and an error each a message `{ type, value }` of no prototype, structured-cloned as any port's
// message is, so it crosses to a worker's isolate as it does to another realm of this one. A ReadableStream is piped
// into a cross-realm writable here and read back as a cross-realm readable there; a WritableStream is fed by a
// cross-realm readable piped into it, written to as a cross-realm writable; a TransformStream is its two sides, each
// transferred so.
//
// PackAndPostMessage: the message posted through `port` — a serialization that throws, throws.
function packAndPost(port, type, value) {
  postPlatformMessage(port, { __proto__: null, type, value });
}
// CrossRealmTransformSendError: the error posted, whatever posting it throws discarded — the stream is errored already.
function sendError(port, error) {
  try {
    packAndPost(port, 'error', error);
  } catch (_) {
    // (…nothing more to tell)
  }
}
// PackAndPostMessageHandlingError: a message that cannot be posted posts that error in its place, and throws it.
function packAndPostHandlingError(port, type, value) {
  try {
    packAndPost(port, type, value);
  } catch (e) {
    sendError(port, e);
    throw e;
  }
}
// (…a message's `type` and `value`, which the far side's platform wrote as its own properties — read back an object of
// this realm's Object.prototype, which they shadow — and
// the DataCloneError of a message that could not be read back here, which errors both sides)
const portMessageError = () => dataCloneError('A message of a transferred stream could not be read back.');

// SetUpCrossRealmTransformReadable: a ReadableStream of this realm reading what `port`'s far side sends — high-water
// mark 0, each chunk counting 1, a `pull` posted as it is pulled, its cancellation an `error` posted, `port` disentangled.
function crossRealmReadable(port) {
  let controller = null;
  receiveOn(port, (data, failed) => {
    if (failed) {
      const error = portMessageError();
      sendError(port, error);
      reflectApply(CONTROLLER_ERROR, controller, [error]);
      closePort(port);
      return;
    }
    const type = data.type;
    if (type === 'chunk') {
      reflectApply(CONTROLLER_ENQUEUE, controller, [data.value]);
    } else if (type === 'close') {
      reflectApply(CONTROLLER_CLOSE, controller, NO_ARGUMENTS);
      closePort(port);
    } else if (type === 'error') {
      reflectApply(CONTROLLER_ERROR, controller, [data.value]);
      closePort(port);
    }
  });
  return new ReadableStream({
    __proto__: null,
    start(c) { controller = c; },
    pull() { packAndPost(port, 'pull', undefined); },
    cancel(reason) {
      try {
        packAndPostHandlingError(port, 'error', reason);
      } finally {
        closePort(port);
      }
    }
  }, CROSS_REALM_READABLE_STRATEGY);
}
const CROSS_REALM_READABLE_STRATEGY = objectFreeze({ __proto__: null, highWaterMark: 0 });

// SetUpCrossRealmTransformWritable: a WritableStream of this realm whose chunks go to `port`'s far side — high-water mark
// 1, each chunk counting 1, each written once the far side has pulled for the one before (`backpressure`, resolved by
// its `pull` or its error), its close a `close` posted and its abort an `error`, `port` disentangled.
function crossRealmWritable(port) {
  let controller = null;
  let backpressure = newBackpressure();
  const relieve = () => {
    if (backpressure === undefined) return;
    backpressure.resolve(undefined);
    backpressure = undefined;
  };
  receiveOn(port, (data, failed) => {
    if (failed) {
      const error = portMessageError();
      sendError(port, error);
      reflectApply(WRITABLE_CONTROLLER_ERROR, controller, [error]);
      closePort(port);
      return;
    }
    const type = data.type;
    if (type === 'pull') {
      relieve();
    } else if (type === 'error') {
      reflectApply(WRITABLE_CONTROLLER_ERROR, controller, [data.value]);
      relieve();
    }
  });
  return new WritableStream({
    __proto__: null,
    start(c) { controller = c; },
    write(chunk) {
      const waited = backpressure === undefined ? promiseResolvedWith(undefined) : backpressure.promise;
      return promiseThen(waited, () => {
        backpressure = newBackpressure();
        try {
          packAndPostHandlingError(port, 'chunk', chunk);
        } catch (e) {
          closePort(port);
          throw e;
        }
      });
    },
    close() {
      packAndPost(port, 'close', undefined);
      closePort(port);
    },
    abort(reason) {
      try {
        packAndPostHandlingError(port, 'error', reason);
      } finally {
        closePort(port);
      }
    }
  }, CROSS_REALM_WRITABLE_STRATEGY);
}
const CROSS_REALM_WRITABLE_STRATEGY = objectFreeze({ __proto__: null, highWaterMark: 1 });
function newBackpressure() {
  let resolve = null;
  const promise = new IntrinsicPromise((r) => { resolve = r; });
  return { promise, resolve };
}

// The transfer steps' check of a stream (`checkStreamTransfer`, a DataCloneError where it is locked — either side of a
// TransformStream), whether `o` is one at all (false where not), and its transfer steps (`transferStream`): the port
// each side's far end is to be made of, `port2` of a channel whose `port1` stays here — moved onto a port of the reading
// realm, or onto a channel end crossing to another isolate, as any transferred port is (structured-clone.js) — and the
// readable or writable the value read back is made of there (`receiveStream`).
// (…locked as IsReadableStreamLocked and IsWritableStreamLocked tell, by the stream's slots: of any realm's polyfill)
export function checkStreamTransfer(o) {
  if (isReadableStream(o)) {
    if (o._reader !== undefined) throw dataCloneError('A locked ReadableStream could not be transferred.');
    return true;
  }
  if (isWritableStream(o)) {
    if (o._writer !== undefined) throw dataCloneError('A locked WritableStream could not be transferred.');
    return true;
  }
  if (isTransformStream(o)) {
    if (o._readable._reader !== undefined) throw dataCloneError('A TransformStream whose readable is locked could not be transferred.');
    if (o._writable._writer !== undefined) throw dataCloneError('A TransformStream whose writable is locked could not be transferred.');
    return true;
  }
  return false;
}
// (…a ReadableStream piped into a cross-realm writable on a new channel's `port1`; a WritableStream fed by a cross-realm
// readable on it; the pipe's promise handled — ReadableStreamPipeTo(…, false, false, false), its options a dictionary of
// no members, not a `{}` of the polyfill's whose members Object.prototype would answer)
function readableSide(stream) {
  const ports = newEntangledPorts();
  promiseThen(reflectApply(STREAM_PIPE_TO, stream, [crossRealmWritable(ports[0]), NO_MEMBERS]), undefined, ignore);
  return ports[1];
}
function writableSide(stream) {
  const ports = newEntangledPorts();
  promiseThen(reflectApply(STREAM_PIPE_TO, crossRealmReadable(ports[0]), [stream, NO_MEMBERS]), undefined, ignore);
  return ports[1];
}
const ignore = () => {};
// …the moved form of a stream: its kind and its far ends' ports — a TransformStream's readable side's, then its writable
// side's — told by a private field every realm of the isolate shares, the snapshot's, which no page can give an object.
export const READABLE = 0, WRITABLE = 1, TRANSFORM = 2;
class TransferredStream extends Stamp {
  #kind;
  constructor(o, kind) {
    super(o);
    this.#kind = kind;
  }
  static kindOf(o) { return #kind in o ? o.#kind : undefined; }
}
export const transferredKind = (o) => TransferredStream.kindOf(o);
// (…by this realm's steps, its cross-realm transform's `port1` this realm's, as Streams makes it the transferring realm's,
// whatever realm the stream is of — a frame's, or a removed frame's, its chunks piped on as Streams and Chrome 159 pipe
// them (Firefox 162 settles no read of it): its pipe takes any realm's stream, whose slots are a brand every realm's
// polyfill reads, vendor/src/platform.js)
export function transferStream(stream) {
  if (isReadableStream(stream)) return new TransferredStream({ __proto__: null, ports: [readableSide(stream)] }, READABLE);
  if (isWritableStream(stream)) return new TransferredStream({ __proto__: null, ports: [writableSide(stream)] }, WRITABLE);
  const ports = [readableSide(stream._readable), writableSide(stream._writable)];
  return new TransferredStream({ __proto__: null, ports }, TRANSFORM);
}
// …the moved form again, of `ports` — the far ends moved on (to another realm, or made of the channel ends that crossed).
export const transferredStreamOf = (kind, ports) => new TransferredStream({ __proto__: null, ports }, kind);
// …and the stream read back of it, in this realm, its ports this realm's: a ReadableStream's a cross-realm readable, a
// WritableStream's a cross-realm writable; a TransformStream's a TransformStream whose sides are those two (Streams: its
// [[readable]] and [[writable]] set, its other slots unused) — the polyfill's own, made with an identity transform no one
// reaches, its sides put in that transform's place.
export function receiveStream(kind, ports) {
  const received = receivedStream(kind, ports);
  RECEIVED_PORTS.set(received, ports);
  return received;
}
function receivedStream(kind, ports) {
  if (kind === READABLE) return crossRealmReadable(ports[0]);
  if (kind === WRITABLE) return crossRealmWritable(ports[0]);
  const transform = new TransformStream(NO_MEMBERS, NO_MEMBERS, NO_MEMBERS);
  transform._readable = crossRealmReadable(ports[0]);
  transform._writable = crossRealmWritable(ports[1]);
  return transform;
}
// …and the ports a transfer no realm reads back let go of (structured-clone.js `transferAbandon`): its moved form's, or
// those of a stream read back of it in a read that failed after — that stream's own, kept with it as it is made.
const RECEIVED_PORTS = new InternalWeakMap();
export function abandonedStreamPorts(moved) {
  if (transferredKind(moved) !== undefined) return moved.ports;
  return RECEIVED_PORTS.get(moved) ?? NO_ARGUMENTS;
}

// A pipe's signal (Streams "ReadableStreamPipeTo": "add the following abort steps to signal") as the polyfill follows it:
// it asks the signal's `aborted` and `reason` and listens for its `abort` event, where the spec's pipe adds an abort
// algorithm — run as the signal aborts, before its event, by no listener a page could see on EventTarget.prototype, nor
// one skipped as a callback of a realm whose document is no longer fully active (webidl.js `callbackRetired`): a removed
// frame's pipe is aborted all the same. So its `pipeTo` and `pipeThrough` are handed their options as a dictionary over
// the page's, each member read as the polyfill reads it, once, in its order — the signal as one that answers from the
// AbortSignal's internal slots and takes the polyfill's listener as an abort algorithm of it. What is no AbortSignal is
// handed as nothing that looks like one, which the polyfill refuses (a TypeError) — not a plain object of an `aborted`,
// whose pipe it would follow and never abort.
const NOT_A_SIGNAL = objectFreeze({ __proto__: null });
function pipeSignal(signal) {
  if (signal === undefined) return undefined;
  if (signalOf(signal) === undefined) return NOT_A_SIGNAL;
  return {
    __proto__: null,
    get aborted() { return signalAborted(signal); },
    get reason() { return signalReason(signal); },
    addEventListener(_type, algorithm) { addAbortAlgorithm(signal, algorithm); },
    removeEventListener(_type, algorithm) { removeAbortAlgorithm(signal, algorithm); }
  };
}
function pipeOptions(options) {
  if (options === null || (typeof options !== 'object' && typeof options !== 'function')) return options;
  return {
    __proto__: null,
    get preventAbort() { return options.preventAbort; },
    get preventCancel() { return options.preventCancel; },
    get preventClose() { return options.preventClose; },
    get signal() { return pipeSignal(options.signal); }
  };
}

// The dictionaries a page's stream is constructed of — its underlying source, sink or transformer and its queuing
// strategies — as the polyfill is handed them: a dictionary over the page's, each member read as the polyfill reads it,
// once, in its order (Web IDL's: the strategies as the arguments are converted, then the underlying object's members in
// lexicographic order), and each callback member — `start`, `pull`, `cancel`, `write`, `close`, `abort`, `transform`,
// `flush`, a strategy's `size` — handed as one that asks, each time it is invoked, whether its realm's document is still
// fully active (webidl.js `callbackRetired`): one of a removed or navigated frame's is not called but refused
// (`retiredCallbackError`), which the polyfill makes what a throw of the callback's would be — `start` the constructor's
// exception, `size` the enqueue's, the rest a rejection that errors the stream, as Web IDL makes a callback's throw for a
// promise-returning one. Firefox 162 refuses every one it calls, a NotSupportedError, and Chrome 159 all but `start`, an
// `Error` (measured 2026-12-22; neither calls a transformer's `cancel` at all). The callback is called with the page's
// object as its `this` and the arguments the polyfill passes; what is no function is handed as it is, for the polyfill's
// own TypeError. An omitted dictionary — the underlying object or a strategy — is one of no members: the polyfill would
// read a `{}` of its own, through Object.prototype, where a page may have put a `pull` or a `highWaterMark` (Chrome reads
// them there, Firefox not).
const isObject = (o) => o !== null && (typeof o === 'object' || typeof o === 'function');
function refusable(callback, self, arity) {
  if (typeof callback !== 'function') return callback;
  switch (arity) {
    case 0: return () => (callbackRetired(callback) ? refuse() : reflectApply(callback, self, NO_ARGUMENTS));
    case 1: return (a) => (callbackRetired(callback) ? refuse() : reflectApply(callback, self, [a]));
    default: return (a, b) => (callbackRetired(callback) ? refuse() : reflectApply(callback, self, [a, b]));
  }
}
function refuse() {
  throw retiredCallbackError();
}
// (…the underlying object an `object` argument, converted ahead of the strategies as the first: what is no object — null
// too — a TypeError, of a TransformStream as of the others, before any strategy's member is read)
function requireObject(o) {
  if (!isObject(o)) throw new TypeError('First parameter is not an object.');
}
function underlyingSource(o) {
  if (o === undefined) return NO_MEMBERS;
  requireObject(o);
  return {
    __proto__: null,
    get autoAllocateChunkSize() { return o.autoAllocateChunkSize; },
    get cancel() { return refusable(o.cancel, o, 1); },
    get pull() { return refusable(o.pull, o, 1); },
    get start() { return refusable(o.start, o, 1); },
    get type() { return o.type; }
  };
}
function underlyingSink(o) {
  if (o === undefined) return NO_MEMBERS;
  requireObject(o);
  return {
    __proto__: null,
    get abort() { return refusable(o.abort, o, 1); },
    get close() { return refusable(o.close, o, 0); },
    get start() { return refusable(o.start, o, 1); },
    get type() { return o.type; },
    get write() { return refusable(o.write, o, 2); }
  };
}
function transformer(o) {
  if (o === undefined) return NO_MEMBERS;
  requireObject(o);
  return {
    __proto__: null,
    get cancel() { return refusable(o.cancel, o, 1); },
    get flush() { return refusable(o.flush, o, 1); },
    get readableType() { return o.readableType; },
    get start() { return refusable(o.start, o, 1); },
    get transform() { return refusable(o.transform, o, 2); },
    get writableType() { return o.writableType; }
  };
}
function strategy(o) {
  if (o === undefined || o === null) return NO_MEMBERS;
  if (!isObject(o)) return o;
  return {
    __proto__: null,
    get highWaterMark() { return o.highWaterMark; },
    get size() { return refusable(o.size, undefined, 1); }
  };
}
// …the interface objects the page sees: each a constructor of its own, in place of the polyfill's class, that hands the
// class those dictionaries — its NewTarget the page's (a subclass's prototype), only `new` calling it — with the class's
// `prototype`, `length`, statics (`ReadableStream.from`) and [[Prototype]], and its prototype's `constructor` it; a
// platform function, as the snapshot made it (`Function.prototype.toString`: `function ReadableStream() { [native
// code] }`). The driver's own streams are made by the class itself, their callbacks its own steps.
// (…the arguments taken as parameters, not a rest array, whose missing index would be read off Array.prototype)
const CONSTRUCTED_OF = {
  ReadableStream: (source, strategyOf) => [underlyingSource(source), strategy(strategyOf)],
  WritableStream: (sink, strategyOf) => [underlyingSink(sink), strategy(strategyOf)],
  TransformStream: (transformerOf, writable, readable) => [transformer(transformerOf), strategy(writable), strategy(readable)]
};
function interfaceObject(name) {
  const constructedOf = CONSTRUCTED_OF[name];
  const target = V[name];
  if (constructedOf === undefined) return target;
  const F = {
    [name]: function (first, second, third) {
      if (new.target === undefined) {
        throw new TypeError(`Failed to construct '${name}': Please use the 'new' operator, this DOM object constructor cannot be called as a function.`);
      }
      return reflectConstruct(target, constructedOf(first, second, third), new.target);
    }
  }[name];
  const statics = objectGetOwnPropertyDescriptors(target);
  const keys = reflectOwnKeys(statics);
  for (let i = 0; i < keys.length; i++) objectDefineProperty(F, keys[i], statics[keys[i]]);
  objectSetPrototypeOf(F, objectGetPrototypeOf(target));
  objectDefineProperty(target.prototype, 'constructor', { __proto__: null, value: F, writable: true, enumerable: false, configurable: true });
  return F;
}

// A ReadableStream's asynchronous iterator prototype object (Web IDL §3.7.10.2, as Chrome 159 and Firefox 162 have it):
// its [[Prototype]] %AsyncIteratorPrototype%, whose @@asyncIterator it inherits, and its class string "ReadableStream
// AsyncIterator" — the polyfill's an object of Object.prototype with an @@asyncIterator of its own. Reached as the
// polyfill gives it, through an iterator of a stream made for it as the snapshot is made, which nothing keeps.
function fixAsyncIteratorPrototype() {
  const proto = objectGetPrototypeOf(reflectApply(V.ReadableStream.prototype.values, new V.ReadableStream(), NO_ARGUMENTS));
  objectSetPrototypeOf(proto, objectGetPrototypeOf(objectGetPrototypeOf(async function* () {}).prototype));
  reflectDeleteProperty(proto, Symbol.asyncIterator);
  objectDefineProperty(proto, Symbol.toStringTag, { __proto__: null, value: 'ReadableStream AsyncIterator', writable: false, enumerable: false, configurable: true });
}

if (V) {
  fixAsyncIteratorPrototype();
  for (const name of ['pipeTo', 'pipeThrough']) {
    const member = objectGetOwnPropertyDescriptor(V.ReadableStream.prototype, name);
    const steps = member.value;
    member.value = { [name](destination, options = undefined) { return reflectApply(steps, this, [destination, pipeOptions(options)]); } }[name];
    objectDefineProperty(V.ReadableStream.prototype, name, member);
  }
  const readerOf = (stream) => stream._reader !== undefined, writerOf = (stream) => stream._writer !== undefined;
  const released = (reader) => reader._ownerReadableStream === undefined;
  runInOwnRealm('ReadableStream', 'getReader', readerOf);
  runInOwnRealm('ReadableStream', 'tee', readerOf);
  const values = runInOwnRealm('ReadableStream', 'values', readerOf);
  const iterator = objectGetOwnPropertyDescriptor(V.ReadableStream.prototype, Symbol.asyncIterator);
  iterator.value = values;
  objectDefineProperty(V.ReadableStream.prototype, Symbol.asyncIterator, iterator);
  runInOwnRealm('WritableStream', 'getWriter', writerOf);
  runInOwnRealm('ReadableStreamDefaultReader', 'read', released);
  runInOwnRealm('ReadableStreamBYOBReader', 'read', released);
  for (const name of [
    'ReadableStream', 'WritableStream', 'TransformStream',
    'ByteLengthQueuingStrategy', 'CountQueuingStrategy',
    'ReadableStreamDefaultReader', 'ReadableStreamBYOBReader',
    'ReadableStreamDefaultController', 'ReadableByteStreamController',
    'ReadableStreamBYOBRequest', 'WritableStreamDefaultWriter',
    'WritableStreamDefaultController', 'TransformStreamDefaultController'
  ]) {
    if (V[name] && !globalThis[name]) exposeInterface(name, interfaceObject(name));
  }
}
