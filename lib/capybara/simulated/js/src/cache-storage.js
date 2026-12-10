// Cache Storage API — `caches` (CacheStorage) + `Cache`, a WindowOrWorkerGlobalScope member, so a window realm's and
// every worker's and service worker's (all built from this same snapshot). The caches are the engine's
// (cache_storage.rs): one registry for the process, by the session's partition and the storage key, which a service
// worker and the client it controls share and a page reloaded finds again — the requests' matching too (URL, ignoreSearch,
// Vary: cache_matching.rs), over the entries as stored. The bindings keep the objects: a request is stored as the
// metadata it is rebuilt from, a response as its wire form, and only a matched entry's crosses back.
import { serializeResponseWire, responseFromWire } from './response-wire.js';
import { parseURL } from './url-parse.js';
import { getHeader, headerPairs, setHeadersGuard } from './headers.js';
import { Request, bodyUnusable, fetch, requestOf, responseBytes, responseOf } from './fetch.js';
import { defineCache, defineCacheStorage } from './generated/bindings.js';
import {
  PLATFORM,
  jsonParse,
  jsonStringify,
  promiseAll,
  promiseThen,
  promiseThenChained,
  rejectedPromise,
  resolvedPromise,
  slotsOf, exposeInterface
} from './webidl.js';
import { DOMException } from './dom-exception.js';
import {
  builtList, dom, hostObject, listFilter, listFlat, listMap, listPush, newList, objectFromList
} from './engine.js';
import { objectEntries, objectFreeze, reflectApply, stringSlice } from './intrinsics.js';
import { KEY_SCHEME, KEY_METHOD } from './generated/engine/cache_matching.js';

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

