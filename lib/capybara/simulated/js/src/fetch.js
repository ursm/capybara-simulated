// Fetch (Fetch Standard): Request, Response and the Body they share, generated from their IDL, and `fetch()` — the
// Request it constructs fetched over the synchronous Rack call, a controlling service worker's `fetch` handler, the
// in-process blob registry (`blob:`) or the data: URL processor. A Request's and a Response's state are their internal
// slots — a request's or a response's, Fetch's own word for them — which the driver's other modules (the service
// worker host, Cache Storage, the respondWith wire) reach through `requestOf` / `responseOf`, never a page-visible field.

import { apiBaseURL } from './platform-globals.js';
import { documentOrigin } from './document-origin.js';
import { schemeRoute } from './url-parse.js';
import { File, blobOfBytes, resolveBlobBytes } from './blob.js';
import { serializeRequestBody, unreadableFile } from './request-body.js';
import { swFetchChain, workerAnswerFacts } from './sw-client.js';
import { describeRequest, schemeResponse } from './fetch-request.js';
import { asyncNetworkFetch, dropLongPoll } from './long-poll.js';
import {
  FETCH_BEACON, J_FETCH, ROUTE_BLOB, ROUTE_DATA, ROUTE_KEEPALIVE, ROUTE_PRELOADED, ROUTE_REFUSED, ROUTE_SERVICE_WORKER
} from './constants.js';
import { extractMimeType } from './mime.js';
import { anySignal, signalAborted, signalMayAbort, signalReason } from './abort.js';
import { addAbortAlgorithm, isGlobal, removeAbortAlgorithm, thisTargetOf } from './events.js';
import {
  IntrinsicPromise,
  interfaceCheck,
  jsonParse,
  jsonStringify,
  makeSlots,
  promiseThen,
  promiseThenChained,
  reflectConstruct,
  rejectedPromise,
  resolvedPromise,
  slotsOf,
  thisIs,
  toUSVString,
  objectCreate
} from './webidl.js';
import { ownRealm } from './own-realm.js';
import {
  appendHeader, copyHeaders, createHeaders, getHeader, headerListOf, headersGuard, networkHeaders
} from './headers.js';
import { FormData, formDataEntries } from './form-data.js';
import { NO_MEMBERS, ReadableStream, isReadableByteStream, isReadableStream, streamAborts, streamCancel, streamLocked, streamRead, TextDecoderStream } from './streams.js';
import { defineRequest, defineResponse, toRequestInit } from './generated/bindings.js';
import { dom, hostObject, hostSteps, listPush, newList, pageList, realmHooks } from './engine.js';
import { InternalMap, typedArrayKind, typedArraySet, typedArraySubarray, viewBuffer, viewByteLength } from './intrinsics.js';
import { DOMException } from './dom-exception.js';
import { hostTask } from './timers.js';
import {
  URL as FIELD_URL, METHOD as FIELD_METHOD, MODE as FIELD_MODE, CREDENTIALS as FIELD_CREDENTIALS, CACHE as FIELD_CACHE,
  REDIRECT as FIELD_REDIRECT, REFERRER as FIELD_REFERRER, REFERRER_POLICY as FIELD_REFERRER_POLICY,
  INTEGRITY as FIELD_INTEGRITY, KEEPALIVE as FIELD_KEEPALIVE, DESTINATION as FIELD_DESTINATION,
  RELOAD_NAVIGATION as FIELD_RELOAD_NAVIGATION, HISTORY_NAVIGATION as FIELD_HISTORY_NAVIGATION,
  INITIATOR as FIELD_INITIATOR, SITE_SEED as FIELD_SITE_SEED, ORIGIN_NULL as FIELD_ORIGIN_NULL,
  COOKIE_CROSS_SITE as FIELD_COOKIE_CROSS_SITE, HEADERS_GUARD as FIELD_HEADERS_GUARD,
  NAVIGATION_CROSS_SITE as FIELD_NAVIGATION_CROSS_SITE
} from './generated/engine/request_state.js';
import {
  TYPE as R_TYPE, URL as R_URL, STATUS as R_STATUS, STATUS_TEXT as R_STATUS_TEXT, REDIRECTED as R_REDIRECTED,
  OK as R_OK, LOCATION as R_LOCATION, NULL_BODY_STATUS as R_NULL_BODY_STATUS
} from './generated/engine/response_state.js';

// The messages' prefixes: the constructor's, and fetch()'s, which constructs a Request — on a window's or a worker's
// global.
const objectKeys = Object.keys;
const CONSTRUCT_REQUEST = "Failed to construct 'Request': ";
const CONSTRUCT_RESPONSE = "Failed to construct 'Response': ";
const executeFetch = () => `Failed to execute 'fetch' on '${realmHooks.isWorker ? 'WorkerGlobalScope' : 'Window'}': `;

// A body's bytes — the engine's (blob_data.rs): an immutable run of them, a Blob's bytes are made of, of a string's
// UTF-8 or a copy of a view's; shared by a clone, copied out (`blobBytes`) or decoded (`textDecode`) as a reader asks.
const bodyData = (part) => dom.blobMake([part], false);
const utf8Text = (data, keepBOM = false) => dom.textDecode('UTF-8', data, keepBOM, false);
// Fetch "extract a body" of a BodyInit: `{bytes, stream, type}` — a ReadableStream its stream (neither disturbed nor
// locked, a TypeError after `prefix` otherwise — `unusable` its message; never for a keepalive request), anything else
// its bytes — text UTF-8 encoded — and the Content-Type it implies, or null.
function extractBody(object, keepalive, prefix, unusable) {
  if (isReadableStream(object)) {
    if (keepalive) throw new TypeError(prefix + 'Keepalive request cannot have a ReadableStream body.');
    if (object.locked || object._disturbed) throw new TypeError(prefix + unusable(object));
    return { bytes: bodyData(''), stream: object, type: null };
  }
  const { body, type } = serializeRequestBody(object);
  return { bytes: bodyData(body), stream: null, type };
}

// Body `formData()`: its bytes' entries by its Content-Type (multipart.rs `formDataParts`) — a FormData of this realm's, the
// entries pushed onto its list (not through an `append` a page may have replaced), a part with a `filename` a File of the
// type it gives — or rejected.
function parseBodyToFormData(data, contentType) {
  let parts;
  try { parts = dom.formDataParts(data, contentType || ''); } catch (e) { return rejectedPromise(e); }
  const fd = new FormData();
  const entries = formDataEntries(fd);
  for (let i = 0; i < parts.length; i += 4) {
    const name = parts[i], filename = parts[i + 1], type = parts[i + 2], value = parts[i + 3];
    entries[entries.length] = [name, filename === null ? value : new File([value], filename, { type })];
  }
  return resolvedPromise(fd);
}

