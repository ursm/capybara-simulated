// XMLHttpRequest (XMLHttpRequest Standard), generated from its IDL — Rails-UJS / jQuery.ajax / many older libraries lean
// on it. A request round-trips a Rack call through the `rackFetch` host fn: the fetch itself is synchronous (the
// engine's attach() blocks), its readystatechange / load events DEFERRED through the virtual clock so a call site's
// "then" / .done handlers run after the current frame unwinds — the listener order libraries assume of an async one.
// Its state machine is the engine's (xhr_state.rs: `state` in its slots); the response's body, the objects made of it,
// its timers and the fetch's plumbing are its internal slots; its upload's and its own events fire from module
// functions, never prototype methods.

import { exactBuffer, utf8Length } from './bytes.js';
import { Blob, resolveBlobBytes } from './blob.js';
import { serializeRequestBody, unreadableFile, utf8ContentType } from './request-body.js';
import { Event, ProgressEvent, EventTarget, dispatchWithOnHandler, hasEventListeners, installEventHandlerAttrs } from './events.js';
import {
  HEADER_BAD_NAME,
  filteredHeaderList,
  headerListAppend,
  headerListGet,
  headerListSet,
  headerListText,
  requestHeaderList
} from './headers.js';
import { realmURL } from './document-origin.js';
import { schemeRoute } from './url-parse.js';
import { swFetchChain, workerAnswerFacts } from './sw-client.js';
import { collectBodyStream, comesInParts, tellParts } from './fetch.js';
import { describeRequest, schemeResponse } from './fetch-request.js';
import { J_XHR, ROUTE_BLOB, ROUTE_DATA, ROUTE_PRELOADED, ROUTE_REFUSED, ROUTE_SERVICE_WORKER } from './constants.js';
import { documentElementOf } from './document-tree.js';
import { PLATFORM, jsonParse, promiseThen, slotsOf } from './webidl.js';
import { defineXMLHttpRequest, defineXMLHttpRequestEventTarget, defineXMLHttpRequestUpload } from './generated/bindings.js';
import { parseDocument } from './dom-parser.js';
import { documentBaseURL, documentEncoding } from './base-url.js';
import { eventLoopNow, hostTask, hostWait, virtualNow } from './timers.js';
import { DOMException } from './dom-exception.js';
import { namespaceOf } from './node-identity.js';
import { setEncoding } from './document-state.js';
import { dom, entriesOf, hostObject, hostSteps, newList, realmHooks } from './engine.js';
import { byteLengthOf, InternalMap, mathMax, objectAssign, stringIndexOf, stringSlice, typedArraySet, typedArraySubarray } from './intrinsics.js';
import {
  EV_ERROR, EV_ABORT, EV_TIMEOUT, NEXT_RESPOND, NEXT_BODY_ERROR, PROGRESS_START, PROGRESS_UPLOAD_START,
  PROGRESS_UPLOAD_SENT, PROGRESS_RESPONSE
} from './generated/engine/xhr_state.js';

// The fields of its state the engine keeps (xhr_state.rs `xhrGet` / `xhrSet`), and its state (UNSENT … DONE).
import {
  READY as X_READY, STATUS as X_STATUS, STATUS_TEXT as X_STATUS_TEXT, RESPONSE_URL as X_RESPONSE_URL,
  TIMEOUT as X_TIMEOUT, WITH_CREDENTIALS as X_WITH_CREDENTIALS, RESPONSE_TYPE as X_RESPONSE_TYPE,
  GENERATION as X_GENERATION, ASYNC as X_ASYNC, SEND as X_SEND, UPLOAD_ACTIVE as X_UPLOAD_ACTIVE, METHOD as X_METHOD,
  URL as X_URL, FRAGMENT as X_FRAGMENT, SEND_START as X_SEND_START, UPLOAD_TOTAL as X_UPLOAD_TOTAL,
  TIMING_START as X_TIMING_START
} from './generated/engine/xhr_state.js';

// DOMParser marks a non-well-formed XML parse with a <parsererror> root in this
// namespace; XHR responseXML maps that to null.
const PARSERERROR_NS = 'http://www.mozilla.org/newlayout/xml/parsererror.xml';

// Raw response bytes (`body_bytes`, a Uint8Array) decoded into responseText — the Encoding Standard's "decode",
// natively (`__dom.decodeBytes`): a leading BOM's encoding over `label` (the final charset; none, or one no encoding
// has, UTF-8), the BOM removed — a character they end in the middle of left out where more are to come, `partial`.
function decodeResponseBytes(bytes, label, partial) {
  return dom.decodeBytes(bytes, label, null, partial);
}

// A response read as a document would be (XHR "document response", natively — `__dom.decodeDocument`): a BOM, else
// the `charset` (the override MIME type's, else the Content-Type's), else — an HTML one — a `<meta charset>` in the
// first 1024 bytes, an XML one its XML declaration's `encoding`, else UTF-8. → [text, encoding name].
function decodeAsDocument(bytes, finalMime, label) {
  return dom.decodeDocument(bytes, label == null ? finalMime : finalMime + ';charset=' + label, true);
}

// ── XMLHttpRequestEventTarget / XMLHttpRequestUpload ──
// The event target both an XHR and its `upload` are: no constructor of its own (Illegal constructor), its seven
// progress event handlers.
export const XMLHttpRequestEventTarget = defineXMLHttpRequestEventTarget(EventTarget, {
  installEventHandlers: installEventHandlerAttrs
});
// `xhr.upload`: Uppy's XHRUpload wrapper, jQuery 1.x's `xhr.upload.onprogress = …`, axios read its byte counts — it
// fires loadstart / progress / load / loadend with the request body's total length around the Rack call.
export const XMLHttpRequestUpload = defineXMLHttpRequestUpload(XMLHttpRequestEventTarget, {});

