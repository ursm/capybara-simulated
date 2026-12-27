// Cache Storage API — `caches` (CacheStorage) + `Cache`, a WindowOrWorkerGlobalScope member, so a window realm's and
// every worker's and service worker's (all built from this same snapshot). The caches are the engine's
// (cache_storage.rs): one registry for the process, by the session's partition and the storage key, which a service
// worker and the client it controls share and a page reloaded finds again — the requests' matching too (URL, ignoreSearch,
// Vary: cache_matching.rs), over the entries as stored. The bindings keep the objects: a request is stored as the
// metadata it is rebuilt from, a response as its wire form, and only a matched entry's crosses back.
import { responseFromWire, serializeResponseWire, wireSize } from './response-wire.js';
import { getHeader, headerPairs, setHeadersGuard } from './headers.js';
import { Request, bodyUnusable, fetch, requestOf, responseBytes, responseOf } from './fetch.js';
import { defineCache, defineCacheStorage } from './generated/bindings.js';
import {
  PLATFORM,
  jsonParse,
  jsonStringify,
  pendingPromise,
  promiseAll,
  promiseThen,
  promiseThenChained,
  rejectedPromise,
  resolvedPromise,
  slotsOf
} from './webidl.js';
import { DOMException } from './dom-exception.js';
import { dom, hostObject, listFlat, listMap, objectFromList } from './engine.js';
import { objectEntries, objectFreeze } from './intrinsics.js';

// The storage key partitioning the store (realm_location.rs `storage_key`: the top-level site and the origin) — none for
// an opaque origin (a sandboxed-without-allow-same-origin iframe, a data: context), whose every operation `storageDenied`
// refuses. A worker's top-level site its owner's, a service worker's its registration's, so a service worker and its
// client share a partition.
function storageKey() {
  return dom.originStorageKey();
}
// …and the session's partition (the host's: one per driver session, IndexedDB's too) — every realm of the snapshot has
// the host's functions, so none falls back to a partition no session owns.
let sessionPartition = null;
function partition() {
  return (sessionPartition ??= hostObject.sessionPartition());
}

// An opaque origin has no storage key, so every CacheStorage operation is denied with a SecurityError. Returns the error
// to reject with, or null when storage is allowed.
function storageDenied() {
  return storageKey() === null
    ? new DOMException('The operation is insecure.', 'SecurityError')
    : null;
}

// A Cache method's `request` — a RequestInfo, which the bindings convert — as the request the algorithms read: a
// Request's own (any realm's, by its slots: the redirected-response tests fetch via frame.contentWindow.fetch, then
// cache in the top page), never what a page's own property on the object says; a URL string's a new Request's (a
// TypeError where it is none).
const requestSlots = (request) => requestOf(typeof request === 'string' ? new Request(request) : request);

// A header list flattened to a lowercase-keyed plain object (what a stored request's metadata holds)…
const headersObject = (headers) => objectFromList(headerPairs(headers));
// …and as the engine takes it (cache_matching.rs): a flat `[name, value, …]` list.
const flatHeaders = (headers) => listFlat(objectEntries(headers || {}));

// Reconstruct a stored request from its metadata (`entryOf`'s), restoring the navigation
// fields the public Request ctor can't carry (mode 'navigate' + destination / reload / history) so a cached navigation
// request survives keys() intact (cache-keys-attributes-for-service-worker). Its headers are immutable (§5.4.7: "a new
// associated Headers object whose guard is 'immutable'").
function requestFromMeta(meta) {
  const e = jsonParse(meta);
  const r = new Request(e.url, {method: e.method, headers: e.headers || {}});
  const s = requestOf(r);
  s.adopt(e);
  setHeadersGuard(s.headers, 'immutable');
  return r;
}

// A cache's slots: the numeric id of the storage it opened (not its name — a name can be re-mapped, but a handle stays
// bound to the storage it opened).
const cacheOf = (o) => slotsOf(o, 'Cache');
const newCache = (id) => new Cache(PLATFORM, id);

