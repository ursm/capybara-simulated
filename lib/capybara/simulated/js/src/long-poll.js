// The long polls this realm's scripts hold open: a fetch()'s or an async XMLHttpRequest's request whose app took the connection
// (`rack.hijack`) to answer it once it has something to say. The host reads each on a thread of its own
// (Browser#rack_fetch_async) and hands what came back here, delivered as any response is.
import { hostObject, hostSteps, keysOf, realmHooks } from './engine.js';
import { InternalMap } from './intrinsics.js';
import { hostTask } from './timers.js';

// …each by its handle, what takes its response: null for a network error.
const longPolls = new InternalMap();

// The network's answer to `request`, an asynchronous one: its response, null for a network error — or, held open, undefined, and
// `held` told the handle it may be let go of by, `take` its response as it comes. (A worker holds none: its host answers every
// request at once.)
export function asyncNetworkFetch(request, body, held, take) {
  if (typeof hostObject.rackFetchAsync !== 'function') return hostObject.rackFetch(request, body, true) ?? null;
  const resp = hostObject.rackFetchAsync(request, body);
  if (!resp) return null;
  if (!(resp.handle > 0)) return resp;
  longPolls.set(resp.handle, take);
  held(resp.handle);
  return undefined;
}

// One let go of: its connection closed, nothing told of it from then on.
export function dropLongPoll(handle) {
  if (!longPolls.has(handle)) return;
  longPolls.delete(handle);
  try { hostObject.rackFetchAsyncAbort(handle); } catch (_) {}
}

// "Unloading document cleanup steps": every one of the realm's, as its document goes (a frame removed or navigated).
realmHooks.dropLongPolls = function () {
  for (let i = 0, handles = keysOf(longPolls); i < handles.length; i++) dropLongPoll(handles[i]);
};

// (…each `{handle, response}`)
hostSteps.deliverHijackedFetches = hostTask(function (responses) {
  if (!responses || !responses.length) return 0;
  let delivered = 0;
  for (let i = 0; i < responses.length; i++) {
    const { handle, response } = responses[i];
    const take = longPolls.get(handle);
    if (take === undefined) continue;
    longPolls.delete(handle);
    take(response);
    delivered++;
  }
  return delivered;
});