// Every XHR event but readystatechange is a ProgressEvent (loadstart / progress / load / loadend / error / abort /
// timeout) — `e instanceof ProgressEvent` holds even with no byte counts (event-load / -loadend / -error / -abort / …).
// It goes through dispatchWithOnHandler, which the `on<type>` attribute reads through once — so it fires once (a double
// fire re-evaluated Rails-UJS's script response and toggled visibility back to hidden).
function fire(target, type, extra) {
  dispatchWithOnHandler(target, type === 'readystatechange' ? new Event(type) : new ProgressEvent(type, extra || {}));
}
// A phase of the request's events, as the engine has it (xhr_state.rs `xhrNext`: send()'s loadstarts, the fetch's
// outcome, the request error steps) — which events, at the request or its upload, in which state, and where a handler
// ends it — each fired as it names it, and the bindings' own steps in its course: the response's facts kept
// (`steps.respond`), a body cut short (`steps.bodyError`, which ends it). (…`response` the progress values of what came of the
// response, where its head came in a phase before)
// (…the events by the engine's numbers, `EV_*`, its steps', and the progress values it names, `PROGRESS_*`)
const XHR_EVENTS = ['readystatechange', 'loadstart', 'progress', 'load', 'loadend', 'error', 'abort', 'timeout'];
function runPhase(o, x, phase, steps = null, response = null) {
  // (…the values the phase's events carry, each taken as the first event carrying it fires: the upload's size its
  // request's, though a handler sends another body before its load and loadend)
  const values = { response, uploadSent: null };
  for (let step; phase > 0 && (step = dom.xhrNext(x.state, phase)) >= 0;) {
    if (step === NEXT_RESPOND) { values.response = steps.respond(); continue; }
    if (step === NEXT_BODY_ERROR) { steps.bodyError(); return; }
    fire(step & 16 ? x.upload : o, XHR_EVENTS[step >> 8], progressOf(x, step & 15, values));
  }
}
// …each event's progress values: 0 of 0; the upload's 0 of its body's size, or all of it; the response's.
function progressOf(x, kind, values) {
  switch (kind) {
    case PROGRESS_START: return { __proto__: null, loaded: 0, total: 0, lengthComputable: false };
    case PROGRESS_UPLOAD_START: return { __proto__: null, loaded: 0, total: field(x, X_UPLOAD_TOTAL), lengthComputable: true };
    case PROGRESS_UPLOAD_SENT: {
      if (values.uploadSent === null) {
        const t = field(x, X_UPLOAD_TOTAL);
        values.uploadSent = { __proto__: null, loaded: t, total: t, lengthComputable: t > 0 };
      }
      return values.uploadSent;
    }
    case PROGRESS_RESPONSE: return values.response;
    default: return undefined;
  }
}

// ── XMLHttpRequest ──
const xhrOf = (o) => slotsOf(o, 'XMLHttpRequest');
// (…the response types, by the index the engine keeps — xhr_state.rs `RESPONSE_TYPES`)
const RESPONSE_TYPES = ['', 'arraybuffer', 'blob', 'document', 'json', 'text'];
const OPENED = 1, HEADERS_RECEIVED = 2, LOADING = 3, DONE = 4;  // IDL: XMLHttpRequest
const field = (x, f) => dom.xhrGet(x.state, f);
const setField = (x, f, v) => dom.xhrSet(x.state, f, v);
const readyOf = (x) => field(x, X_READY);
const responseTypeOf = (x) => RESPONSE_TYPES[field(x, X_RESPONSE_TYPE)];
// `responseType` cannot change for a synchronous request from a document, nor once the response is LOADING / DONE;
// neither can `timeout` for the former. (Allowed in a worker.)
const inDocument = () => !realmHooks.isWorker;
const XHR_PREFIX = (member) => `Failed to execute '${member}' on 'XMLHttpRequest': `;
export const XMLHttpRequest = defineXMLHttpRequest(XMLHttpRequestEventTarget, {
  construct(s) {
    // Its state (XHR §3), the engine's (`state`: the state machine, the request's method, URL and credentials, its flags,
    // the timeout, when it was sent, the response type, the override MIME type, the response's status and URL, its
    // open()s counted) — and the rest: the request's author headers and the Authorization its credentials answer a
    // challenge with, the timeout's timer, a blob: URL's bytes referenced at open(), the
    // response's headers (lowercased, combined, set-cookie dropped) and body (`body`: what it is read as, below) — its
    // text, the value `response` is and the document made of it as they are first read (`text`, `response`,
    // `responseXML`: undefined until then) — and the in-flight long poll / delayed delivery, or the body coming in parts
    // (`receive`).
    s.state = new dom.XhrBase();
    s.body = null;
    s.text = null;
    s.response = undefined;
    s.responseXML = undefined;
    s.upload = new XMLHttpRequestUpload(PLATFORM);
    s.headers = requestHeaderList();
    s.authChallenge = null;
    s.respHeaders = null;
    s.timeoutId = null;
    s.deliveryTimer = null;
    s.preloadTimer = null;
    s.blobSnapshot = null;
    s.asyncFetchHandle = 0;
    s.abortInWorker = null;
    s.receiving = null;
  },
  get_readyState: (o) => readyOf(xhrOf(o)),
  // open(method, url) is open(method, url, true) (XHR §3.5.1).
  open_method_url: (o, method, url) => open(o, method, url, true, null, null),
  open_method_url_async_username_password: (o, method, url, async, username, password) => open(o, method, url, async, username, password),
  setRequestHeader(o, name, value) {
    const x = xhrOf(o);
    if (readyOf(x) !== OPENED || field(x, X_SEND)) {
      throw new DOMException(XHR_PREFIX('setRequestHeader') + "The object's state must be OPENED.", 'InvalidStateError');
    }
    // (…a non-token name or a value with NUL / CR / LF a SyntaxError — the value's leading and trailing HTTP whitespace
    // stripped; a forbidden request-header dropped; a repeated name combined with ", ": the engine's list)
    const refused = headerListAppend(x.headers, name, value);
    if (refused === HEADER_BAD_NAME) {
      throw new DOMException(XHR_PREFIX('setRequestHeader') + `'${name}' is not a valid HTTP header field name.`, 'SyntaxError');
    }
    if (refused) {
      throw new DOMException(XHR_PREFIX('setRequestHeader') + `'${value}' is not a valid HTTP header field value.`, 'SyntaxError');
    }
  },
  get_timeout: (o) => field(xhrOf(o), X_TIMEOUT),
  // A changed timeout is measured against the send again: one already elapsed fires at once, a longer one extends it
  // (xmlhttprequest-timeout-overrides*).
  set_timeout(o, v) {
    const x = xhrOf(o);
    if (!dom.xhrSetTimeout(x.state, v, inDocument())) {
      throw new DOMException("Failed to set the 'timeout' property on 'XMLHttpRequest': Timeouts cannot be set for synchronous requests made from a document.", 'InvalidAccessError');
    }
    armTimeout(o, x);
  },
  get_withCredentials: (o) => field(xhrOf(o), X_WITH_CREDENTIALS),
  // (…only while UNSENT or OPENED with the send flag unset — loadstart-and-state sets it during loadstart)
  set_withCredentials(o, v) {
    if (!dom.xhrSetWithCredentials(xhrOf(o).state, v)) {
      throw new DOMException("Failed to set the 'withCredentials' property on 'XMLHttpRequest': The value may only be set if the object's state is UNSENT or OPENED.", 'InvalidStateError');
    }
  },
  send: (o, body) => send(o, body),
  abort: (o) => abort(o),
  get_responseURL: (o) => field(xhrOf(o), X_RESPONSE_URL),
  get_status: (o) => field(xhrOf(o), X_STATUS),
  get_statusText: (o) => field(xhrOf(o), X_STATUS_TEXT),
  getResponseHeader: (o, name) => headerListGet(xhrOf(o).respHeaders, name),
  // (…Fetch "sort and combine", then by the names byte-uppercased, each "name: value\r\n": the engine's)
  getAllResponseHeaders: (o) => headerListText(xhrOf(o).respHeaders),
  // The override MIME type: the final MIME type (which decides responseXML) and, its charset given, the final encoding
  // — over the response's Content-Type. It survives open(); only once the response is LOADING / DONE does it throw
  // (overridemimetype-done-state).
  overrideMimeType(o, mime) {
    if (!dom.xhrOverrideMimeType(xhrOf(o).state, mime)) {
      throw new DOMException(XHR_PREFIX('overrideMimeType') + 'MimeType cannot be overridden because the state is DONE.', 'InvalidStateError');
    }
  },
  get_responseType: (o) => responseTypeOf(xhrOf(o)),
  // (…'document' ignored where the global is no Window: a worker has no document response)
  set_responseType(o, v) {
    const refused = dom.xhrSetResponseType(xhrOf(o).state, v, inDocument());
    if (refused === 1) {
      throw new DOMException("Failed to set the 'responseType' property on 'XMLHttpRequest': the response type cannot be set if the object's state is LOADING or DONE.", 'InvalidStateError');
    }
    if (refused === 2) {
      throw new DOMException("Failed to set the 'responseType' property on 'XMLHttpRequest': the response type cannot be changed for synchronous requests made from a document.", 'InvalidAccessError');
    }
  },
  // The `response` getter (XHR §3.6.9): the text response for responseType '' or 'text' — '' until the body arrives,
  // LOADING or DONE — else null until DONE, then the response object of the responseType it has then (which LOADING
  // fixes: the setter throws from there), made as it is first read.
  get_response(o) {
    const x = xhrOf(o);
    const responseType = responseTypeOf(x), ready = readyOf(x);
    if (responseType === '' || responseType === 'text') return ready === LOADING || ready === DONE ? textResponse(x, responseType) : '';
    if (ready !== DONE) return null;
    if (x.response === undefined) x.response = responseType === 'document' ? documentResponse(x, responseType) : responseObject(x, responseType);
    return x.response;
  },
  // (…only for responseType '' or 'text' — responsexml-non-document-types — and '' until the body arrives: LOADING or
  // DONE, responseText-status)
  get_responseText(o) {
    const x = xhrOf(o);
    const responseType = responseTypeOf(x);
    if (responseType !== '' && responseType !== 'text') {
      throw new DOMException("Failed to read the 'responseText' property from 'XMLHttpRequest': the value is only accessible if the object's 'responseType' is '' or 'text' (was '" + responseType + "').", 'InvalidStateError');
    }
    const ready = readyOf(x);
    return ready === LOADING || ready === DONE ? textResponse(x, responseType) : '';
  },
  // (…only for responseType '' or 'document', and null until DONE — abort-during-loading reads it at LOADING)
  get_responseXML(o) {
    const x = xhrOf(o);
    const responseType = responseTypeOf(x);
    if (responseType !== '' && responseType !== 'document') {
      throw new DOMException("Failed to read the 'responseXML' property from 'XMLHttpRequest': the value is only accessible if the object's 'responseType' is '' or 'document' (was '" + responseType + "').", 'InvalidStateError');
    }
    return readyOf(x) === DONE ? documentResponse(x, responseType) : null;
  },
  installEventHandlers: installEventHandlerAttrs
});