// A body's ReadableStream is a readable BYTE stream over its bytes, so a consumer
// can take a BYOB reader (getReader({mode:'byob'})) and read with an offset
// (response-consume-stream). An empty body enqueues nothing — a byte controller rejects a
// zero-length chunk — and just closes; or, a body the network cut short, errors with `failure` once they are read.
// A fetched response's body is handed over (`handOver`) as Fetch's steps queue its chunks: a task to take its bytes from
// the network and one to deliver them — so a task the reader's turn queued, a `setTimeout(…, 0)` after `r.text()`, runs
// first, as in Chrome and Firefox, whether or not a signal was given.
const handOver = (step) => realmHooks.setTimeout(() => realmHooks.setTimeout(step, 0), 0);
// (…a fetched response's, `raw` the network's record of it and `signal` its fetch's, handed over on a task as the fetch's
// own steps hand a body's chunks to its stream — Fetch "fetch response handover" — and errored with the abort's reason
// where the fetch aborts before they are read: a read pending then rejects, in Chrome and Firefox. Closed at the handover
// too, the network done with it — its `closed` settling once its bytes are read — and the abort's step held only while
// it may still be errored: let go as it is closed with none of its bytes left unread (a read pending took them, or there
// were none: abort/general "Stream will not error if body is empty"), errors or is cancelled, so a long-lived signal
// keeps none per body read. One whose body was had whole already, by a clone's read — `raw.received` — is closed with
// its bytes queued at once.)
function createBodyByteStream(data, failure, raw = null, signal = null) {
  const u8 = dom.blobBytes(data);
  // (…the failure a task after the bytes, as the network tells of it: `closed` rejects with no more of it read)
  if (failure !== undefined) {
    let failing = false;
    return new ReadableStream({
      __proto__: null,
      type: 'bytes',
      pull(controller) {
        if (failing) return;
        failing = true;
        if (u8.length) controller.enqueue(u8);
        realmHooks.setTimeout(() => { try { controller.error(failure); } catch (_) {} }, 0);
      }
    }, NO_MEMBERS);
  }
  if (raw === null || raw.received) {
    return new ReadableStream({
      __proto__: null,
      type: 'bytes',
      start(controller) {
        if (u8.length) controller.enqueue(u8);
        controller.close();
      }
    }, NO_MEMBERS);
  }
  let handed = false, aborts = null;
  const letGo = () => {
    if (aborts !== null) removeAbortAlgorithm(signal, aborts);
    aborts = null;
  };

  return new ReadableStream({
    __proto__: null,
    type: 'bytes',
    start(controller) {
      if (signal !== null && signalMayAbort(signal)) {
        aborts = () => {
          aborts = null;
          try { controller.error(signalReason(signal)); } catch (_) {}
        };
        addAbortAlgorithm(signal, aborts);
      }
    },
    pull(controller) {
      if (handed) return;
      handed = true;
      return new IntrinsicPromise((resolve) => handOver(() => {
        raw.received = true;
        try {
          if (u8.length) controller.enqueue(u8);
          controller.close();
          // (…none of its bytes left queued: closed for good, no abort's to error)
          if (controller.desiredSize === 0) letGo();
        } catch (_) {}
        resolve();
      }));
    },
    cancel: letGo
  }, NO_MEMBERS);
}

// Whether the body of the response of the record `resp` comes in parts, its server having slept as it sent it (`paced`:
// Browser#read_rack_body) — none the wire carried coded, whose parts are none of the bytes had, nor a null one.
export const comesInParts = (resp) => !!resp.paced && !resp.body_null
  && resp.paced[resp.paced.length - 1] === viewByteLength(dom.blobBytes(rawBytes(resp)));
// …such a one whose head has come now, told part by part, each as late after the head as the server took, while it
// `goesOn()`: `part` given all the bytes that have come by then, and `end` whether the last of them cut it short — told of
// none where the app writes it without an end (`endless`: Browser#rack_fetch), which stays as it is.
export function tellParts(resp, goesOn, part, end) {
  const paced = resp.paced, last = paced.length - 2;
  const bytes = dom.blobBytes(rawBytes(resp));
  const tell = (i) => {
    if (!goesOn()) return;
    part(typedArraySubarray(bytes, 0, paced[i + 1]));
    if (i < last) realmHooks.queueNetworkTask(() => tell(i + 2), paced[i + 2] - paced[i]);
    else if (!resp.endless) end(!!resp.body_error);
  };
  tell(0);
}
// …its record with a stream for its body, what waits for the last part (`bodyOver`) told of it.
function responseInParts(resp) {
  let controller, over = null, cancelled = false, from = 0;
  // (…told of once: as the last part comes, or as it is let go of before that, with what had come)
  const isOver = () => {
    const told = over;
    over = null;
    if (told !== null) told(from);
  };
  const letGo = () => {
    cancelled = true;
    isOver();
  };
  const stream = new ReadableStream({
    __proto__: null,
    type: 'bytes',
    start(c) { controller = c; },
    cancel: letGo
  }, NO_MEMBERS);
  const abort = (reason) => {
    if (cancelled) return;
    letGo();
    try { controller.error(reason); } catch (_) {}
  };
  streamAborts.set(stream, abort);
  const part = (bytes) => {
    const to = viewByteLength(bytes);
    if (to > from) controller.enqueue(new Uint8Array(typedArraySubarray(bytes, from, to)));
    from = to;
  };
  const end = (cut) => {
    isOver();
    if (cut) return controller.error(cutShort());
    controller.close();
    controller.byobRequest?.respond(0);
  };
  realmHooks.setTimeout(() => tellParts(resp, () => !cancelled, part, end), 0);
  return { ...resp, bodyStream: stream, bodyOver: (told) => { over = told; } };
}
// …or, one an opaque filter hides that has no end, what would render it awaited for good, or until its fetch is aborted.
function opaqueEndless(resp) {
  let opaque_abort;
  const opaque_rendered = new IntrinsicPromise((_, reject) => { opaque_abort = () => reject(cutShort()); });
  promiseThen(opaque_rendered, undefined, () => {});   // (…a failed one's only to what reads it)
  return { ...resp, opaque_rendered, opaque_abort };
}

const cutShort = () => new TypeError('network error');

// Fully read a body stream into its bytes, a Uint8Array (concatenating its chunks). A stream error (a source that
// errors on start/pull) propagates as the promise rejection (response-error-from-stream). A chunk that is no Uint8Array
// — any realm's — an ArrayBuffer or another view included, is a TypeError (Streams "read-loop") for BOTH a REQUEST body
// drained to the wire (request-upload.h2) and a RESPONSE body read (response-stream-bad-chunk); its bytes are taken as it
// is read, its buffer the source's to write over or transfer from then on.
// On success the reader lock is DELIBERATELY kept: a fully-consumed body's stream stays locked,
// so a later `.body.getReader()` throws (response-stream-disturbed-5). The lock is released
// only on error. (…`held`, given, holding the reader as `held.reader`: what cancels the read under way; and told of each
// chunk as it comes, where it has a `came`)
// The bytes are handed to `done`, an error to `failed`, each chunk read by the stream's own read request: no promise
// resolved with an object, whose `then` a page's on Object.prototype would be (response-stream-with-broken-then).
export function collectBodyStream(stream, done, failed, held = null) {
  const reader = stream.getReader();
  if (held !== null) held.reader = reader;
  const chunks = newList();
  let total = 0;
  const fail = (err) => {
    try { reader.releaseLock(); } catch (_) {}
    failed(err);
  };
  // (…the next chunk asked for in a loop where the last came at once, one queued: no stack as deep as the queue is long)
  let reading = false, more = false;
  const pump = () => {
    more = true;
    if (reading) return;
    reading = true;
    while (more) {
      more = false;
      streamRead(reader, request);
    }
    reading = false;
  };
  const request = {
    __proto__: null,
    _chunkSteps(value) {
      if (typedArrayKind(value) !== 'Uint8Array') {
        fail(new TypeError('Failed to read body: a ReadableStream chunk is not a Uint8Array'));
        return;
      }
      const bytes = new Uint8Array(value);
      if (held?.came) held.came(bytes);
      listPush(chunks, bytes);
      total += viewByteLength(bytes);
      pump();
    },
    _closeSteps() {
      if (chunks.length === 1) { done(chunks[0]); return; }
      const merged = new Uint8Array(total);
      let off = 0;
      for (let i = 0; i < chunks.length; i++) { typedArraySet(merged, chunks[i], off); off += viewByteLength(chunks[i]); }
      done(merged);
    },
    _errorSteps: fail
  };
  pump();
}
// A service worker's answer to a subresource's request, filed as its Resource Timing entry once its body is had — a
// streamed one's once read; a network error, or a stream that errors, as a blocked one. (`hops` and `url` as
// `workerAnswerFacts` takes them)
export function fileWorkerAnswer(resp, file, hops = 0, url = '') {
  if (resp.__networkError) { file({ blocked: true }); return; }
  const answered = (bytes) => file(workerAnswerFacts(resp, bytes, hops, url));
  if (!resp.bodyStream) { answered(resp.body_bytes); return; }
  collectBodyStream(resp.bodyStream, answered, () => file({ blocked: true }));
}

