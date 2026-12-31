// What the engine's fetches for its own consumers (subresource_obtain.rs) ask of the bindings, by step — each through
// the host's own hooks, nothing decided here:
//   H_NOW                                      the clock
//   H_SW_ANSWER (url, plan, referrer, …, binary, integrity)
//                                              a controlling service worker's answer `{bytes}` (`{body}` asked as text) /
//                                              `{blocked}` at once:
//                                              null where none controls the document, the URL is no http(s) one, or
//                                              the worker let the request through
//   H_SW_DISPATCH (url, plan, …, token, integrity, accept)
//                                              the request handed to its `fetch` event (`dispatchToWorker`), its
//                                              `Accept` the engine's (its destination's): the abort of its fetch
//   H_NETWORK (url, plan, referrer, client, counted)
//                                              the network's facts of a response for its entry, null for a network
//                                              error — `client` its client realm, undefined for the calling one's, `counted`
//                                              whether the time its server took is told, not spent
//   H_FILE (desc)                              an entry filed (performance.js `recordResourceTiming`)
//   H_BLOB (url)                               a `blob:` URL's entry's bytes `{bytes, type}`, null for none
//   H_DOCUMENT                                 the realm's document, null for none (a worker's)
//   H_FONT_BYTES (bytes)                       the font file bytes are, null where they are no font
//   H_FONT_NETWORK (url, plan, referrer)       a font downloaded `{path, meta}` (the file, its response's facts)
//   H_FETCH (url, plan, …, client)             the network's response, its body's bytes `body_bytes` with it — null for a
//                                              network error
//   H_LINK_EVENT (nid, ok)                     a link's `load` (or `error`) fired
//   H_ASSET (url, plan, referrer, client, since, waits)
//                                              the asset cache's `[body, meta, bytes]` (browser.rb
//                                              `planned_external_asset`), the response's facts it kept beside the body
//   H_CONTROLLER                               the controlling service worker's handle, 0 for none
//   H_MEDIA_BYTES (url, plan, …, client)       a media element's resource from the network `{bytes, tainted, meta}`, null for none
//   H_FRAME_NAVIGATION (request)               a frame's navigation's response (host_fns.rb `frameNavigationFetch`, its
//                                              arguments `request`), null for a failed navigation
//   H_LOAD_BLOCKER_SETTLED                     a navigation that delayed its container's document's load is over: that
//                                              load asked about again (bridge.entry.js `realmHooks.loadBlockerSettled`)
//   H_SW_IMPORT (url, handle)                  a worker's import as its controlling service worker answers it, null
//                                              where none controls it or the worker let the request through
//   H_IMPORT_NETWORK (url, cache)              a worker's import from the network (a script's request, this worker its
//                                              client), null for a network error — the worker's clock moved on by the time
//                                              its server took (Browser#import_fetch)
//   H_IMAGE_START (url, plan, realm, began)    an image's fetch begun on a host thread, its id — 0 where none began
//   H_LOAD_IMAGE (url, plan, realm)            an image fetched and decoded now, its server's time counted, its record
//                                              (`takeHostBitmaps`) with it, `slept` (Browser#image_fetch) —
//                                              null for a host fault
//   H_SCRIPT_START (url, plan, referrer, client, kind, began, id)
//                                              a script's fetch begun at `began` (the event loop's clock), its request
//                                              made now, filed as slot `id`: the time its server took — the asset
//                                              cache's answer at once where it has it: the parser's classic one's (`kind`
//                                              true, a parser-blocking one's 3, `H_ASSET`'s shape)
//   H_SCRIPT_TAKE (id)                         its answer, as `H_FETCH` or (the parser's) `H_ASSET` answers, as it
//                                              lands now
//   H_SCRIPT_PEEK (id)                         …read ahead of its landing, the slot left as it is
//   H_SCRIPT_FORGET (id)                       its answer let go of (a module's slot too)
//   H_HELD_TEXT (number)                       the text of a classic script the host's answer sent by its number
//                                              (browser.rb `held_text_answer`), null where it keeps it no longer
//   H_FONT_START (url, plan, referrer, client, id)
//                                              a font's download begun, its request made now, filed as slot `id`: the time
//                                              its server took — `{path, meta}` at once where the host's font cache has it
//                                              (`H_FONT_NETWORK`'s shape) — null where the host makes none (the engine asks
//                                              `H_FONT_NETWORK` then)
//   H_FONT_KNOWN (url, plan, referrer, client)
//                                              the file the host's font cache has of a font's request, null where it has
//                                              none: no request made, no entry filed
//   H_FONT_LAND (id, due)                      its landing queued as a task `due` ms from now, which the document's load
//                                              waits for (bridge.entry.js `queueFontLand`) — taken by `H_SCRIPT_TAKE`
//   H_MODULE_START (url, plan, referrer, integrity, type, began, id)
//                                              a module's fetch (module_map.rs) of module type `type` begun at `began`,
//                                              its request made now — a controlling service worker's `fetch` event, where
//                                              one controls the document — filed as slot `id`: the time its server took,
//                                              null for none
//   H_MODULE_TAKE (id, type, plan, url, integrity, started, initiator, hash check)
//                                              its answer made a record as it lands, the referring script of the plan `plan`
//                                              its `import()`s name (module_map.rs says what of), a parse error
//                                              `[name, message, filename, lineno]`, null for none — its Resource Timing
//                                              entry timed from `started` on the page's clock and filed as the consumer
//                                              kind `initiator`, its response's hash reported by the Content Security
//                                              Policy check `hash check`
//   H_MODULE_RECORD (source, base URL, type, plan, inline)
//                                              a module script's source made a record, as `H_MODULE_TAKE` answers
// (`referrer` null for its client's)
import { J_MODULE_SCRIPT } from './constants.js';
import { docToken, requestingRealm } from './handles.js';
import { answeredInPlace, clientId, controllerHandle, serviceWorkerFor, swFetchChain } from './sw-client.js';
import { fileWorkerAnswer } from './fetch.js';
import { resolveBlobBytes } from './blob.js';
import { fontFileFromBytes } from './font-metrics.js';
import { fireEvent } from './dispatch.js';
import { takeHostBitmaps } from './bytes.js';
import { hostWait } from './timers.js';
import { nidOf } from './node-identity.js';
import { dom, engineOf, hostNamespace, hostObject, hostSteps, realmHooks } from './engine.js';
import {
  H_NOW, H_SW_ANSWER, H_SW_DISPATCH, H_NETWORK, H_FILE, H_BLOB, H_DOCUMENT, H_FONT_BYTES, H_FONT_NETWORK, H_FETCH,
  H_LINK_EVENT, H_ASSET, H_CONTROLLER, H_MEDIA_BYTES, H_FRAME_NAVIGATION, H_LOAD_BLOCKER_SETTLED,
  H_SW_IMPORT, H_IMPORT_NETWORK, H_IMAGE_START, H_LOAD_IMAGE, H_SCRIPT_START, H_SCRIPT_TAKE, H_SCRIPT_FORGET,
  H_FONT_START, H_FONT_LAND, H_FONT_KNOWN, H_HELD_TEXT, H_SCRIPT_PEEK, H_SCRIPT_BLOCKING
} from './generated/engine/subresource_obtain.js';
import { H_MODULE_START, H_MODULE_TAKE, H_MODULE_RECORD } from './generated/engine/module_map.js';