// What remains of the timeout since send(), on the virtual clock — Infinity for none: one timeout for the whole fetch,
// every hop of it and a network leg after a service worker's fall-through. The model's time alone — a synchronous
// request's wait moves that clock by the worker's answer's time and its server's counted sleeps — never the app's real
// time, which would time a request out by how fast this machine runs its server.
// (…an asynchronous one's counted as the timer that ends it is, from where a message has led the event loop)
const timeoutClock = (x) => (field(x, X_ASYNC) ? eventLoopNow() : virtualNow());
function timeoutLeft(x) {
  const timeout = field(x, X_TIMEOUT);
  if (timeout <= 0) return Infinity;
  const now = timeoutClock(x);
  const sendStart = field(x, X_SEND_START);
  return timeout - (sendStart !== null ? now - sendStart : 0);
}
// (Re)arm the timeout timer for what remains of it since send() — 0, the next task, where it has passed.
function armTimeout(o, x) {
  clearTimer(x, 'timeoutId');
  if (!field(x, X_ASYNC) || field(x, X_TIMEOUT) <= 0 || !field(x, X_SEND) || readyOf(x) === DONE) return;
  const generation = field(x, X_GENERATION);
  if (!current(x, generation)) return;
  const remaining = mathMax(0, timeoutLeft(x));
  x.timeoutId = realmHooks.setTimeout(() => {
    if (readyOf(x) === DONE || !current(x, generation)) return;
    terminate(o, x, EV_TIMEOUT);
  }, remaining);
}
// Whether the send of the open() counted `generation` is still this XHR's: not aborted, nor its XHR opened again — from
// a handler of its own events too, after which it fires none on the request opened anew.
const current = (x, generation) => dom.xhrCurrent(x.state, generation);
function clearTimer(x, key) {
  if (x[key] != null) {
    try { realmHooks.clearTimeout(x[key]); } catch (_) {}
    x[key] = null;
  }
}
// The fetch under way, of `url`, cancelled: a held long poll's (`rack_fetch_async`), one whose response lands later or whose body
// is coming, a service worker's told of it — and its entry filed where the network had it: a network error's, as Fetch's "fetch
// response handover" reports one's timing (Chrome 159 and Firefox 162 part on one cancelled before it went out), or, its head in,
// the response's, of what had come (Firefox's; Chrome's has no bytes).
function cancelFetch(x, url = field(x, X_URL)) {
  const landing = x.deliveryTimer !== null, held = x.asyncFetchHandle !== 0, receiving = x.receiving;
  x.receiving = null;
  clearTimer(x, 'deliveryTimer');
  // (…a preload's its link's still)
  clearTimer(x, 'preloadTimer');
  if (x.abortInWorker !== null) {
    x.abortInWorker();
    x.abortInWorker = null;
  }
  if (x.asyncFetchHandle && typeof hostObject.rackFetchAsyncAbort === 'function') {
    try { hostObject.rackFetchAsyncAbort(x.asyncFetchHandle); } catch (_) {}
    longPolls.delete(x.asyncFetchHandle);
    x.asyncFetchHandle = 0;
  }
  if (receiving !== null) {
    clearTimer(receiving, 'timer');
    recordEntry(x, receiving.facts(receiving.come), receiving.leg, url);
  } else if (landing || held) {
    recordEntry(x, { answer: { blocked: true } }, undefined, url);
  }
}

