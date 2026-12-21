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
import { defineTextDecoderStream, defineTextEncoderStream } from './generated/bindings.js';
import { registerInterface, slotsOf, toAllowSharedBufferSource, toDOMString, exposeInterface } from './webidl.js';
import { dom, NO_ARGUMENTS } from './engine.js';
import {
  InternalWeakMap,
  objectDefineProperty,
  objectFreeze,
  objectGetOwnPropertyDescriptor,
  objectHasOwn,
  reflectApply,
  stringToLowerCase
} from './intrinsics.js';

const V = globalThis.__csimVendor && globalThis.__csimVendor.streams;
delete globalThis.__csimVendor;
// (…a stream the polyfill made — told by its internal slot, as the polyfill's own brand check does, and that slot's
// controller's back-reference to it (no plain object that names the slot), but of ANY realm's polyfill: a platform
// object of another realm is one still, as a top window's stream a frame's fetch() uploads — not by a global a page
// may replace: a BodyInit's, a beacon's data, a value cloned)
export function isReadableStream(o) {
  if (o === null || typeof o !== 'object' || !objectHasOwn(o, '_readableStreamController')) return false;
  const c = o._readableStreamController;
  return c !== null && typeof c === 'object' && (c._controlledReadableStream === o || c._controlledReadableByteStream === o);
}
registerInterface('ReadableStream', isReadableStream);
// …whether such a stream is a byte stream (its controller a ReadableByteStreamController).
export const isReadableByteStream = (stream) => stream._readableStreamController._controlledReadableByteStream === stream;

// The classes the driver's own code makes streams of — the polyfill's, not the globals a page may replace.
export const ReadableStream = V ? V.ReadableStream : undefined;
// …and the queuing strategy it hands one where the default will do: a dictionary of no prototype. The polyfill reads an
// omitted one as `{}`, through Object.prototype, where a page's `highWaterMark` or `size` would be read (Web IDL reads
// none of an undefined dictionary's members) — as it reads an underlying source, which is of no prototype either.
export const DEFAULT_STRATEGY = objectFreeze({ __proto__: null });
// …and the members of a ReadableStream's the bindings read of one, a page's or theirs: the polyfill's, taken as it loads —
// its prototype is the global interface's, whose members a page may replace.
const STREAM_LOCKED = ReadableStream && objectGetOwnPropertyDescriptor(ReadableStream.prototype, 'locked').get;
const STREAM_GET_READER = ReadableStream?.prototype.getReader;
const STREAM_CANCEL = ReadableStream?.prototype.cancel;
export const streamLocked = (stream) => reflectApply(STREAM_LOCKED, stream, NO_ARGUMENTS);
export const streamReader = (stream) => reflectApply(STREAM_GET_READER, stream, NO_ARGUMENTS);
export const streamCancel = (stream, reason) => reflectApply(STREAM_CANCEL, stream, [reason]);
// The abort of a fetch's body stream the bindings feed — a service worker's answer streaming in (sw-client.js) — beyond
// its public `cancel()`, which a stream a page's reader locked refuses: run as the fetch is aborted (fetch.js), by the
// stream, no member of it a page could see or call.
export const streamAborts = new InternalWeakMap();
const TransformStream = V ? V.TransformStream : undefined;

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

function enqueueNonEmpty(controller, chunk) {
  if (chunk.length) controller.enqueue(chunk);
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

if (V) {
  for (const name of ['pipeTo', 'pipeThrough']) {
    const member = objectGetOwnPropertyDescriptor(V.ReadableStream.prototype, name);
    const steps = member.value;
    member.value = { [name](destination, options = undefined) { return reflectApply(steps, this, [destination, pipeOptions(options)]); } }[name];
    objectDefineProperty(V.ReadableStream.prototype, name, member);
  }
  for (const name of [
    'ReadableStream', 'WritableStream', 'TransformStream',
    'ByteLengthQueuingStrategy', 'CountQueuingStrategy',
    'ReadableStreamDefaultReader', 'ReadableStreamBYOBReader',
    'ReadableStreamDefaultController', 'ReadableByteStreamController',
    'ReadableStreamBYOBRequest', 'WritableStreamDefaultWriter',
    'WritableStreamDefaultController', 'TransformStreamDefaultController'
  ]) {
    if (V[name] && !globalThis[name]) exposeInterface(name, V[name]);
  }
}