// The engine's query `op` of `cache` — a cache by its number, or for `cacheMatchNamed` by its name — for what the
// request `req` (its slots; none, every entry's) under `options` selects there (cache_storage.rs `Query`).
function query(op, cache, req, options) {
  if (req === undefined) return dom[op](partition(), storageKey(), cache);
  return dom[op](partition(), storageKey(), cache, req.url, flatHeaders(headersObject(req.headers)), req.method,
    options.ignoreSearch, options.ignoreVary, options.ignoreMethod);
}
const responseOfWire = (wire) => responseFromWire(jsonParse(wire));
// …the first response it selects, undefined where it selects none
function firstMatch(op, cache, req, options) {
  const wire = query(op, cache, req, options);
  return wire === undefined ? undefined : responseOfWire(wire);
}

// An operation's promise: what `fn` returns, or its error a rejection — a promise of the realm's own. (…never settled for
// a document no longer fully active: each operation settles its promise by a task queued on that document's event loop,
// which runs it no more — Chrome's and Firefox's, measured — and none of it done: what is done in parallel there asks
// the host, which went with the document)
function promised(fn) {
  if (!dom.documentFullyActive()) return pendingPromise();
  try {
    return resolvedPromise(fn());
  } catch (e) {
    return rejectedPromise(e);
  }
}

// An entry to store: the request `req` (its slots) and the Response `response` whose body is `bytes`, with its Vary.
// A navigation request's mode / destination / reload / history flags are part of the stored request and must survive
// keys() (only carried for navigations — an ordinary cache entry stays lean).
function entryOf(req, response, bytes, vary) {
  const meta = {url: req.url, method: req.method, headers: headersObject(req.headers), vary};
  if (req.mode === 'navigate') {
    meta.mode                = 'navigate';
    meta.destination         = req.destination;
    meta.isReloadNavigation  = req.isReloadNavigation;
    meta.isHistoryNavigation = req.isHistoryNavigation;
  }
  const wire = serializeResponseWire(response, bytes), text = jsonStringify(wire);
  return {meta, response: text, size: wireSize(wire, text)};
}

// Batch Cache Operations' "put" of each entry into the cache `id`, at once — every body already read, so none of them
// is stored where one fails: each in place of the entries its request matches, none where two of them are one request
// (an InvalidStateError of `op`) — the engine's (cache_storage.rs `cachePutAll`).
function storeEntries(id, entries, op) {
  const items = listMap(entries, ({meta, response, size}) => [meta.url, flatHeaders(meta.headers), meta.vary, jsonStringify(meta), response, size]);
  dom.cachePutAll(partition(), storageKey(), id, items, op);
}

// The Vary of `response` (its slots) — one `addAll` `fetched` — where it may be cached: a failed fetch's, a partial one
// or one whose Vary names `*` is a TypeError of `op`, the engine's (cache_matching.rs `response_refusal`), as is a key
// that is no http(s) GET request's (`key_refusal`).
function cacheableVary(rs, op, fetched = false) {
  const vary = getHeader(rs.headers, 'vary') || '';
  dom.cacheCheckResponse(op, fetched, rs.type, rs.status, vary);
  return vary;
}
const checkKey = (req, op) => dom.cacheCheckKey(op, req.url, req.method);

// Cache's addAll (and add, of one), §5.4.4: every Request given an http(s) GET one, then each a new Request fetched,
// each response an ok, non-partial one with no `Vary: *`, every body read — and the batch stored only once all are,
// with no two entries colliding (an InvalidStateError, nothing stored).
function addAll(id, requests, op) {
  return promised(() => {
    for (let i = 0; i < requests.length; i++) {
      const r = requests[i];
      if (typeof r !== 'string') checkKey(requestOf(r), op);
    }
    const reqs = listMap(requests, (r) => new Request(r));
    for (let i = 0; i < reqs.length; i++) { const r = reqs[i]; checkKey(requestOf(r), op); }
    const fetched = listMap(reqs, (r) => promiseThenChained(fetch(r), (resp) => {
      const vary = cacheableVary(responseOf(resp), op, true);
      return promiseThen(responseBytes(resp), (bytes) => entryOf(requestOf(r), resp, bytes, vary));
    }));
    return promiseThen(promiseAll(fetched), (entries) => storeEntries(id, entries, op));
  });
}