// XHR "open()" (§3.5.1), its arguments converted: its checks of the method and the URL, the request URL resolved against
// the API base URL in the document's encoding, its fragment apart, and the synchronous-from-a-document check — the
// engine's (xhr_state.rs `xhrOpen`), each before any state changes, so a bad open() leaves the object untouched.
function open(o, method, url, async, username, password) {
  const x = xhrOf(o);
  const doc = globalThis.document;
  // (…none in a document no longer fully active — a removed frame's, whose fetch would never be answered: XHR open()
  // step 1, open-url-multi-window-6)
  if (doc && !dom.documentFullyActive()) {
    throw new DOMException(XHR_PREFIX('open') + 'The document is not fully active.', 'InvalidStateError');
  }
  const apiBase = (doc && documentBaseURL(doc)) || realmURL();
  const before = field(x, X_URL);
  const opened = dom.xhrOpen(x.state, method, url, async, inDocument(), username, password, apiBase, doc ? documentEncoding(doc) : null);
  if (opened < 0) {
    throw new DOMException(XHR_PREFIX('open') + 'Synchronous requests from a document must not set a responseType or a timeout.', 'InvalidAccessError');
  }
  // The fetch in flight terminated — its timers, a held long poll — and anything it still queued made stale; the request
  // and the response reset: a reused XHR does not expose the prior response while OPENED again. Its username /
  // password, given, override the URL's userinfo (send-authentication); a blob: GET's bytes are referenced NOW, so a
  // revokeObjectURL before send() leaves it working.
  clearTimer(x, 'timeoutId');
  cancelFetch(x, before);
  objectAssign(x, {
    headers: requestHeaderList(), authChallenge: null
  });
  clearResponse(x);
  // (…of the URL as parsed: a `BLOB:` one's too)
  const parsedUrl = field(x, X_URL);
  x.blobSnapshot = field(x, X_METHOD) === 'GET' && schemeRoute(parsedUrl) === ROUTE_BLOB ? resolveBlobBytes(parsedUrl) : null;
  // (…OPENED, and readystatechange, only where it was not OPENED already — open-open-send / open-send-open)
  if (opened) fire(o, 'readystatechange');
}

// XHR "abort()" (§3.5.7): the request-error steps (DONE, abort, loadend) only for a request in flight — OPENED with the
// send flag set, HEADERS_RECEIVED or LOADING; before the send flag it changes no state (send-data-unexpected-tostring:
// abort() during the body's stringification). Then a DONE request goes back to UNSENT, its response the network
// error's — unless an abort / loadend handler opened it again (open-during-abort).
function abort(o) {
  const x = xhrOf(o);
  if (dom.xhrInFlight(x.state)) {
    terminate(o, x, EV_ABORT);
  } else {
    clearTimer(x, 'timeoutId');
    cancelFetch(x);
  }
  if (dom.xhrUnsend(x.state)) clearResponse(x);
}
// The network error's response: no body / headers (its status and status text the engine's to reset).
function clearResponse(x) {
  objectAssign(x, { body: null, text: null, response: undefined, responseXML: undefined, respHeaders: null });
}
// XHR "request error steps" for `event` (EV_ABORT, EV_TIMEOUT, EV_ERROR): the timers and a held long poll cancelled,
// the response the network error's, and the engine's phase of them (xhr_state.rs `xhrErrorSteps`: DONE at once, its
// readystatechange, the upload's `event` and loadend where one is still in progress — a body-less GET fires none,
// abort-after-send; an interrupted upload's precede the request's own, abort-during-upload — then the request's).
function terminate(o, x, event) {
  sending.delete(o);
  clearTimer(x, 'timeoutId');
  cancelFetch(x);
  const phase = dom.xhrErrorSteps(x.state, event);
  clearResponse(x);
  runPhase(o, x, phase);
}
// Open()'s credentials (which override the URL's userinfo), else the URL's userinfo, answer the server's 401 "Basic"
// challenge (transparent HTTP auth — the 401 is never exposed to script, the credentials cached for the protection
// space): the request goes out WITHOUT Authorization, the userinfo stripped from its URL, the credentials riding an
// author-unforgeable `x-csim-*` marker. A setRequestHeader('Authorization') is sent as it is, and wins.
function applyCredentials(x) {
  // (…open()'s, else the URL's, which leave its URL: the engine's, xhr_state.rs `xhrCredentials`)
  const credentials = dom.xhrCredentials(x.state, realmURL() || null);
  if (credentials === null || headerListGet(x.headers, 'authorization') != null) return;
  x.authChallenge = credentials;
}