// Reconstruct a stored request from its metadata (an entry's `meta`, as `entryOf` stored it), restoring the navigation
// fields the public Request ctor can't carry (mode 'navigate' + destination / reload / history) so a cached navigation
// request survives keys() intact (cache-keys-attributes-for-service-worker). Its headers are immutable (§5.4.7: "a new
// associated Headers object whose guard is 'immutable'").
function requestFromMeta({ meta }) {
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

// The entries of the cache `id` that the request `req` (its slots) under `options` selects ("Query Cache", the engine's:
// cache_storage.rs `cacheSelect`), in stored order, each `{ id, meta }` — every entry where there is no request
// (matchAll / keys allow it), none for a request that is no GET without ignoreMethod. Shared by match / matchAll / keys /
// delete, and CacheStorage's match.
function selectEntries(id, req, options) {
  const flat = req === undefined
    ? dom.cacheSelect(partition(), storageKey(), id)
    : dom.cacheSelect(partition(), storageKey(), id, req.url, flatHeaders(headersObject(req.headers)), req.method,
      !!options.ignoreSearch, !!options.ignoreVary, !!options.ignoreMethod);
  const out = newList();
  for (let k = 0; k + 1 < flat.length; k += 2) listPush(out, { id: flat[k], meta: flat[k + 1] });
  return builtList(out);
}

// The first entry of the cache `id` the request selects, as a Response — undefined where none is.
function firstMatch(id, req, options) {
  const matched = selectEntries(id, req, options);
  return matched.length ? responseFor(id, matched[0].id) : undefined;
}

// The stored Response of the entry `entryId` of the cache `id` (null if it vanished).
function responseFor(id, entryId) {
  const json = dom.cacheResponse(partition(), storageKey(), id, entryId);
  return json == null ? null : responseFromWire(jsonParse(json));
}

// A cache key must be an http(s) GET request (its slots) — the engine's (cache_matching.rs `key_refusal`); otherwise
// `op` is a TypeError.
function checkHttpGet(req, op) {
  const refused = dom.cacheKeyRefusal(req.url, req.method);
  if (refused === KEY_SCHEME) {
    const scheme = stringSlice(parseURL(req.url)?.protocol ?? ':', 0, -1);
    throw new TypeError("Failed to execute '" + op + "' on 'Cache': Request scheme '" + scheme + "' is unsupported");
  }
  if (refused === KEY_METHOD) {
    throw new TypeError("Failed to execute '" + op + "' on 'Cache': Request method '" + req.method + "' is unsupported");
  }
}

// An operation's promise: what `fn` returns, or its error a rejection — a promise of the realm's own.
function promised(fn) {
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
  return {meta, response: jsonStringify(serializeResponseWire(response, bytes))};
}

// Batch Cache Operations' "put" of each entry into the cache `id`, at once — every body already read, so none of them
// is stored where one fails: each in place of the entries its request matches, none where two of them are one request
// (an InvalidStateError) — the engine's (cache_storage.rs `cachePutAll`).
function storeEntries(id, entries, op) {
  const items = listMap(entries, ({meta, response}) => [meta.url, flatHeaders(meta.headers), meta.vary, jsonStringify(meta), response]);
  if (!dom.cachePutAll(partition(), storageKey(), id, items)) {
    throw new DOMException("Failed to execute '" + op + "' on 'Cache': duplicate requests", 'InvalidStateError');
  }
}

// What `response` (its slots) — one `addAll` `fetched` — may not be to be cached, the engine's (cache_matching.rs
// `response_refusal`): a failed fetch's, a partial one, one whose Vary names `*` — a TypeError of `op`. Its Vary
// otherwise.
const RESPONSE_REFUSALS = [null, 'Request failed', 'Partial response (status code 206) is unsupported', 'Vary header contains *'];
function cacheableVary(rs, op, fetched = false) {
  const vary = getHeader(rs.headers, 'vary') || '';
  const refused = dom.cacheResponseRefusal(fetched, rs.type, rs.status, vary);
  if (refused !== 0) throw new TypeError("Failed to execute '" + op + "' on 'Cache': " + RESPONSE_REFUSALS[refused]);
  return vary;
}

// Cache's addAll (and add, of one), §5.4.4: every Request given an http(s) GET one, then each a new Request fetched,
// each response an ok, non-partial one with no `Vary: *`, every body read — and the batch stored only once all are,
// with no two entries colliding (an InvalidStateError, nothing stored).
function addAll(id, requests, op) {
  return promised(() => {
    for (let i = 0; i < requests.length; i++) {
      const r = requests[i];
      if (typeof r !== 'string') checkHttpGet(requestOf(r), op);
    }
    const reqs = listMap(requests, (r) => new Request(r));
    for (let i = 0; i < reqs.length; i++) { const r = reqs[i]; checkHttpGet(requestOf(r), op); }
    const fetched = listMap(reqs, (r) => promiseThenChained(fetch(r), (resp) => {
      const vary = cacheableVary(responseOf(resp), op, true);
      return reflectApply(promiseThen, responseBytes(resp), [(bytes) => entryOf(requestOf(r), resp, bytes, vary)]);
    }));
    return reflectApply(promiseThen, promiseAll(fetched), [(entries) => storeEntries(id, entries, op)]);
  });
}

// Cache (Service Workers §5.4), generated from its IDL — made by the platform alone, a CacheStorage's `open`. The
// bindings convert a RequestInfo and the query options; every step reads a Request's and a Response's own state (their
// slots); the lists resolved are frozen (FrozenArray — Chrome resolves unfrozen ones).
const Cache = defineCache({
  init(slots, id) {
    slots.id = id;
  },
  match: (cache, request, options) => promised(() => firstMatch(cacheOf(cache).id, requestSlots(request), options)),

  matchAll(cache, request, options) {
    return promised(() => {
      const id = cacheOf(cache).id;
      const req = request === undefined ? undefined : requestSlots(request);
      return objectFreeze(listFilter(listMap(selectEntries(id, req, options), e => responseFor(id, e.id)), Boolean));
    });
  },

  add: (cache, request) => addAll(cacheOf(cache).id, [request], 'add'),

  addAll: (cache, requests) => addAll(cacheOf(cache).id, requests, 'addAll'),

  // §5.4.5: an http(s) GET request, a cacheable response whose body is neither disturbed nor locked — its body read,
  // then stored.
  put(cache, request, response) {
    return promised(() => {
      const req = requestSlots(request);
      checkHttpGet(req, 'put');
      const rs = responseOf(response);
      const vary = cacheableVary(rs, 'put');
      if (bodyUnusable(rs)) throw new TypeError("Failed to execute 'put' on 'Cache': Response body is already used");
      const id = cacheOf(cache).id;
      // (…an opaque answer of a worker's stream stored with what renders it, its bytes all in: sw-client.js `swOpaqueStreams`)
      const body = () => responseBytes(response);
      const read = rs.raw?.opaque_rendered ? promiseThenChained(rs.raw.opaque_rendered, body) : body();
      return reflectApply(promiseThen, read, [(bytes) => storeEntries(id, [entryOf(req, response, bytes, vary)], 'put')]);
    });
  },

  delete(cache, request, options) {
    return promised(() => {
      const id = cacheOf(cache).id;
      const ids = listMap(selectEntries(id, requestSlots(request), options), e => e.id);
      return ids.length > 0 && dom.cacheRemove(partition(), storageKey(), id, ids) > 0;
    });
  },

  keys(cache, request, options) {
    return promised(() => {
      const req = request === undefined ? undefined : requestSlots(request);
      return objectFreeze(listMap(selectEntries(cacheOf(cache).id, req, options), requestFromMeta));
    });
  }
});

// CacheStorage (Service Workers §5.5), generated from its IDL — made by the platform alone, a global's `caches`. An
// opaque origin's every operation is a SecurityError (`storageDenied`).
// The names mapped (DOMStrings, a lone surrogate kept), in the order each was created, each `[name, cache]` with the
// number of the cache it maps.
function storedNames(key) {
  const flat = dom.cacheNames(partition(), key), out = newList();
  for (let k = 0; k + 1 < flat.length; k += 2) listPush(out, [flat[k], flat[k + 1]]);
  return builtList(out);
}

// (…what an operation answers once storage is allowed)
function stored(fn) {
  return promised(() => {
    const denied = storageDenied();
    if (denied) throw denied;
    return fn(storageKey());
  });
}
// The first response `request` selects in the cache named `options.cacheName` where it names one — only when it exists,
// never creating it — else in every cache in creation order; undefined where none does. The request is converted once,
// at the first cache searched.
function matchStored(key, request, options) {
  let req;
  for (let i = 0, list = storedNames(key); i < list.length; i++) {
    const name = list[i][0], cache = list[i][1];
    if (options.cacheName !== undefined && name !== options.cacheName) continue;
    req ??= requestSlots(request);
    const found = firstMatch(cache, req, options);
    if (found !== undefined) return found;
  }
  return undefined;
}
// A Static Routing API `cache` source's response for `request` (ServiceWorker "Get Router Source Response"): the same
// query, of the engine's store and through none of the members a worker's script may replace — undefined where storage
// is denied too, and the request goes to the network.
export const routerCacheMatch = (request, cacheName) =>
  storageDenied() ? undefined : matchStored(storageKey(), request, { cacheName });

const CacheStorage = defineCacheStorage({
  match: (storage, request, options) => stored((key) => matchStored(key, request, options)),

  has: (storage, name) => stored((key) => dom.cacheHas(partition(), key, name)),

  // The numeric cache id (the cache created if the name is unmapped), which the Cache binds to — so it survives a
  // later delete + re-open of the same name.
  open: (storage, name) => stored((key) => newCache(dom.cacheOpen(partition(), key, name))),

  delete: (storage, name) => stored((key) => dom.cacheDelete(partition(), key, name)),

  keys: (storage) => stored((key) => listMap(storedNames(key), (entry) => entry[0]))
});

exposeInterface('Cache', Cache);
exposeInterface('CacheStorage', CacheStorage);
// WindowOrWorkerGlobalScope's `caches` (window.js, and a worker's scope).
export const caches = new CacheStorage(PLATFORM);