// Fetch "clone a body" tees the body's stream with cloneForBranch2 = true: branch 1 keeps the original chunk objects,
// branch 2 gets a structured clone of each (response-clone "use structureClone for teed ReadableStreams") — one that
// cannot be cloned errors both — made as it is read, its buffer the source's to write over from then on: Streams
// "ReadableStreamDefaultTee". The public tee() clones neither, but a byte stream's, whose branches are byte streams too,
// each of its own bytes: "ReadableByteStreamTee".
function teeBodyForClone(stream) {
  if (isReadableByteStream(stream)) return stream.tee();
  const reader = stream.getReader();
  const first = { controller: null, canceled: false, reason: undefined };
  const second = { controller: null, canceled: false, reason: undefined };
  let reading = false, readAgain = false, settleCancel;
  const cancelled = new IntrinsicPromise((resolve) => { settleCancel = resolve; });
  const close = (branch) => { if (!branch.canceled) branch.controller.close(); };
  const fail = (reason) => {
    if (!first.canceled) first.controller.error(reason);
    if (!second.canceled) second.controller.error(reason);
  };
  const pull = () => {
    if (reading) { readAgain = true; return; }
    reading = true;
    promiseThen(reader.read(), ({ done, value }) => {
      readAgain = false;
      if (done) {
        close(first);
        close(second);
        settleCancel();
        return;
      }
      let copy;
      try {
        if (!second.canceled) copy = realmHooks.structuredClone(value);
      } catch (error) {
        fail(error);
        settleCancel(reader.cancel(error));
        return;
      }
      if (!first.canceled) first.controller.enqueue(value);
      if (!second.canceled) second.controller.enqueue(copy);
      // (…the next read once those of the branches have had this chunk, as a reader's read steps have it at once)
      promiseThen(resolvedPromise(), () => {
        reading = false;
        if (readAgain) pull();
      });
    }, () => {});
  };
  // (…the source's error the branches' at once, whatever chunks they have queued, and none unhandled — nor a rejection of
  // its cancel, which only a branch's own cancel hands on)
  promiseThen(reader.closed, undefined, (reason) => {
    fail(reason);
    settleCancel();
  });
  promiseThen(cancelled, undefined, () => {});
  const branchStream = (branch, other) => new ReadableStream({
    __proto__: null,
    start(controller) { branch.controller = controller; },
    pull,
    cancel(reason) {
      branch.canceled = true;
      branch.reason = reason;
      if (other.canceled) settleCancel(reader.cancel([first.reason, second.reason]));
      return cancelled;
    }
  }, NO_MEMBERS);
  return [branchStream(first, second), branchStream(second, first)];
}