// XHR "send()" (§3.5.6), `body` converted (a Document or XMLHttpRequestBodyInit — a value of neither stringified by its
// union BEFORE these steps, so a toString() that re-enters this XHR takes effect before the state check:
// send-data-unexpected-tostring).
// The realm's requests in flight, each by the generation of its send: what its document aborted cancels (HTML "abort a
// document") — none delivered from then on — their request error steps a task after it, an `abort` (Chrome and Firefox)…
const sending = new InternalMap();
realmHooks.abortXhrRequests = () => {
  cancelSending(() => true, (o, x, generation) => {
    realmHooks.setTimeout(() => { if (current(x, generation) && dom.xhrInFlight(x.state)) terminate(o, x, EV_ABORT); }, 0);
  });
  sending.clear();
};
// …or, its document gone, those whose body is coming: a network error at once, which nothing is told of. (…one with no response
// yet errs as that comes: WPT xhr/open-url-multi-window-4.htm)
realmHooks.endXhrRequests = () => cancelSending((x) => x.receiving !== null, (o, x) => {
  sending.delete(o);
  dom.xhrErrorSteps(x.state, EV_ABORT);
  clearResponse(x);
});
function cancelSending(which, end) {
  for (let i = 0, list = entriesOf(sending); i < list.length; i++) {
    const pair = list[i];
    const o = pair[0], generation = pair[1];
    const x = xhrOf(o);
    if (!current(x, generation) || !dom.xhrInFlight(x.state) || !which(x)) continue;
    clearTimer(x, 'timeoutId');
    cancelFetch(x);
    end(o, x, generation);
  }
}
function send(o, body) {
  const x = xhrOf(o);
  setField(x, X_TIMING_START, realmHooks.performanceNow());
  // (…its upload listener flag set where its upload object has a listener: the request's use-CORS-preflight flag, a
  // preflight before any request to another origin — XHR send() step 4, whatever the request's method and headers)
  const generation = dom.xhrSend(x.state, hasEventListeners(x.upload));
  if (generation < 0) {
    throw new DOMException(XHR_PREFIX('send') + "The object's state must be OPENED.", 'InvalidStateError');
  }
  if (field(x, X_ASYNC)) sending.set(o, generation);
  applyCredentials(x);
  const method = field(x, X_METHOD), async = field(x, X_ASYNC);
  // A GET / HEAD has no body: it neither reaches the wire nor fires upload progress (send-entity-body-get-head).
  if (method === 'GET' || method === 'HEAD') body = null;
  // The body extracted NOW (send's "extract a body"): a Document / FormData / URLSearchParams serialized and its
  // Content-Type / charset settled at send(), so a later mutation of the live object can't change what is sent
  // (send-entity-body-document-bogus mutates the same Document between async sends).
  const reqBody = body != null ? serializeBody(x, body) : null;
  // Upload events fire for a NON-EMPTY body alone: send(null) / send('') / a dropped GET body fire none
  // (send-entity-body-none / -empty / -get-head). Its size is the bytes on the wire: the serialized body's — a text one's
  // (a string, a Document, a URLSearchParams) in UTF-8, as it is sent.
  const total = reqBody === null || reqBody === UNREADABLE ? 0 : typeof reqBody === 'string' ? utf8Length(reqBody) : byteLengthOf(reqBody);
  const hasUpload = total > 0;
  // An upload is in progress (upload-complete flag unset) from send() until the body is transmitted — until the fetch
  // runs; a same-tick abort() before then fires the upload's error events. An async send fires the XHR's loadstart
  // (0/0) SYNCHRONOUSLY — before a same-tick abort()'s events (abort-after-send) and the upload's loadstart
  // (loadstart-and-state, send-redirect-post-upload); a loadstart handler may abort() between them. A synchronous send
  // fires neither (it goes straight to DONE → load → loadend; send-sync-no-response-event-order).
  setField(x, X_UPLOAD_ACTIVE, hasUpload);
  setField(x, X_UPLOAD_TOTAL, hasUpload ? total : 0);
  if (async) {
    runPhase(o, x, dom.xhrLoadstarts(x.state));
    if (!current(x, generation)) return;
  }
  const run = () => { if (current(x, generation) && (!async || sending.get(o) === generation)) doFetch(o, x, reqBody); };
  // (…parked while the driver holds uploads: `slowUploads`)
  if (slowUploads !== null && body != null && (method === 'POST' || method === 'PUT' || method === 'PATCH')) {
    slowUploads[slowUploads.length] = run;
    return;
  }
  // (…the timeout counted from here, the send: a response its server took longer than it over — `slept` — loses the race)
  setField(x, X_SEND_START, timeoutClock(x));
  if (async) {
    // (…a Content Security Policy violation of its request this call's, where a policy may find one: csp.rs `asking_place`)
    const place = dom.cspAskingPlace(field(x, X_URL));
    realmHooks.queueNetworkTask(place === undefined ? run : () => {
      dom.cspAskedFrom(place);
      try { run(); } finally { dom.cspAskedFrom(undefined); }
    }, 0);
    armTimeout(o, x);
  } else {
    run();
  }
}
// The body serialized, and the author Content-Type's charset forced to UTF-8 for a UTF-8-encoded text body (a string,
// a Document, a URLSearchParams) — a Blob's opaque bytes and a FormData's multipart keep the author type as it is.
// (…`UNREADABLE` for one that cannot be made — a picked file's bytes, gone from the disk or changed there: the request
// a network error)
const UNREADABLE = { __proto__: null };
function serializeBody(x, body) {
  let serialized;
  try { serialized = serializeRequestBody(body, true); } catch (e) { if (unreadableFile(e)) return UNREADABLE; throw e; }
  const { body: out, type, charsetFixable } = serialized;
  const authored = headerListGet(x.headers, 'content-type');
  if (authored === null && type !== null) headerListAppend(x.headers, 'Content-Type', type);
  const utf8 = authored !== null && charsetFixable ? utf8ContentType(authored) : null;
  if (utf8 !== null) headerListSet(x.headers, 'Content-Type', utf8);
  return out;
}
// The fetch of a sent request: `reqBody` its body serialized at send() (a string, a Uint8Array or null). The timeout
// armed at send() stays live, to race a delayed delivery; the request's completion clears it. (…the upload's completion
// events fired from the fetch's OUTCOME, not optimistically: the Rack call buffers the whole body, but whether it
// succeeded — progress / load / loadend — or hit a network error — error / loadend — is known only once it returns:
// send-network-error-async-events)
function doFetch(o, x, reqBody) {
  const generation = field(x, X_GENERATION);
  if (reqBody === UNREADABLE) { completeWith(o, x, null); return; }
  // The request as Fetch takes it — the engine's (fetch-request.js `describeRequest`: mode "cors", its credentials mode
  // its `withCredentials`', its default headers, its client's referrer source and policy, the credentials open() brought
  // under the host's marker) — and the leg that answers it: a preload its document has (none for one of credentials
  // open() gave it, its URL's userinfo then: a URL no preload is of) — the response the preload had, no worker's or
  // network's, and no Resource Timing entry of its own — a scheme's processor, a network error, the controlling service
  // worker or the network.
  const { route, request, worker, preloaded, wait, controller } = describeRequest(x.state, x.headers, x.authChallenge);
  if (route === ROUTE_PRELOADED) {
    // (…as late as the preload's response is in, as the network's)
    if (wait > 0) {
      if (field(x, X_ASYNC)) {
        x.preloadTimer = realmHooks.queueNetworkTask(() => { x.preloadTimer = null; completeWith(o, x, preloaded); }, wait);
        return;
      }
      waitedInside(x, wait);
    }
    completeWith(o, x, preloaded);
    return;
  }
  if (route === ROUTE_DATA || route === ROUTE_BLOB) {
    // (…a blob: URL's of the bytes open() referenced for a GET — another method, a revoked URL or one with an appended
    // query or path a network error, the async request's error event, the sync one's NetworkError — a single byte range
    // honoured (blob-range); its bytes decoded and its events fired as a network response's. A blob: request never has an
    // upload in progress: its GET body was dropped.)
    completeWith(o, x, schemeResponse(route, request, x.blobSnapshot, headerListGet(x.headers, 'range')));
    return;
  }
  // (…a network error the request error steps', its upload's error and loadend among them — an asynchronous request's a
  // task of its own, behind the one that reports what refused it: Fetch's "process response")
  if (route === ROUTE_REFUSED) {
    if (field(x, X_ASYNC)) realmHooks.queueNetworkTask(() => { if (current(x, generation)) completeWith(o, x, null); }, 0);
    else completeWith(o, x, null);
    return;
  }
  if (route !== ROUTE_SERVICE_WORKER) { networkFetch(o, x, request, reqBody); return; }
  // XHR over a service worker: a controlled client's request goes to the controlling worker's `fetch` event first, like
  // fetch()'s — hop by hop (sw-client.js `swFetchChain`), a synchronous one's too, its answer awaited in place (Handle
  // Fetch is the request's whatever send() waits on); a fall-through goes to the network for its hop (with upload
  // progress), a response completes it — with no upload progress (nothing went over the wire).
  x.abortInWorker = swFetchChain(controller, request, worker, reqBody, {
    alive: () => current(x, generation),
    network: (hop, hopBody, leg) => networkFetch(o, x, hop, hopBody, leg),
    fail: (_reason, leg) => {
      if (leg) recordEntry(x, { answer: { blocked: true } }, leg);
      completeWith(o, x, null);
    },
    // (…a synchronous one's timeout, the worker's time past it before it answered)
    timeout: () => syncTimedOut(x),
    // (…its Resource Timing entry the worker's answer's, as every worker-answered request's)
    done: (swResp, hops, hopUrl, leg) => {
      setField(x, X_UPLOAD_ACTIVE, false);
      const complete = (resp, answer) => {
        recordEntry(x, { answer }, leg);
        completeWith(o, x, resp);
      };
      if (!swResp.bodyStream) { complete(swResp, workerAnswerFacts(swResp, undefined, hops, hopUrl)); return; }
      // (…a streamed one part by part, as the network's of a slow server — the stream cancelled where the request is given
      // up on before its end, a body cut short where it errors)
      const receiving = receive(o, x, swResp, leg, (size) => ({ answer: { ...workerAnswerFacts(swResp, undefined, hops, hopUrl), size } }));
      if (receiving === null) { promiseThen(swResp.bodyStream.cancel(), undefined, () => {}); return; }
      let bytes = new Uint8Array(256);
      const drain = {
        reader: null,
        came(chunk) {
          const from = receiving.come, to = from + chunk.length;
          if (to > bytes.length) {
            const grown = new Uint8Array(mathMax(to, bytes.length * 2));
            typedArraySet(grown, bytes);
            bytes = grown;
          }
          typedArraySet(bytes, chunk, from);
          receiving.part(typedArraySubarray(bytes, 0, to));
        }
      };
      collectBodyStream(swResp.bodyStream, () => receiving.end(false), () => receiving.end(true), drain);
      x.abortInWorker = () => { promiseThen(drain.reader.cancel(), undefined, () => {}); };
    }
  }, !field(x, X_ASYNC), () => timeoutLeft(x));
}
// Its Resource Timing entry, of what answered it (`facts`: performance.js `recordResourceTiming`), `leg` its time with a
// service worker it was offered to (sw-client.js `swFetchChain`).
function recordEntry(x, facts, leg, url = field(x, X_URL)) {
  realmHooks.recordResource({ name: url, kind: J_XHR, startTime: field(x, X_TIMING_START), worker: leg, ...facts });
}
// …the network's fetch of it, `request` as the engine described it — or, after a service worker answered the hops
// before with redirects, the request at the hop it fell through on (sw-client.js `swFetchChain`), the response then a
// redirected one (its Resource Timing entry the request's, at that final URL). A hop past the first carries the upload on
// to the network, which reports it.
function networkFetch(o, x, request, reqBody, leg) {
  const async = field(x, X_ASYNC);
  let resp;
  // (…the real time its server's sleeps took none of its script's: the virtual time they come to is `slept`, below —
  // `agentExcuse`)
  const excused = (r) => {
    if (r && r.slept > 0) dom.agentExcuse(r.slept);
    return r;
  };
  try {
    if (async && typeof hostObject.rackFetchAsync === 'function') {
      // An ASYNC request's Rack call is offered `rack.hijack`, as a server offers every request one: an app that takes it
      // — a long poll held open until something publishes through it, Discourse MessageBus's — parks the request until it
      // writes; one that does not answers as any other.
      resp = excused(hostObject.rackFetchAsync(request, reqBody));
      if (resp && typeof resp.handle === 'number' && resp.handle > 0) {
        x.asyncFetchHandle = resp.handle;
        longPolls.set(resp.handle, o);
        // (…the body sent once the connection is parked: the upload complete now, so an abort during the held response
        // fires no upload error)
        runPhase(o, x, dom.xhrUploadSent(x.state));
        return;
      }
    } else {
      // (…a synchronous one's send() waiting on the server, which is the host's time, not its script's: `hostWait`)
      resp = async ? excused(hostObject.rackFetch(request, reqBody)) : hostWait(() => excused(hostObject.rackFetch(request, reqBody)));
    }
  } catch (_) { resp = null; }
  // (…its Resource Timing entry filed as the response is in)
  const complete = () => {
    recordEntry(x, { resp }, leg);
    completeWith(o, x, resp);
  };
  // The time its server took — its sleeps, which the host counts rather than runs on the event loop (`slept`:
  // Browser#realm_fetch_request, #rack_fetch_async) — is virtual time the response comes in after: an ASYNC request's delivery deferred
  // that many virtual ms, so a shorter `timeout` (virtual too) fires first; a SYNCHRONOUS one decides the race here — a
  // delay at least the timeout throws TimeoutError, no events (xmlhttprequest-timeout-worker-synconworker).
  const delayMs = resp ? resp.slept ?? 0 : 0;
  if (delayMs > 0) {
    if (async) {
      // (…its head where its server slept over the body too, which comes after it part by part)
      const parts = comesInParts(resp);
      x.deliveryTimer = realmHooks.queueNetworkTask(() => {
        x.deliveryTimer = null;
        if (!parts) { complete(); return; }
        const receiving = receive(o, x, resp, leg, (size) => ({ resp: { ...resp, bytes: size, encoded: size } }));
        if (receiving !== null) tellParts(resp, receiving.goesOn, receiving.part, receiving.end);
      }, parts ? resp.paced[0] : delayMs);
      return;
    }
    waitedInside(x, delayMs);
  }
  complete();
}
// A synchronous request's script waited `ms` out inside send(), its clock on by it, the preloads that came in meanwhile its
// document's — their cookies, their timing entries — or timed out.
function waitedInside(x, ms) {
  if (ms >= timeoutLeft(x)) syncTimedOut(x);
  hostSteps.clockMovedBy(ms);
  dom.preloadsIn();
}
// A synchronous request timed out: the request error steps, as a body cut short takes them (`bodyError`), and send()'s
// TimeoutError, no events.
function syncTimedOut(x) {
  dom.xhrTerminate(x.state);
  clearResponse(x);
  throw new DOMException(XHR_PREFIX('send') + 'The request timed out.', 'TimeoutError');
}
// The response `resp` (a rack response hash, or null: a network error) delivered — XHR "process response" and the
// events after it, the engine's phase of them (xhr_state.rs `xhrRespond`): for a network error the request error steps'
// DONE, error and loadend, an interrupted upload's error and loadend between (send-network-error-async-events), a
// synchronous one's NetworkError from send() with none; for a response the upload's progress, load and loadend (the body
// fully sent: loadstart-and-state, send-redirect-post-upload), then its facts kept, HEADERS_RECEIVED, LOADING where
// BYTES arrived (a binary or BOM-only body decoding to '' still does — send-no-response-event-order), one `progress`
// of the whole buffered body (a caller reading `responseText` as it streams sees the data first: Discourse
// MessageBus's chunked-frame parser), then DONE, load and loadend — a synchronous request's straight to DONE
// (abort-during-done sync: [1, 4]), with no progress (sync-no-progress). A handler may abort() or open() again
// mid-way (the cancel-on-upload-complete pattern, abort-during-headers-received / -loading), its own events then
// standing.
function completeWith(o, x, resp) {
  sending.delete(o);
  if (!current(x, field(x, X_GENERATION))) return;
  // (…none for a request of a document no longer fully active — its frame removed: its fetch group terminated, the
  // fetch a network error (Fetch "fetch groups"; WPT open-url-multi-window-4))
  if (resp && !dom.documentFullyActive()) resp = null;
  const async = field(x, X_ASYNC);
  // (…the request done: the still-armed timeout cancelled, so it fires not after DONE)
  clearTimer(x, 'timeoutId');
  // (…the body as it is read — `textResponse`, `responseObject`, `documentResponse`: its raw bytes where they came, a
  // Uint8Array — all but an ASCII text body's (response_wire.rs gates `body_bytes`); else its text, already
  // the UTF-8 decode)
  const bytes = resp && resp.body_bytes ? resp.body_bytes : null;
  const text = !resp || resp.body == null ? '' : String(resp.body);
  const phase = dom.xhrRespond(x.state, !!resp, (bytes ?? text).length > 0, !!(resp && resp.body_error));
  if (phase === 0) throw new DOMException(XHR_PREFIX('send') + 'Failed to load.', 'NetworkError');
  runPhase(o, x, phase, {
    respond() {
      takeHead(x, resp, text, bytes);
      return arrived(x);
    },
    // (…a body the network cut short — its Content-Length not reached — the response a network error once what came is
    // in: XHR "process response body" failing)
    bodyError() {
      if (async) return terminate(o, x, EV_ERROR);
      dom.xhrTerminate(x.state);
      clearResponse(x);
      throw new DOMException(XHR_PREFIX('send') + 'Failed to load.', 'NetworkError');
    }
  });
}
// The facts of the response `resp` kept, its body — what has come of it — `bytes`, or `text`.
function takeHead(x, resp, text, bytes) {
  setField(x, X_STATUS, resp.status || 200);
  setField(x, X_STATUS_TEXT, resp.statusText || '');
  // (…the response's URL — a redirect's Location fragment its own, else the request's — which a document response
  // takes; `responseURL` the same without its fragment)
  const url = resp.url || field(x, X_URL);
  const at = stringIndexOf(url, '#');
  setField(x, X_RESPONSE_URL, at < 0 ? url : stringSlice(url, 0, at));
  // The response's header list, minus the forbidden response-header names getResponseHeader /
  // getAllResponseHeaders never reveal (getresponseheader-cookies).
  x.respHeaders = filteredHeaderList(resp.headers);
  x.body = { text, bytes, partial: false, url: at < 0 ? url + field(x, X_FRAGMENT) : url, final: null };
}
// The progress values of what has come of the response: `loaded` the body's BYTES — its raw ones', or on the UTF-8 fast path
// its text's UTF-8 length, not the decoded characters — of the length its Content-Length gives (Fetch "extract a length",
// the engine's: 0 where it gives none), computable where that is not 0 — a chunked body without one
// (firing-events-http-no-content-length) and an explicit `Content-Length: 0` (send-no-response-event-order) not.
function arrived(x) {
  const { bytes, text } = x.body;
  const total = dom.headersContentLength(x.respHeaders) ?? 0;
  return { __proto__: null, loaded: bytes !== null ? bytes.length : utf8Length(text), total, lengthComputable: total > 0 };
}
// The response `resp` of an asynchronous request as its head has come, its body to come in parts (XHR "process response"):
// HEADERS_RECEIVED now — and what its body's `part`s, each given all the bytes that have come, and its `end` (`cut` short or
// not) are told to while it `goesOn`; null where a handler ended it already. A part is told of by a readystatechange, LOADING,
// and a progress, but no sooner than 50 ms after the one before ("if not roughly 50ms have passed since these steps were last
// invoked, then return"), what came meanwhile told of then; and the end by a progress alone, only where something came
// since the last, or nothing at all did — Chrome 159 and Firefox 162, where the text's "handle response end-of-body" fires one
// whatever — and none where it was cut short. `facts` its Resource Timing entry's, by the size of what came.
const PROGRESS_INTERVAL_MS = 50;
function receive(o, x, resp, leg, facts) {
  const generation = field(x, X_GENERATION);
  if (!current(x, generation)) return null;
  let told = -1, toldAt = -PROGRESS_INTERVAL_MS;
  const receiving = { come: 0, timer: null, leg, facts, goesOn: () => x.receiving === receiving && current(x, generation), part, end };
  const tell = (parts = true) => {
    const came = parts && receiving.come > mathMax(told, 0);
    told = receiving.come;
    toldAt = virtualNow();
    runPhase(o, x, dom.xhrPart(x.state, came), null, arrived(x));
  };
  function part(bytes) {
    if (!receiving.goesOn() || bytes.length === receiving.come) return;
    receiving.come = bytes.length;
    x.body.bytes = bytes;
    x.text = null;
    const wait = toldAt + PROGRESS_INTERVAL_MS - virtualNow();
    if (wait <= 0) tell();
    else receiving.timer ??= realmHooks.setTimeout(() => { receiving.timer = null; if (receiving.goesOn()) tell(); }, wait);
  }
  function end(cut) {
    if (!receiving.goesOn()) return;
    clearTimer(receiving, 'timer');
    x.receiving = null;
    x.abortInWorker = null;
    sending.delete(o);
    clearTimer(x, 'timeoutId');
    recordEntry(x, facts(receiving.come), leg);
    if (!cut && told < receiving.come) tell(false);
    if (!current(x, generation)) return;
    x.body.partial = false;
    x.text = null;
    runPhase(o, x, dom.xhrEnd(x.state, cut), { bodyError: () => terminate(o, x, EV_ERROR) }, arrived(x));
  }
  x.receiving = receiving;
  runPhase(o, x, dom.xhrHead(x.state), {
    respond() {
      takeHead(x, resp, '', new Uint8Array(0));
      x.body.partial = true;
      return null;
    }
  });
  return receiving.goesOn() ? receiving : null;
}