// (…a fetch of the host's the realm's script waits inside — a parser-blocking script's, an import's, a sheet's — the host's
// time, which the virtual clock shows by what the model says it took, and none of the script's: `hostWait`)
export function subresourceHost(step, a, b, c, d, e, f, g, h) {
  switch (step) {
    case H_SW_DISPATCH:
    case H_NETWORK:
    case H_FONT_NETWORK:
    case H_FETCH:
    case H_ASSET:
    case H_IMPORT_NETWORK:
    case H_FRAME_NAVIGATION:
      return hostWait(() => obtain(step, a, b, c, d, e, f, g, h));
    // (…a script's fetch, made as it begins, whose time is the network's, which the event loop shows by when it lands it:
    // none of it the script's — but a parser-blocking one's, the parser waiting inside it, `H_SCRIPT_BLOCKING`: the work of
    // its request the page's time, the server's sleeps it counted none of it, the virtual clock's to show)
    case H_SCRIPT_START:
      return hostWait(() => obtain(step, a, b, c, d, e, f, g, h), e !== H_SCRIPT_BLOCKING);
    case H_FONT_START:
    case H_MODULE_START:
      return hostWait(() => obtain(step, a, b, c, d, e, f, g, h), true);
    default:
      return obtain(step, a, b, c, d, e, f, g, h);
  }
}
// (…the engine's own to call too, as its font resolution fetches a face's source: font_resolve.rs `page_host`)
hostSteps.subresourceHost = subresourceHost;
hostSteps.imageFetchAborted = (id, now) => { hostObject.imageFetchAbort?.(id, now); };
hostSteps.fetchCancelled = (entry) => { realmHooks.recordResource?.(entry); };
function obtain(step, a, b, c, d, e, f, g, h) {
  switch (step) {
    case H_NOW: return realmHooks.performanceNow();
    case H_SW_ANSWER:
      try { return realmHooks.swFetchDest(a, b, e !== false, c, f || ''); } catch (_) { return null; }
    case H_SW_DISPATCH: return dispatchToWorker(a, b, e, f, g);
    case H_NETWORK:
      try { return hostObject.resourceTimingFetch ? hostObject.resourceTimingFetch(a, d ?? realmHooks.realmId(), b, c) : null; } catch (_) { return null; }
    case H_FILE:
      if (typeof realmHooks.recordResource === 'function') realmHooks.recordResource(a);
      return undefined;
    case H_BLOB: return resolveBlobBytes(a);
    case H_DOCUMENT: return nidOf(globalThis.document) ?? null;
    case H_FONT_BYTES: return fontFileFromBytes(a);
    case H_FONT_NETWORK:
      try { return hostObject.webFontFetch ? hostObject.webFontFetch(a, requestingRealm(), c, dom.subresourcePlanFields(b)[2]) : null; } catch (_) { return null; }
    case H_FONT_START:
      try { return hostObject.fontFetchStart(a, requestingRealm(), c, dom.subresourcePlanFields(b)[2], e); } catch (_) { return null; }
    case H_FONT_LAND:
      realmHooks.queueFontLand(a, b);
      return undefined;
    case H_FONT_KNOWN:
      try { return hostObject.fontFileKnown(a, requestingRealm(), c, dom.subresourcePlanFields(b)[2]) ?? null; } catch (_) { return null; }
    case H_FETCH:
      try { return hostObject.subresourceFetch(a, d ?? realmHooks.realmId(), b, e === true); } catch (_) { return null; }
    case H_ASSET:
      try {
        return hostObject.externalAsset({
          __proto__: null, url: a, document: docToken(), realm: d ?? requestingRealm(), plan: b, referrer: c, since: e, waits: f !== false
        });
      } catch (_) { return null; }
    case H_CONTROLLER: return controllerHandle() || 0;
    case H_LINK_EVENT: {
      // (…the link where it is now — a link moved into another realm's document as its worker answered is that realm's —
      // and the event of its realm)
      const pair = nodeWhereItIs(a), el = pair[0], g = pair[1];
      if (el) fireEvent(el, new g.Event(b ? 'load' : 'error'));
      return undefined;
    }
    case H_MEDIA_BYTES:
      try { return hostObject.mediaBytes ? hostObject.mediaBytes(a, d ?? realmHooks.realmId(), b) : null; } catch (_) { return null; }
    case H_FRAME_NAVIGATION:
      try { return hostObject.frameNavigationFetch(a); } catch (_) { return null; }
    case H_LOAD_BLOCKER_SETTLED:
      realmHooks.loadBlockerSettled?.();
      return undefined;
    case H_SW_IMPORT: {
      const ctrl = realmHooks.serviceWorkerFor(a);
      return ctrl ? answeredInPlace(() => hostObject.swImportFetch(ctrl, a, b)) : null;
    }
    case H_IMPORT_NETWORK: {
      // (…a script's request — "fetch a classic worker-imported script" — this worker its client: fetch_request.rs
      // `importScriptRequest` — the worker's clock moved on by the time its server took: Browser#import_fetch)
      return hostObject.importFetch(dom.importScriptRequest(a, b)[1]);
    }
    case H_IMAGE_START:
      try { return typeof hostObject.imageFetchStart === 'function' ? hostObject.imageFetchStart(a, c, b, d) | 0 : 0; } catch (_) { return 0; }
    case H_LOAD_IMAGE:
      try { return takeHostBitmaps(hostObject.imageFetch(a, c, b)); } catch (_) { return null; }
    case H_SCRIPT_START:
      try {
        return hostObject.scriptFetchStart({
          __proto__: null,
          url: a,
          realm: d ?? (e ? requestingRealm() : realmHooks.realmId()),
          plan: b,
          document: e ? docToken() : null,
          referrer: c,
          began: f,
          id: g,
          excuse: e === H_SCRIPT_BLOCKING
        });
      } catch (_) { return null; }
    case H_SCRIPT_TAKE:
      try { return hostObject.scriptFetchTake(a); } catch (_) { return null; }
    case H_SCRIPT_PEEK:
      try { return hostObject.scriptFetchPeek(a); } catch (_) { return null; }
    case H_SCRIPT_FORGET:
      try { hostObject.scriptFetchForget(a); } catch (_) {}
      return undefined;
    case H_HELD_TEXT:
      try { return hostObject.heldText(a); } catch (_) { return null; }
    case H_MODULE_START:
      try {
        return hostObject.moduleFetchStart({
          __proto__: null,
          url: a,
          realm: realmHooks.realmId(),
          plan: b,
          document: docToken(),
          referrer: c,
          integrity: d,
          type: e,
          began: f,
          id: g,
          worker: moduleWorkerContext(b)
        });
      } catch (_) { return null; }
    case H_MODULE_TAKE:
      // (…as it lands now on the page's clock, which its Resource Timing entry is timed to, and which files it)
      try {
        return hostObject.moduleFetchTake({
          __proto__: null,
          id: a,
          type: b,
          plan: c,
          url: d,
          integrity: e,
          started: f,
          initiator: g,
          hashCheck: h,
          now: realmHooks.performanceNow()
        });
      } catch (_) { return null; } finally { fileModuleTiming(); }
    case H_MODULE_RECORD:
      try { return hostObject.moduleRecord(a, b, c, d, e); } catch (_) { return null; }
  }
  return undefined;
}