// Cache (Service Workers §5.4), generated from its IDL — made by the platform alone, a CacheStorage's `open`. The
// bindings convert a RequestInfo and the query options; every step reads a Request's and a Response's own state (their
// slots); the lists resolved are frozen (FrozenArray — Chrome resolves unfrozen ones).
const Cache = defineCache({
  init(slots, id) {
    slots.id = id;
  },
  match: (cache, request, options) => promised(() => firstMatch('cacheMatch', cacheOf(cache).id, requestSlots(request), options)),

  matchAll(cache, request, options) {
    return promised(() => {
      const req = request === undefined ? undefined : requestSlots(request);
      return objectFreeze(listMap(query('cacheMatchAll', cacheOf(cache).id, req, options), responseOfWire));
    });
  },

  add: (cache, request) => addAll(cacheOf(cache).id, [request], 'add'),

  addAll: (cache, requests) => addAll(cacheOf(cache).id, requests, 'addAll'),

  // §5.4.5: an http(s) GET request, a cacheable response whose body is neither disturbed nor locked — its body read,
  // then stored.
  put(cache, request, response) {
    return promised(() => {
      const req = requestSlots(request);
      checkKey(req, 'put');
      const rs = responseOf(response);
      const vary = cacheableVary(rs, 'put');
      if (bodyUnusable(rs)) throw new TypeError("Failed to execute 'put' on 'Cache': Response body is already used");
      const id = cacheOf(cache).id;
      // (…an opaque answer of a worker's stream stored with what renders it, its bytes all in: sw-client.js `swOpaqueStreams`)
      const body = () => responseBytes(response);
      const read = rs.raw?.opaque_rendered ? promiseThenChained(rs.raw.opaque_rendered, body) : body();
      return promiseThen(read, (bytes) => storeEntries(id, [entryOf(req, response, bytes, vary)], 'put'));
    });
  },

  delete: (cache, request, options) => promised(() => query('cacheRemove', cacheOf(cache).id, requestSlots(request), options)),

  keys(cache, request, options) {
    return promised(() => {
      const req = request === undefined ? undefined : requestSlots(request);
      return objectFreeze(listMap(query('cacheKeys', cacheOf(cache).id, req, options), requestFromMeta));
    });
  }
});

// CacheStorage (Service Workers §5.5), generated from its IDL — made by the platform alone, a global's `caches`. An
// opaque origin's every operation is a SecurityError (`storageDenied`).
// (…what an operation answers once storage is allowed)
function stored(fn) {
  return promised(() => {
    const denied = storageDenied();
    if (denied) throw denied;
    return fn(storageKey());
  });
}
// The first response `request` selects in the cache named `options.cacheName` where it names one — only when it exists,
// never creating it — else in every cache in creation order; undefined where none does.
const matchStored = (request, options) => firstMatch('cacheMatchNamed', options.cacheName, requestSlots(request), options);
// A Static Routing API `cache` source's response for `request` (ServiceWorker "Get Router Source Response"): the same
// query, of the engine's store and through none of the members a worker's script may replace — undefined where storage
// is denied too, and the request goes to the network.
export const routerCacheMatch = (request, cacheName) =>
  storageDenied() ? undefined : matchStored(request, { cacheName });

const CacheStorage = defineCacheStorage({
  match: (storage, request, options) => stored(() => matchStored(request, options)),

  has: (storage, name) => stored((key) => dom.cacheHas(partition(), key, name)),

  // The numeric cache id (the cache created if the name is unmapped), which the Cache binds to — so it survives a
  // later delete + re-open of the same name.
  open: (storage, name) => stored((key) => newCache(dom.cacheOpen(partition(), key, name))),

  delete: (storage, name) => stored((key) => dom.cacheDelete(partition(), key, name)),

  keys: (storage) => stored((key) => dom.cacheNames(partition(), key))
});

// WindowOrWorkerGlobalScope's `caches` (window.js, and a worker's scope).
export const caches = new CacheStorage(PLATFORM);