// ── Body ──
// A request's or a response's body, in its slots: `bodyNull` (no body), `bodyStream` (the ReadableStream `.body` is —
// minted lazily from the bytes, or the stream the body was made of), `bodyIsStream` (a GENUINE stream body, which a
// fetch drains to the wire and a service worker delivers incrementally, not a byte body's lazily-exposed stream),
// `bodyUsed` (a byte body read through the fast path), and its bytes: `bodyBytes`, or — a network response's, until
// first read — `raw`'s.
const bodyOf = (o) => slotsOf(o, 'Request') ?? slotsOf(o, 'Response');
// Its bytes (`bodyData`). A network response's `body_bytes` are its bytes; without them its `body`, the text the host
// decoded, is ASCII — the bytes and the text alike (response_wire.rs): read as it is where a reader asks for
// text (`bodyText`), made bytes where one asks for them.
function bytesOf(s) {
  if (s.bodyBytes === undefined) s.bodyBytes = rawBytes(s.raw);
  return s.bodyBytes;
}
const rawBytes = (raw) => bodyData(raw.body_bytes ?? raw.body ?? '');
function bodyText(s) {
  if (s.bodyBytes === undefined && !s.raw.body_bytes && typeof s.raw.body === 'string') return s.raw.body;
  return utf8Text(bytesOf(s));
}
// `.body`: null for a null body; otherwise a single ReadableStream, created lazily from the canonical bytes (or the
// stream the body was built from) and cached so `x.body === x.body`.
function bodyStreamOf(s) {
  if (s.bodyNull) return null;
  if (!s.bodyStream) {
    s.bodyStream = createBodyByteStream(bytesOf(s), undefined, s.raw ?? null, s.fetchSignal ?? null);
    // If the byte body was ALREADY consumed via the fast path, the exposed stream must reflect that: lock it (a
    // fully-read body keeps its reader) so `.body` is non-null but `.body.getReader()` throws and a re-read rejects
    // (response-stream-disturbed-5).
    if (s.bodyUsed) s.bodyStream.getReader();
  }
  return s.bodyStream;
}
// `.bodyUsed`: a null body is never used; a streamed body tracks the stream's disturbed bit; an as-yet-unstreamed byte
// body tracks the fast-path flag (which survives a later `.body`, a fresh stream).
function bodyUsedOf(s) {
  if (s.bodyNull) return false;
  if (s.bodyUsed) return true;
  return s.bodyStream ? s.bodyStream._disturbed === true : false;
}
// Fetch "unusable": a body that is disturbed or locked.
export const bodyUnusable = (s) => bodyUsedOf(s) || (s.bodyStream !== null && s.bodyStream.locked);
// Mark a body consumed: the fast-path flag AND an already-exposed stream locked, so `bodyUsed` and read-usability stay
// in sync (a later read / construct from it then rejects). Used when a source Request's body is transferred.
function markBodyConsumed(s) {
  s.bodyUsed = true;
  const stream = s.bodyStream;
  if (stream && !stream.locked && stream._disturbed !== true) { try { stream.getReader(); } catch (_) { /* already locked */ } }
}
// The body's Content-Type — a Request's or a Response's headers'.
const contentTypeOf = (s) => getHeader(s.headers, 'content-type') || '';
// Fetch "consume body": an unusable body rejects (a disturbed or locked stream, a byte body read once) — as does a
// response whose fetch was aborted, with the abort reason (abort/general "response.<method>() rejects if already
// aborted"; a Request's own read is unaffected by its signal, abort/request); then `fn` of the bytes. A streamed body is
// read fully and chains onto that (its errors propagate — response-error-from-stream); otherwise the bytes are known at
// once and `fn` runs in ONE promise, no extra microtask hop (the reject-vs-next-microtask ordering abort/general
// measures). The choice keys off `bodyStream`, state we own — not a `.then` probe a poisoned Object.prototype.then would
// answer. A synchronous throw from `fn` (JSON.parse of a non-JSON body) rejects. Chrome's messages, after `member`'s.
// (…`fn` of its bytes; `text`, where given, of its text instead — a network body's as the host decoded it, where it is
// ASCII: no bytes made of it to decode back)
// (…but a fetched response's as its body is handed over (`handOver`) — whether or not a signal was given, as in Chrome
// and Firefox — and an abort before then errors it, Fetch "abort the fetch() call" step 4: `r.text(); c.abort()`, an
// abort a microtask or a task later, rejects with the abort's reason. A Response a script made reads at once.)
function consumeBody(o, member, fn, text = null) {
  const refusal = bodyRefusal(o, member);
  if (refusal !== null) return rejectedPromise(refusal.reason);
  const s = bodyOf(o);
  if (s.bodyNull) {
    // (…a null body reads as empty, repeatably — request-consume-empty)
    try { return resolvedPromise(text !== null ? text('') : fn(bodyData(''))); } catch (e) { return rejectedPromise(e); }
  }
  // (…a fetched one's whose document is no longer fully active never handed over: refused, as Chrome 159 has it, and Firefox 162
  // with an AbortError)
  if (s.raw && globalThis.document && !dom.documentFullyActive()) {
    return rejectedPromise(new DOMException(`Failed to execute '${member}' on 'Response': The document is not fully active.`, 'InvalidStateError'));
  }
  if (s.bodyStream) {
    const done = (bytes) => (text !== null ? text(utf8Text(bytes)) : fn(bodyData(bytes)));
    // (…a fetched one's — a service worker's stream, however soon it finished — at its handover too, and an abort
    // before it errors it)
    const signal = s.fetchSignal;
    return new IntrinsicPromise((resolve, reject) => {
      const settle = (bytes) => {
        if (s.raw && signal && signalAborted(signal)) { reject(signalReason(signal)); return; }
        try { resolve(done(bytes)); } catch (e) { reject(e); }
      };
      collectBodyStream(s.bodyStream, s.raw ? (bytes) => handOver(() => settle(bytes)) : settle, reject);
    });
  }
  s.bodyUsed = true;
  const read = () => (text !== null ? text(bodyText(s)) : fn(bytesOf(s)));
  if (s.raw) {
    const signal = s.fetchSignal;
    return new IntrinsicPromise((resolve, reject) => handOver(() => {
      if (signal && signalAborted(signal)) { reject(signalReason(signal)); return; }
      s.raw.received = true;
      try { resolve(read()); } catch (e) { reject(e); }
    }));
  }
  try { return resolvedPromise(read()); } catch (e) { return rejectedPromise(e); }
}
// …refused, `{reason}` — its fetch aborted (the abort reason), its body unusable (a TypeError of the realm this runs in:
// the calling realm's, where another realm's object is read — Web IDL's current realm) — or null.
function bodyRefusal(o, member) {
  const s = bodyOf(o);
  if (s.fetchSignal && signalAborted(s.fetchSignal)) return { reason: signalReason(s.fetchSignal) };
  if (s.bodyNull) return null;
  const stream = s.bodyStream;
  const why = stream ? (stream._disturbed ? 'already read' : stream.locked ? 'is locked' : null) : s.bodyUsed ? 'already read' : null;
  if (why === null) return null;
  return { reason: new TypeError(`Failed to execute '${member}' on '${requestOf(o) ? 'Request' : 'Response'}': body stream ${why}`) };
}
// Fetch "create a proxy" of a body's stream: a stream of this realm reading `stream` (any realm's) — which locks it —
// its errors and its end passed on, a cancel of it the source's (so an aborted fetch cancels the source stream). A
// byte stream's proxy is one too (a BYOB reader takes it): its end also answers a read into a buffer still pending,
// which a byte controller's close() leaves unsettled.
function proxyStream(stream) {
  const bytes = isReadableByteStream(stream);
  const reader = stream.getReader();
  return new ReadableStream({
    __proto__: null,
    type: bytes ? 'bytes' : undefined,
    pull: (controller) => promiseThen(reader.read(), ({ done, value }) => {
      if (!done) {
        controller.enqueue(value);
      } else {
        controller.close();
        if (bytes) controller.byobRequest?.respond(0);
      }
    }),
    cancel: (reason) => reader.cancel(reason)
  }, NO_MEMBERS);
}
// Fetch "clone a body" into `c`'s slots: an exposed (or genuine) stream teed, branch 2 structure-cloning its chunks; a
// byte body not yet streamed shares the bytes, each minting its own stream.
function cloneBody(s, c) {
  c.bodyNull = s.bodyNull;
  c.bodyBytes = s.bodyBytes;
  c.bodyUsed = false;
  c.bodyStream = null;
  c.bodyIsStream = false;
  if (s.bodyStream) {
    const pair = teeBodyForClone(s.bodyStream), a = pair[0], b = pair[1];
    s.bodyStream = a;
    c.bodyStream = b;
    c.bodyIsStream = s.bodyIsStream;
  }
}
// A Response's body read whole (Fetch "consume body") — the driver's own reads, of the bytes a respondWith, a Cache
// Storage put or a frame's navigation carries and of an event stream's text, not through an `arrayBuffer()` / `text()`
// a page may have replaced.
export const responseBytes = (resp) => consumeBody(resp, 'arrayBuffer', (data) => dom.blobBytes(data));
export const responseText = (resp) => consumeBody(resp, 'text', null, (t) => t);
// …and by V8's WebAssembly, the source of a `compileStreaming()` or `instantiateStreaming()` — the stream `id` awaits its
// bytes — as it is settled: a response the engine judges, whose body is handed over, or the reason it has none to read.
hostSteps.wasmResponse = (source, id) => {
  const s = responseOf(source);
  if (!dom.wasmResponse(id, s?.state, s && getHeader(s.headers, 'content-type'))) return;
  promiseThen(responseBytes(source), (bytes) => dom.wasmStreamed(id, bytes), (reason) => dom.wasmStreamed(id, null, reason));
};
const body = {
  get_body: (o) => bodyStreamOf(bodyOf(o)),
  get_bodyUsed: (o) => bodyUsedOf(bodyOf(o)),
  arrayBuffer: (o) => consumeBody(o, 'arrayBuffer', (data) => viewBuffer(dom.blobBytes(data))),
  // (…a Blob of the bytes themselves, no copy of them: blob.js `blobOfBytes`)
  blob: (o) => consumeBody(o, 'blob', (data) => blobOfBytes(data, extractMimeType(contentTypeOf(bodyOf(o))))),
  bytes: (o) => consumeBody(o, 'bytes', (data) => dom.blobBytes(data)),
  formData: (o) => consumeBody(o, 'formData', (data) => parseBodyToFormData(data, extractMimeType(contentTypeOf(bodyOf(o))))),
  // (…JSON.parse of an empty body throws: rejects)
  json: (o) => consumeBody(o, 'json', null, jsonParse),
  text: (o) => consumeBody(o, 'text', null, (t) => t),
  // (…its stream piped through a UTF-8 TextDecoderStream, whatever its Content-Type says — a closed empty one for a
  // null body — an unusable body a TypeError thrown: Fetch §5.3)
  textStream(o) {
    const s = bodyOf(o);
    if (bodyUnusable(s)) throw new TypeError(`Failed to execute 'textStream' on '${requestOf(o) ? 'Request' : 'Response'}': body stream already read`);
    const stream = bodyStreamOf(s);
    if (stream === null) return new ReadableStream({ __proto__: null, start(c) { c.close(); } }, NO_MEMBERS);
    return stream.pipeThrough(new TextDecoderStream());
  }
};