// "Get a final MIME type" and "get a final encoding", as the body is first read — the engine's (xhr_state.rs `xhrFinal`):
// the type, whether it is an XML MIME type, the encoding's label, whether it has a document response. Made once: the
// response type is fixed by the time it is read (LOADING).
function finalOf(x) {
  const b = x.body;
  if (b.final === null) {
    const f = dom.xhrFinal(x.state, headerListGet(x.respHeaders, 'content-type') || '');
    b.final = { mime: f[0], isXml: f[1], label: f[2], isDocument: f[3], asciiText: f[4], blobType: f[5] };
  }
  return b.final;
}
// "Get a text response": the raw bytes decoded in the final encoding — its label, (the default responseType reading
// XML) its XML declaration's, UTF-8 — a BOM over all; else the body already IS the text, where its encoding reads ASCII as ASCII
// (UTF-16 doesn't). Made once of what has come: the response type is fixed by the time it is read (LOADING).
function textResponse(x, responseType) {
  const b = x.body;
  if (!b) return '';
  if (x.text === null) {
    const f = finalOf(x);
    x.text = b.bytes === null && f.asciiText ? b.text
      : decodeResponseBytes(b.bytes ?? dom.utf8Encode(b.text), f.label ?? (responseType === '' && f.isXml ? decodeAsDocument(b.bytes, f.mime, null)[1] : null), b.partial);
  }
  return x.text;
}
// The response object of an arraybuffer / blob / json response type, of the raw bytes — or the text's UTF-8 where it came
// as ASCII text alone — with no text response decoded for it: an arraybuffer's an exact buffer of them, a blob's of the
// final MIME type, an override with its parameters (text/xml for an absent one, not octet-stream: overridemimetype-blob), a json's "parse JSON from bytes"
// — their UTF-8 decode whatever the charset, so a UTF-16 body is null — and null for an empty body.
function responseObject(x, responseType) {
  const b = x.body;
  if (!b) return null;
  if (responseType === 'json') {
    const s = b.bytes !== null ? dom.textDecode('UTF-8', b.bytes, false, false) : b.text;
    try { return s ? jsonParse(s) : null; }
    catch (_) { return null; }
  }
  const bytes = b.bytes ?? dom.utf8Encode(b.text);
  return responseType === 'arraybuffer' ? exactBuffer(bytes) : new Blob([bytes], {type: finalOf(x).blobType});
}
// XHR "document response": built where it has one (`finalOf`), as it is first read. A non-well-formed XML parse — a
// <parsererror> root, or none for an empty body — is null; its encoding the one it was decoded in; its URL the response's,
// its content type the final MIME type ("set a document response"). (DOMParser converts no declarative shadow root — the
// XHR behaviour the opt-in test asserts.)
function documentResponse(x, responseType) {
  if (x.responseXML !== undefined) return x.responseXML;
  const b = x.body, f = b && finalOf(x);
  x.responseXML = null;
  if (f?.isDocument) {
    try {
      const decoded = decodeAsDocument(b.bytes || dom.utf8Encode(textResponse(x, responseType)), f.mime, f.label);
      const doc = parseDocument(decoded[0], f.isXml, f.mime, b.url);
      setEncoding(doc, decoded[1]);
      const de = documentElementOf(doc);
      x.responseXML = f.isXml && (!de || namespaceOf(de) === PARSERERROR_NS) ? null : doc;
    } catch (_) {}
  }
  return x.responseXML;
}