// The Resource Timing entry of the module the host has just taken (Browser#take_module_timing; a worker's has none), whether
// or not it is one: before its graph runs, its link's or its element's `load`, and while its imports are still coming.
function fileModuleTiming() {
  const timing = hostObject.takeModuleTiming?.();
  if (!timing) return;
  const { url, kind, startTime, endTime, worker, meta, answer } = timing;
  realmHooks.recordResource?.({ name: url, kind: kind || J_MODULE_SCRIPT, startTime, endTime, worker, ...(answer ? { answer } : { resp: meta }) });
}

// The node `nid` in the realm it is in now, and that realm's global.
function nodeWhereItIs(nid) {
  const realm = dom.realmOf(nid);
  const g = realm === dom.realmId ? globalThis : hostNamespace.contextGlobal(realm);
  return [engineOf(g)?.nodeOf(nid) ?? null, g];
}

// The request `token` names handed to the controlling service worker's `fetch` event — the abort of its fetch, which
// tells the worker (sw-client.js `swFetchChain`), or false where none controls the document or the URL is no http(s)
// one — and its answer handed to the engine as an entry reads it once its body is had
// (fetch.js `fileWorkerAnswer`; an opaque one's bytes, which an image paints, beside it), or null where the worker let
// the request through.
function dispatchToWorker(url, plan, token, integrity, accept) {
  const ctrl = serviceWorkerFor(url, plan);
  if (!ctrl) return false;
  const resume = (answer, redirected, render, leg) => dom.obtainResume(token, answer, redirected, render, subresourceHost, leg);
  const answered = (resp, hops, hopUrl, leg) => {
    fileWorkerAnswer(resp, (answer) => resume(answer, resp.redirected === true, resp.opaque_render ?? null, leg), hops, hopUrl);
  };
  // (…hop by hop, as a fetch()'s: a redirect the worker answers with followed, the worker's again at its next hop; one it
  // lets through the network's — the request as it was made at its first, which the engine's own fetch makes, else the
  // request at the hop it let through, whose response, redirected, answers the request as a worker's answer does: its
  // entry the request's, by its first URL)
  return swFetchChain(ctrl, null, dom.subresourceWorkerRequest(plan, integrity, url, accept), null, {
    network: (hop, _body, leg) => {
      if (hop === null) { resume(null, false, null, leg); return; }
      // (…its answer as late as its server took, as a fetch()'s: its sleeps, which the host counts rather than runs on the
      // event loop (`slept`: Browser#realm_fetch_request), the real time they took none of the script's: `agentExcuse`)
      let raw = null;
      try { raw = hostObject.rackFetch(hop, ''); } catch (_) {}
      if (!raw) { resume({ blocked: true }, false, null, leg); return; }
      // (…its bytes, an ASCII text's of its text: response_wire.rs)
      const slept = raw.slept ?? 0, resp = { ...raw, body_bytes: raw.body_bytes ?? dom.utf8Encode(raw.body), redirected: true };
      if (slept > 0) {
        dom.agentExcuse(slept);
        realmHooks.queueNetworkTask(() => answered(resp, 1, resp.url, leg), slept);
        return;
      }
      answered(resp, 1, resp.url, leg);
    },
    fail: (_reason, leg) => resume({ blocked: true }, false, null, leg),
    done: answered
  });
}

// The service worker a module's fetch of request plan `plan` goes to: `[handle, client id, client URL, credentials mode,
// referrer policy, client]` (fetch_request.rs `swRequestClient`) — null where none controls the document.
function moduleWorkerContext(plan) {
  const handle = controllerHandle();
  if (!handle) return null;
  const client = dom.swRequestClient();
  return [handle, clientId(), client[3] || '', dom.subresourcePlanFields(plan)[1], dom.requestReferrerPolicy(plan), client];
}