// ── Request ──
export const requestOf = (o) => slotsOf(o, 'Request');
// A Request and a Response are their realm's (own-realm.js `ownRealm`): another realm's handed to this realm's member — a
// frame's Response cloned by this realm's `clone` — is cloned, read and consumed as its own realm's member would: its
// clone and the buffers its body reads make are of its realm (Fetch: "in this's relevant realm").
const REALM = {};
// …but what REFUSES a read is the calling realm's, as what a member throws is: the promise its refusal rejects made in the
// current realm (Chrome and Firefox: a frame's used Response read by the top page's method fails with the top page's
// TypeError, its rejected promise the top page's — where the success promise is the frame's).
const BODY_READS = ['arrayBuffer', 'blob', 'bytes', 'formData', 'json', 'text'];
const requireUsable = (s, name) => {
  if (bodyUnusable(s)) throw new TypeError(`Failed to execute 'clone' on '${name}': ${name} body is already used`);
};
function ownFetchRealm(name, slotsOfSelf, impl) {
  const dispatched = ownRealm(REALM, name, slotsOfSelf, impl);
  for (let i = 0; i < BODY_READS.length; i++) {
    const member = BODY_READS[i], step = dispatched[member];
    dispatched[member] = (self) => {
      const refusal = bodyRefusal(self, member);
      return refusal !== null ? rejectedPromise(refusal.reason) : step(self);
    };
  }
  return dispatched;
}
// A Request's slots: its request — the engine's (request_state.rs, `__dom.RequestStateBase`), what the getters below
// read — and the page's objects it goes with: its signal, its Headers object, its body, and the blob its URL named.
class RequestSlots {
  constructor(state) {
    this.realm = REALM;
    this.state = state;
    this.signal = null;
    this.headers = null;
    this.bodyBytes = null;
    this.bodyNull = true;
    this.bodyUsed = false;
    this.bodyStream = null;
    this.bodyIsStream = false;
    this.blobSnapshot = null;
  }
  field(k) { return dom.requestField(this.state, k); }
  get url() { return this.field(FIELD_URL); }
  get method() { return this.field(FIELD_METHOD); }
  get mode() { return this.field(FIELD_MODE); }
  get credentials() { return this.field(FIELD_CREDENTIALS); }
  get cache() { return this.field(FIELD_CACHE); }
  get redirect() { return this.field(FIELD_REDIRECT); }
  get referrer() { return this.field(FIELD_REFERRER); }
  get referrerPolicy() { return this.field(FIELD_REFERRER_POLICY); }
  get integrity() { return this.field(FIELD_INTEGRITY); }
  get keepalive() { return this.field(FIELD_KEEPALIVE); }
  get destination() { return this.field(FIELD_DESTINATION); }
  get isReloadNavigation() { return this.field(FIELD_RELOAD_NAVIGATION); }
  get isHistoryNavigation() { return this.field(FIELD_HISTORY_NAVIGATION); }
  get initiator() { return this.field(FIELD_INITIATOR); }
  get siteSeed() { return this.field(FIELD_SITE_SEED); }
  get originNull() { return this.field(FIELD_ORIGIN_NULL); }
  get cookieCrossSite() { return this.field(FIELD_COOKIE_CROSS_SITE); }
  get navigationCrossSite() { return this.field(FIELD_NAVIGATION_CROSS_SITE); }
  // …and what a request no Request constructor makes takes of `record` (`requestAdopt`): a cached one's, the client's request a service worker's fetch event hands it.
  adopt(record) { dom.requestAdopt(this.state, record); }
}
Object.setPrototypeOf(RequestSlots.prototype, null);   // (…a record of no prototype: webidl.js `makeSlots`)
// The Request constructor's steps (Fetch "new Request(input, init)", §5.4) on the slots `s` of a Request just made, its
// arguments converted (`input` a string or a Request, `init` a RequestInit) — fetch()'s, which constructs one, too:
// `prefix` the messages'. Its request is the engine's to make, refusals and all (request_state.rs); the signal, headers
// and body are the bindings'.
function constructRequest(s, input, init, prefix) {
  const from = typeof input === 'string' ? undefined : requestOf(input);
  const state = new dom.RequestStateBase(from === undefined ? null : from.state, from === undefined ? input : null, init,
                                                      apiBaseURL(), documentOrigin(), prefix);
  s.state = state;
  const nonEmpty = objectKeys(init).length > 0;
  const sourceSignal = from === undefined ? null : from.signal;
  const signal = init.signal !== undefined ? init.signal : sourceSignal;
  // The request's signal is always a NEW AbortSignal that FOLLOWS the source — init's, else the input Request's (a
  // null init.signal removes it) — so a clone reflects the source's aborted state without aliasing it (abort/general
  // "Signal on request object").
  s.signal = anySignal(signal ? [signal] : pageList());
  // Its headers: a copy of the source request's header list (or none), guarded by the mode, and, for a non-empty init,
  // emptied and filled again with init's headers or that copy, through the guard (headers-forbidden-override / -no-cors).
  const guard = s.field(FIELD_HEADERS_GUARD);
  if (init.headers !== undefined) s.headers = createHeaders(init.headers, guard, prefix);
  else if (from !== undefined) s.headers = copyHeaders(from.headers, guard, nonEmpty);
  else s.headers = createHeaders(undefined, guard, prefix);
  // Its body: init's, extracted (its Content-Type appended where the headers give none), else the source request's —
  // else none.
  const initBody = init.body ?? null;
  const inputHasBody = from !== undefined && !from.bodyNull;
  if ((initBody !== null || inputHasBody) && dom.requestRefusesBody(state)) {
    throw new TypeError(prefix + 'Request with GET/HEAD method cannot have body.');
  }
  if (initBody !== null) {
    const { bytes, stream, type } = extractBody(initBody, s.keepalive, prefix, (stream) => `The provided ReadableStream is ${stream.locked ? 'locked' : 'disturbed'}`);
    if (stream !== null) {
      const refusal = dom.requestStreamRefusal(state, init.duplex !== undefined);
      if (refusal !== null) throw new TypeError(prefix + refusal);
      s.bodyStream = stream;
      s.bodyIsStream = true;
    }
    s.bodyBytes = bytes;
    s.bodyNull = false;
    if (type !== null && getHeader(s.headers, 'content-type') === null) appendHeader(s.headers, 'content-type', type);
  } else if (inputHasBody) {
    // (…the source request's own, which must be usable; its bytes carried as they are — a re-serialized FormData would
    // mint a boundary no longer matching the copied Content-Type — and a GENUINE stream proxied, which disturbs the
    // source: its body is this request's now, as Chrome's `bodyUsed` says)
    // (…a stream body as init's is one — in mode "same-origin" or "cors" alone, which its CORS preflight needs: Fetch
    // "new Request" asks it of inputOrInitBody, the duplex of init's alone, before it asks whether the input is usable)
    const refusal = from.bodyIsStream ? dom.requestStreamRefusal(state, true) : null;
    if (refusal !== null) throw new TypeError(prefix + refusal);
    if (bodyUnusable(from)) throw new TypeError(prefix + 'Cannot construct a Request with a Request object that has already been used.');
    s.bodyBytes = from.bodyBytes;
    s.bodyNull = false;
    if (from.bodyIsStream) {
      s.bodyStream = proxyStream(from.bodyStream);
      s.bodyIsStream = true;
      from.bodyUsed = true;
    }
  }
  // A blob: URL's bytes referenced at construction (the Request "receives" the URL here), so a later
  // URL.revokeObjectURL still resolves — and carried by a copy, so a clone still fetches after it.
  s.blobSnapshot = from !== undefined ? from.blobSnapshot : schemeRoute(s.url) === ROUTE_BLOB ? resolveBlobBytes(s.url) : null;
  // A source Request's byte body is DISTURBED by the construction that took it, once it has fully succeeded — not one init's
  // body replaced, nor by one that threw above.
  if (initBody === null && from !== undefined && !from.bodyNull && !from.bodyIsStream && !bodyUsedOf(from)) markBodyConsumed(from);
  return s;
}
// …and the slots of a Request the platform makes, `record` them (fetch()'s and sendBeacon's, whose steps those are then;
// a clone's).
const platformRequest = (record = new RequestSlots(null)) => makeSlots(objectCreate(Request.prototype), 'Request', record);
export const Request = defineRequest(ownFetchRealm('Request', requestOf, {
  record: () => new RequestSlots(null),
  construct(slots, input, init) {
    constructRequest(slots, input, init, CONSTRUCT_REQUEST);
  },
  get_duplex: () => 'half',
  // Fetch "clone a request": its request copied — its headers with their guard (a service worker's `event.request.clone()`
  // stays immutable) — its body cloned, and a signal following its own.
  clone(r) {
    const s = requestOf(r);
    requireUsable(s, 'Request');
    const cs = platformRequest(new RequestSlots(new dom.RequestStateBase(s.state)));
    cs.headers = copyHeaders(s.headers, headersGuard(s.headers), false);
    cs.signal = anySignal([s.signal]);
    cs.blobSnapshot = s.blobSnapshot;
    cloneBody(s, cs);
    return cs.owner;
  },
  ...body
}));
// ── Response ──
export const responseOf = (o) => slotsOf(o, 'Response');
// A Response's slots: its response — the engine's (response_state.rs, `__dom.ResponseStateBase`), what the getters below
// read — and the page's objects it goes with: its Headers object, its body, and for a network response `raw` (what the
// network handed back: the body until it is first read, the opaque render, the redirect a navigation follows) and
// `fetchSignal` (its fetch's, whose abort rejects a body read).
class ResponseSlots {
  constructor(state = null, headers = null, raw = null, fetchSignal = null) {
    this.realm = REALM;
    this.state = state;
    this.headers = headers;
    this.raw = raw;
    this.fetchSignal = fetchSignal;
    this.bodyBytes = null;
    this.bodyNull = true;
    this.bodyUsed = false;
    this.bodyStream = null;
    this.bodyIsStream = false;
  }
  field(k) { return dom.responseField(this.state, k); }
  get type() { return this.field(R_TYPE); }
  get url() { return this.field(R_URL); }
  get status() { return this.field(R_STATUS); }
  get statusText() { return this.field(R_STATUS_TEXT); }
  get redirected() { return this.field(R_REDIRECTED); }
  get ok() { return this.field(R_OK); }
}
Object.setPrototypeOf(ResponseSlots.prototype, null);   // (…a record of no prototype: webidl.js `makeSlots`)
// The slots of a Response the platform makes, `record` them…
const platformResponse = (record = new ResponseSlots()) => makeSlots(objectCreate(Response.prototype), 'Response', record);
// …of a response the engine makes (`ResponseStateBase`'s kinds), with `headers`.
function makeResponse(args, headers, raw, fetchSignal) {
  const state = reflectConstruct(dom.ResponseStateBase, args);
  return platformResponse(new ResponseSlots(state, headers, raw, fetchSignal));
}
// Fetch "initialize a response" (§5.5) of the slots `s` of a Response just made, `init` a ResponseInit converted, `body`
// an extracted one or null: its status and status message the engine's to judge (a RangeError, a TypeError), the
// headers filled through the 'response' guard (which drops set-cookie / set-cookie2 — header-setcookie), and a body a
// TypeError for a null body status, its Content-Type appended where the headers give none. The Response it answers.
function initResponse(s, init, body, prefix) {
  s.state = new dom.ResponseStateBase('init', init.status, init.statusText, prefix);
  const headers = s.headers = createHeaders(init.headers, 'response', prefix);
  const o = s.owner;
  if (body === null) return o;
  if (s.field(R_NULL_BODY_STATUS)) throw new TypeError(prefix + 'Response with null body status cannot have body');
  s.bodyNull = false;
  s.bodyBytes = body.bytes;
  if (body.stream !== null) {
    s.bodyStream = body.stream;
    s.bodyIsStream = true;
  }
  if (body.type !== null && getHeader(headers, 'content-type') === null) appendHeader(headers, 'content-type', body.type);
  return o;
}
// A response from the network — or the service worker's respondWith wire, the blob: and data: handlers, a Cache
// Storage entry — `raw` (status, statusText, headers, body / body_bytes, url, type, redirected, body_null,
// bodyStream…) for the request `url`, `signal` its fetch's. Its headers are network-final, taken VERBATIM, NOT through
// append's normalization (header-value-combining), and immutable (response-headers-guard). An opaque (no-cors
// cross-origin) response has an empty URL list; otherwise the response's URL, else the request's.
export function responseFromRaw(raw, url, signal) {
  // (…a body the network cut short — its Content-Length not reached: what came, and then a network error)
  const stream = raw.bodyStream || (raw.body_error ? createBodyByteStream(rawBytes(raw), cutShort()) : null);
  // (…the HTTP reason phrase resolved Ruby-side: a custom one, else the status code's standard reason)
  const s = makeResponse(['network', raw.type || '', raw.url || '', raw.status, raw.statusText, !!raw.redirected, url || ''],
                         networkHeaders(raw.headers), raw, signal || null);
  // (…its bytes read off `raw` at first read; a null body — a null body status, a HEAD — flagged Ruby-side)
  s.bodyBytes = undefined;
  s.bodyNull = !!raw.body_null;
  // (…a streaming service worker respondWith's body, delivered incrementally: the client reassembles it as a live stream —
  // sw-client.js — which reads pull from as chunks arrive)
  s.bodyStream = stream;
  s.bodyIsStream = stream !== null;
  // Aborting the fetch cancels such a body (Fetch "abort a fetch") — observably in the SW's source stream (readable-stream
  // abort) EVEN while the page reads it, a locked stream, whose public `cancel()` would throw: its abort (streams.js
  // `streamAborts`, sw-client.js's) routes the cancel to the SW and errors the body with the abort reason.
  if (raw.opaque_abort && signal) addAbortAlgorithm(signal, raw.opaque_abort);
  if (stream !== null && signal) {
    addAbortAlgorithm(signal, () => {
      const reason = signalReason(signal);
      const abort = streamAborts.get(stream);
      if (abort !== undefined) abort(reason);
      else try { stream.cancel(reason); } catch (_) {}
    });
  }
  return s.owner;
}
export const Response = defineResponse({
  ...ownFetchRealm('Response', responseOf, {
    record: () => new ResponseSlots(),
    construct(slots, body, init) {
      initResponse(slots, init, body === null ? null : extractBody(body, false, CONSTRUCT_RESPONSE, () => 'Response body object should not be disturbed or locked'), CONSTRUCT_RESPONSE);
    },
    // Fetch "clone a response": its response copied — its headers with their guard (a script's mutable 'response' one stays
    // mutable, response-clone) — and its body cloned.
    clone(r) {
      const s = responseOf(r);
      requireUsable(s, 'Response');
      const cs = makeResponse(['clone', s.state], copyHeaders(s.headers, headersGuard(s.headers), false), s.raw, s.fetchSignal);
      cloneBody(s, cs);
      return cs.owner;
    },
    ...body
  }),
  // A network error: status 0, no body, immutable headers (static-error).
  error: () => makeResponse(['error'], networkHeaders(null)).owner,
  // A redirect to `url` of a redirect status — refused where the engine refuses it — no body, its Location the URL as it
  // parsed, its headers immutable (response-static-redirect).
  redirect(self, url, status) {
    const state = new dom.ResponseStateBase('redirect', url, status, apiBaseURL(), "Failed to execute 'redirect' on 'Response': ");
    const headers = networkHeaders({ location: dom.responseField(state, R_LOCATION) });
    return platformResponse(new ResponseSlots(state, headers)).owner;
  },
  // `data` serialized to JSON bytes (a TypeError where it serializes to nothing — a bare Symbol / function,
  // response-static-json; a BigInt makes JSON.stringify itself throw), a response of them, application/json where the
  // headers give no Content-Type.
  static_json(self, data, init) {
    const text = jsonStringify(data);
    if (text === undefined) throw new TypeError("Failed to execute 'json' on 'Response': The data is not JSON serializable");
    const body = { bytes: bodyData(text), stream: null, type: 'application/json' };
    return initResponse(platformResponse(), init, body, "Failed to execute 'json' on 'Response': ");
  }
});