// The sends of a body the driver holds while a test watches an upload in progress (Browser#slow_uploads=, a CDP
// network throttle's stand-in: Discourse's `cdp.with_slow_upload`) — the composer's `isUploading` flag is set
// synchronously before send(), so parking the fetch keeps `#file-uploading` observable for the test's assertion — and
// sent as it lets them go. None while it holds none.
let slowUploads = null;
hostSteps.slowUploads = (on) => {
  if (on === true) {
    slowUploads ??= newList();
    return;
  }
  const held = slowUploads;
  slowUploads = null;
  if (held !== null) for (let i = 0; i < held.length; i++) { const fn = held[i]; fn(); }
};

// The held long polls, by their `rack_fetch_async` handle: Browser#settle drains the Ruby-side queue (immediate and
// background-read hijack responses alike) and hands the batch here, each delivered as any response is — the same
// readystatechange 2 / 3 / 4, progress, load and loadend.
const longPolls = new InternalMap();
hostSteps.deliverHijackedFetches = hostTask(function (responses) {
  if (!responses || !responses.length) return 0;
  let delivered = 0;
  // (…each `{handle, response}`, its response null for a network error)
  for (let i = 0; i < responses.length; i++) {
    const r = responses[i];
    const handle = r && r.handle | 0;
    const o = longPolls.get(handle);
    if (o === undefined) continue;
    longPolls.delete(handle);
    const x = xhrOf(o);
    x.asyncFetchHandle = 0;
    completeWith(o, x, r.response);
    delivered++;
  }
  return delivered;
});
