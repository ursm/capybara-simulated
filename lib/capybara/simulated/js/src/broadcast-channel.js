// BroadcastChannel (HTML §9.5), generated from its IDL — same-origin publish/subscribe across an agent's browsing
// contexts and workers: Mastodon's cross-tab sync, Discourse's MessageBus fall-back. A post reaches every OTHER channel
// of the same name and origin — this realm's, a frame's, another window's, a worker's — each its own deserialized copy,
// in the order the channels were made. Every channel of the isolate, its realm, name, origin and whether it is closed,
// is the engine's (broadcast_channels.rs), in that order, and so is whom a post reaches; its slots hold its name and its
// number there.

import { EventTarget, createMessageEvent, dispatchWithOnHandler, installEventHandlerAttrs, listenersOf } from './events.js';
import { defineBroadcastChannel } from './generated/bindings.js';
import { documentOrigin } from './document-origin.js';
import { decodeMessage, encodeMessage, messageEventType, sentAt } from './workers.js';
import { slotsOf } from './webidl.js';
import { askedWorker, atItsTime } from './timers.js';
import { DOMException } from './dom-exception.js';
import { dom, hooksOf, hostObject, hostSteps, pageList, realmGlobalOf, realmHooks } from './engine.js';
import { InternalSet } from './intrinsics.js';

const NO_TRANSFER = Object.freeze([]);
// A message posted to a channel, read back for one receiving it: its `message` — or `messageerror`, where it cannot be.
function broadcastEvent(serialized, origin) {
  const m = decodeMessage(serialized);
  return createMessageEvent(messageEventType(m), { data: m.data, origin, lastEventId: '', source: null, ports: pageList() });
}

// This realm's channels that are open and have a `message` or `messageerror` listener (its event handler attribute
// among them), kept alive while they are: the engine holds every channel weakly, and HTML lets one with neither, or
// closed, be collected — a page that makes one per action and drops it holds none of them (`listened`, events.js
// `noteMessageListeners`).
const listenedChannels = new InternalSet();

const channelOf = (o) => slotsOf(o, 'BroadcastChannel');

// A delivery to the channel of the engine's number `id`: none where it is closed or gone since the post.
function deliverTo(id, serialized, origin) {
  const channel = dom.bcChannel(id);
  if (channel !== null) dispatchWithOnHandler(channel, broadcastEvent(serialized, origin));
}
// A delivery the engine queues for realm `realm`'s channel `id` (broadcast_channels.rs `queue`), a task of its own (HTML
// "queue a global task on the DOM manipulation task source" — not a microtask, which ran ahead of every task the page
// had queued and delivered a post before the poster's own promise jobs) on the list of its top-level realm `top`,
// behind the tasks due with it (timers.js `queueMessageTask`): a channel an earlier handler closed, or gone with its
// document since, receives nothing. One posted in another window or
// a worker (`crossed`) run at the time it was posted at, on its realm's clock (timers.js `atItsTime`); this isolate's
// own posts were made in its past, and go straight through.
// (…this realm's global its own: a worker's isolate has no other, and hands none out by number)
const globalOfRealm = (realm) => (realm === realmHooks.realmId() ? globalThis : realmGlobalOf(realm));
hostSteps.bcTask = (top, realm, id, serialized, origin, crossed) => {
  const list = globalOfRealm(top);
  if (!list) return;
  hooksOf(list).queueMessageTask(() => {
    const g = globalOfRealm(realm);
    if (g) hooksOf(g).bcDeliver(id, serialized, origin, crossed);
  });
};
realmHooks.bcDeliver = (id, serialized, origin, crossed) => {
  if (crossed) atItsTime('b' + id, sentAt(serialized), () => deliverTo(id, serialized, origin));
  else deliverTo(id, serialized, origin);
};

function post(channel, message) {
  const s = channelOf(channel);
  const state = dom.bcState(s.id);
  if (state === 2) throw new DOMException('BroadcastChannel is closed', 'InvalidStateError');
  // (…one its realm took with it — a detached frame's — posts to no one)
  if (state === 0) return;
  // A worker that called `self.close()` has a terminated event loop: its posts are dropped — broadcastchannel/workers
  // "messages from/within a closed worker should be ignored".
  if (realmHooks.workerClosed) return;
  // Serialized once, at post time (workers.js `encodeMessage`, as a message crossing isolates is — some of its receivers
  // are in other windows and workers): an uncloneable message throws DataCloneError synchronously, and a later change to
  // it reaches no receiver. Each receiver reads its own copy of that back, in its own realm.
  const serialized = encodeMessage(message, NO_TRANSFER, true);
  // Its destinations the engine's — this isolate's channels, in creation order, as they are at post time (a channel
  // made after it receives nothing), and the other windows' — as the posting context's origin's, SERIALIZED ("null" for
  // an opaque context), which a receiver's MessageEvent.origin is. The workers' the host's to relay to, by the storage
  // key the post is scoped to (realm_location.rs `bcKey`).
  const key = dom.bcPost(s.id, serialized, documentOrigin());
  // (…a worker with a channel of its name among its receivers, which the host says, taking it at the time it was posted
  // at: timers.js `askedWorker`)
  if (key !== null && typeof hostObject.broadcast === 'function') {
    try { if (hostObject.broadcast(s.name, serialized, key) === true) askedWorker(); } catch (_) {}
  }
}

function close(channel) {
  const s = channelOf(channel);
  // (…a worker's host told of it once, as it closes: a second close() only sets the flag set already)
  const open = dom.bcState(s.id) === 1;
  dom.bcClose(s.id);
  if (open) hostObject.workerBcListen?.(s.name, -1);
  s.held.delete(channel);
}
// …a channel's listeners of a message changed: held while it has one and is open, let go of otherwise.
function listened(channel, has) {
  const s = channelOf(channel);
  if (has && dom.bcState(s.id) === 1) s.held.add(channel);
  else s.held.delete(channel);
}

export const BroadcastChannel = defineBroadcastChannel(EventTarget, {
  construct(slots, name) {
    // (…its realm's set its own, whichever realm's method closes it or gives it a listener)
    slots.name = name;
    slots.id = dom.bcNew(slots.owner, name);
    slots.held = listenedChannels;
    slots.listened = listened;
    // (…a worker's told to its host, which asks it to take a post of that name at the time it was posted at)
    hostObject.workerBcListen?.(name, 1);
  },
  postMessage: (channel, message) => post(channel, message),
  close: (channel) => close(channel),
  installEventHandlers: installEventHandlerAttrs
});
globalThis.BroadcastChannel = BroadcastChannel;

// A WORKER's channels — a worker is an isolate of its own, which the host reaches by its inbox — receive the messages
// posted in windows and other workers to their name, of the same storage key alone (broadcast_channels.rs `receive`).
// Each channel's delivery a task of its own (its microtasks run before the next channel's or message's), against the
// channels as they are then — one an earlier handler closed receives nothing — its data deserialized for it alone.
hostSteps.bcReceive = (name, serialized, key) => dom.bcReceive(String(name), String(serialized), key == null ? '' : String(key));