// ── fetch() ──
// Fetch "fetch(input, init)" (§5.6): its arguments converted, a Request constructed of them — a failure of either
// rejects (and before anything else: abort/general "constructor takes priority") — then, its signal already aborted,
// "abort the fetch": the promise rejected with the reason SYNCHRONOUSLY, before the fetch task and any pending
// microtask, a ReadableStream body cancelled with it (abort/general "Readable stream synchronously cancels …"), no
// request made. Otherwise the request fetched.
// (…the driver's own callers — Cache's addAll — this function, not the global a page may replace; called on what is no
// global, `({ fetch }).fetch(…)`, Web IDL's TypeError, a rejection as any of a promise's operation, and on another
// origin's window a SecurityError's)
export function fetch(input, init = undefined) {
  const prefix = executeFetch();
  let s;
  try {
    thisTargetOf(thisIs(this ?? globalThis, isGlobal, prefix));
    if (arguments.length < 1) throw new TypeError(prefix + '1 argument required, but only 0 present.');
    if (typeof input !== 'string' && requestOf(input) === undefined) input = toUSVString(input, prefix);
    s = constructRequest(platformRequest(), input, toRequestInit(init, prefix), prefix);
  } catch (e) {
    // (…a body that could not be made of a picked file's bytes — a FormData's, encoded as it is extracted: a network
    // error, as one read when it is sent is)
    return rejectedPromise(unreadableFile(e) ? new TypeError('Failed to fetch') : e);
  }
  if (signalAborted(s.signal)) {
    if (s.bodyIsStream && !streamLocked(s.bodyStream)) {
      try { promiseThen(streamCancel(s.bodyStream, signalReason(s.signal)), undefined, () => {}); } catch (_) {}
    }
    return rejectedPromise(signalReason(s.signal));
  }
  return fetchRequest(s, J_FETCH);
}
globalThis.fetch = fetch;
// `navigator.sendBeacon`'s fetch: a keepalive, credentialed POST of `data`, its Resource Timing initiator 'beacon' — of
// mode "no-cors" unless its body's Content-Type is no CORS-safelisted one (Beacon "sendBeacon": the engine's,
// fetch_rules.rs `beacon_cors`; only a Blob's is a type of its own, any other BodyInit's a safelisted one or none).
// Whether it was queued: false where it would exceed the keepalive quota.
export function beacon(url, data) {
  const mode = isBlob(data) && dom.beaconCors(data.type) ? 'cors' : 'no-cors';
  const s = constructRequest(platformRequest(), url, { method: 'POST', body: data, keepalive: true, credentials: 'include', mode }, '');
  let queued = true;
  promiseThen(fetchRequest(s, J_FETCH | (FETCH_BEACON << 8), () => { queued = false; }), undefined, () => {});
  return queued;
}
const isBlob = interfaceCheck('Blob');
// Fetch the request `s` (a Request's slots) — Fetch "fetch(input, init)" from its step 10: `timingKind` the kind of its
// Resource Timing entry (constants.js J_FETCH, a beacon's detailed) — a keepalive one's `overQuota` called, as it is
// refused, where its body would exceed the keepalive quota.
function fetchRequest(s, timingKind, overQuota = null) {
  // (…none of a document no longer fully active — a removed frame's: its fetch group terminated, a network error, a
  // TypeError in Chrome and Firefox — whose tasks would never run to answer it)
  if (!dom.documentFullyActive()) return rejectedPromise(new TypeError('Failed to fetch'));
  const timingStart = realmHooks.performanceNow();
  const signal = s.signal;
  // (…a signal that follows none — a request's of no signal given — never aborts: no abort steps to add)
  const abortable = signalMayAbort(signal);
  // Performing a fetch disturbs the request's body (Fetch reads it to the wire) — synchronously, before any scheme
  // branch (blob: / data: return early below), so `bodyUsed` is true the instant fetch() returns. A GENUINE stream body
  // is drained (and disturbed) by the wire read below, so it is only flagged here — locking it now would fail that
  // read.
  if (!s.bodyNull) {
    if (s.bodyIsStream) s.bodyUsed = true;
    else markBodyConsumed(s);
  }
  // The request as Fetch takes it — the engine's (fetch-request.js `describeRequest`: its default headers, its referrer
  // source and policy, its client) — and the leg that answers it: a preload its document has, a scheme's processor, a
  // network error (main fetch's `same-origin` refusal), the controlling service worker, a keepalive request's own
  // thread, or the network.
  const { route, request, worker, preloaded, wait, controller } = describeRequest(s.state, headerListOf(s.headers), null, s.bodyIsStream);
  const url = request.url;
  // Fetch's main fetch: a response the request's integrity metadata refuses — the engine's (integrity.rs
  // `integrity_refuses`: an opaque one, whose body is null, by any; else by SRI's matching, the strongest algorithm's
  // digests, metadata with none it knows no check) — is a network error, whatever leg answered it (`raw` its record,
  // `response` the Response made of it).
  const integrityMeta = s.integrity;
  const integrityRefuses = (raw, response) => !!integrityMeta &&
    dom.integrityRefuses(bytesOf(responseOf(response)), String(integrityMeta), raw.type === 'opaque');
  const integrityFailure = () => new TypeError('Failed to fetch: integrity check failed for ' + url);
  return new IntrinsicPromise(function (resolve, reject) {
    // The promise settles once: with the response, with a network error, or by the abort steps the request's signal runs
    // as it aborts (Fetch "fetch(input, init)" step 12, "abort the fetch() call") — rejected with its reason then,
    // whichever leg is answering it, and what that leg answers after it dropped; a stream body still being read to the
    // wire cancelled with it (`drain`'s reader).
    let settled = false;
    const drain = { reader: null };
    const inFlight = ++fetchSerial;
    // (…its chain through the worker, the engine's, let go where it settles before the chain began: an abort, a body
    // stream that failed — once begun, `swFetchChain` ends it)
    let chained = false;
    const settle = () => {
      if (settled) return false;
      settled = true;
      if (route === ROUTE_SERVICE_WORKER && !chained) dom.swChainDrop(worker);
      if (abortable) removeAbortAlgorithm(signal, abortSteps);
      delete fetchesInFlight[inFlight];
      return true;
    };
    const answer = (response) => { if (settle()) resolve(response); };
    const fail = (error) => { if (settle()) reject(error); };
    const terminate = (error) => {
      fail(error);
      if (drain.reader !== null) promiseThen(drain.reader.cancel(error), undefined, () => {});
    };
    // (…the service worker it went to told of it, first: the reason serialized as it is now)
    // (…and its entry filed, a network error's, as Fetch's "fetch response handover" reports one's timing, where the network had
    // it: `cancelled`; Chrome 159 and Firefox 162 part on one aborted before it went out)
    let abortInWorker = null, cancelled = null;
    const abortSteps = () => {
      const reason = signalReason(signal);
      if (abortInWorker !== null) abortInWorker(reason);
      if (cancelled !== null) cancelled();
      terminate(reason);
    };
    if (abortable) addAbortAlgorithm(signal, abortSteps);
    // (…as its document aborts too — HTML "abort a document" — but a keepalive request, which outlives it)
    if (route !== ROUTE_KEEPALIVE) {
      fetchesInFlight[inFlight] = (error) => {
        if (cancelled !== null) cancelled();
        terminate(error);
      };
    }
    // (…`raw` the record a leg answered with, made a Response — a network error where its integrity refuses it)
    const deliver = (raw) => {
      try {
        const response = responseFromRaw(raw, url, signal);
        if (integrityRefuses(raw, response)) fail(integrityFailure());
        else answer(response);
      } catch (e) { fail(e); }
    };
    // Each answered on a task of its own, as Fetch answers in parallel: awaiting the fetch yields to the tasks queued
    // before its answer — Turbo Drive's render chain runs ahead of none of it.
    const later = (step) => realmHooks.setTimeout(step, 0);
    if (route === ROUTE_PRELOADED) {
      const land = () => (preloaded === null ? fail(new TypeError('Failed to fetch')) : deliver(preloaded));
      // (…as late as the preload's response is in)
      if (wait > 0) realmHooks.queueNetworkTask(land, wait);
      else later(land);
      return;
    }
    if (route === ROUTE_DATA || route === ROUTE_BLOB) {
      // (…a blob: URL's of the bytes the Request referenced at construction, so a `URL.revokeObjectURL(url)` issued
      // after it still finds the resource; a data: URL's of the WHATWG data: URL processor's — Discourse's PM image
      // extension fetches a pasted `data:image/png;base64,…` to wrap the bytes in a File)
      const raw = schemeResponse(route, request, s.blobSnapshot, getHeader(s.headers, 'range'));
      later(() => (raw ? deliver(raw) : fail(new TypeError('Failed to fetch: ' + url))));
      return;
    }
    // The request on the wire with its body, captured at construction (re-serializing a FormData would mint a new
    // multipart boundary mismatching the Content-Type): a ReadableStream body is the ONLY async case, drained to bytes
    // first (buffered upload) — every other body's network task is queued in the same turn as the fetch() call, as its
    // ordering against a timer that turn sets is observable under the deterministic clock.
    const send = (body) => (route === ROUTE_KEEPALIVE ? sendKeepalive(body) : later(() => { if (!settled) sendNow(body); }));
    // (…`timing(bytes, size)` its entry's facts: the response's, or a worker's answer's, sized by `bytes` where they are had,
    // or by the `size` of what came of a streamed one)
    // (…`leg` its time with a service worker it was offered to: sw-client.js `swFetchChain`)
    const record = (timing, leg) => {
      if (timingKind && typeof realmHooks.recordResource === 'function') realmHooks.recordResource({ name: url, kind: timingKind, startTime: timingStart, worker: leg, ...timing });
    };
    const finish = function (resp, leg, timing = (_, size) => ({ resp: size === undefined ? resp : { ...resp, bytes: size, encoded: size } })) {
      if (!resp) { record(timing(), leg); fail(new TypeError('Network request failed: ' + url)); return; }
      // (…a streamed body — a worker's answer — read whole first where the request carries integrity metadata: Fetch's
      // main fetch checks the full body against it before handing the response over)
      // (…its entry once its last byte is in, its document's to abort for as long as it comes)
      if (resp.bodyOver) {
        const coming = ++fetchSerial;
        fetchesInFlight[coming] = streamAborts.get(resp.bodyStream);
        resp.bodyOver((size) => {
          delete fetchesInFlight[coming];
          record(timing(undefined, size), leg);
        });
      } else {
        record(timing(), leg);
      }
      if (integrityMeta && resp.bodyStream) {
        collectBodyStream(resp.bodyStream, (bytes) => deliver({ ...resp, bodyStream: null, body_bytes: bytes }), () => fail(integrityFailure()), drain);
        return;
      }
      deliver(resp);
    };
    // (…its answer as late as its server took — its sleeps, which the host counts rather than runs on the event loop
    // (`slept`: Browser#realm_fetch_request) — the real time they took none of the script's: `agentExcuse`) — its head
    // where it slept over the body too, which streams after it (`responseInParts`)
    // (…or, the app holding the connection to answer later, as it does)
    const network = (hop, body, leg) => {
      let resp;
      const held = (handle) => {
        cancelled = () => {
          dropLongPoll(handle);
          record({ answer: { blocked: true } }, leg);
        };
      };
      const take = (answered) => {
        cancelled = null;
        finish(answered, leg);
      };
      try { resp = asyncNetworkFetch(hop, body, held, take); } catch (e) { fail(e); return; }
      if (resp === undefined) return;
      const slept = resp ? resp.slept ?? 0 : 0;
      if (slept > 0 || resp?.endless) {
        dom.agentExcuse(slept);
        cancelled = () => record({ answer: { blocked: true } }, leg);
        const parts = comesInParts(resp);
        const land = () => {
          cancelled = null;
          if (settled) return;
          finish(parts ? responseInParts(resp) : resp.endless && resp.type === 'opaque' ? opaqueEndless(resp) : resp, leg);
        };
        realmHooks.queueNetworkTask(land, parts || resp.endless ? resp.paced[0] : slept);
        return;
      }
      finish(resp, leg);
    };
    function sendNow(body) {
      // (…a `same-origin` request to another origin a network error before Handle Fetch, which never reaches the
      // controlling worker — fetch-response-taint cross-origin "should fail")
      if (route === ROUTE_REFUSED) { finish(null); return; }
      if (route !== ROUTE_SERVICE_WORKER) { network(request, body); return; }
      // A controlled client's request goes to its service worker's `fetch` event first, hop by hop (sw-client.js
      // `swFetchChain`: a 3xx respondWith re-enters per the client's redirect mode — the worker observes every followed
      // hop, redirected-response's expected_intercepted_urls; the 21st follow rejects); a fall-through, or a worker gone,
      // to the network for its hop — a keepalive request's on a thread of its own, under its quota (`sendKeepalive`).
      chained = true;
      abortInWorker = swFetchChain(controller, request, worker, body, {
        keepalive: s.keepalive,
        alive: () => !settled,
        network: s.keepalive ? (hop, hopBody, leg) => sendKeepalive(hopBody, hop, leg) : network,
        fail: (reason, leg) => {
          if (leg) record({ answer: { blocked: true } }, leg);
          fail(new TypeError('Failed to fetch: ' + (reason ?? url)));
        },
        done: (resp, hops, hopUrl, leg) => finish(resp, leg, (bytes, size) => {
          const answer = workerAnswerFacts(resp, bytes, hops, hopUrl);
          return { answer: size === undefined ? answer : { ...answer, size } };
        })
      });
    }
    // keepalive: the request dispatches NOW, synchronously, onto a detached host thread — the issuing realm may be
    // mid-teardown (an unload/pagehide handler's beacon) and no deferred task of its would ever run. Its answer, if the
    // realm survives, is the host's to deliver as it comes, on a task of its own (`deliverKeepalive`). (A controlled
    // client's goes to its service worker as any other — a keepalive THROUGH a service worker doesn't survive teardown yet
    // — and a hop the worker falls through on, `hop`, to the network so.)
    function sendKeepalive(body, hop = request, leg) {
      let id = -1;
      try { id = hostObject.keepaliveStart(hop, body) | 0; } catch (_) { id = -1; }
      // -1 = the 64 KiB in-flight payload quota is exhausted (Fetch "HTTP-network-or-cache fetch": "if the sum of
      // contentLength and inflightKeepaliveBytes is greater than 64 KiB, then return a network error") — a request that
      // reaches the network alone: one a scheme's processor answers (data:, blob:) or a service worker none, as the
      // spec has it and Chrome does (`fetch('data:,x', {method: 'POST', body: 70 KiB, keepalive: true})` answers; Firefox
      // refuses it).
      if (id < 0) {
        if (overQuota) overQuota();
        fail(new TypeError('Failed to fetch: keepalive request over quota'));
        return;
      }
      keepalives.set(id, (r) => {
        // BOUNDED DIVERGENCE: an abort rejected the promise as it aborted, but the detached thread completed the
        // transmission all the same (a real browser aborts it); abort/keepalive stays allowlisted on exactly this.
        if (settled) return;
        record({ resp: r }, leg);
        if (r) deliver(r);
        else fail(new TypeError('Network request failed: ' + url));
      });
    }
    if (!s.bodyIsStream) {
      // (…a body whose bytes cannot be read — a picked file gone from the disk, or changed there — a network error)
      let bytes;
      try { bytes = dom.blobBytes(s.bodyBytes ?? bodyData('')); } catch (_) { fail(new TypeError('Failed to fetch')); return; }
      send(bytes);
      return;
    }
    const stream = s.bodyStream;
    // (…getReader() — inside collectBodyStream — throws on a locked stream: a rejection, never a throw)
    if (stream.locked || stream._disturbed) { fail(new TypeError('Failed to fetch: Request body stream is disturbed or locked')); return; }
    collectBodyStream(stream, (bytes) => { drain.reader = null; if (!settled) send(bytes); }, fail, drain);
  });
}
// The realm's keepalive requests under way, by the host's number for each (Browser#keepalive_start): what takes its
// answer — the response's record, null a network error — as the host delivers it, each on a task of its own
// (Browser#deliver_keepalives; a worker's by its inbox): whether one was under way.
const keepalives = new InternalMap();
hostSteps.deliverKeepalive = hostTask(function (id, answer) {
  const take = keepalives.get(id | 0);
  if (take === undefined) return false;
  keepalives.delete(id | 0);
  take(answer);
  return true;
});
// The realm's `fetch()`es not yet answered, or whose body is still coming, by the step that terminates each: what its document aborted cancels (HTML
// "abort a document"), each a network error, a TypeError (Chrome and Firefox), a stream body still being read cancelled
// with it. (A keepalive request's outlives its document; a service worker asked is told by `abortWorkerRequests`, what it
// answers dropped as it comes.)
// (…by a serial of each, a record of no prototype: no `add` or `delete` of a page's on every fetch's path)
let fetchesInFlight = { __proto__: null }, fetchSerial = 0;
realmHooks.abortFetchRequests = () => {
  const aborted = fetchesInFlight;
  fetchesInFlight = { __proto__: null };
  for (const serial in aborted) aborted[serial](new TypeError('Failed to fetch'));
};
