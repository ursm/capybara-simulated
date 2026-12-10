// localStorage / sessionStorage: the engine's areas (storage_areas.rs) — a storage shed of the session's for
// localStorage, every window's, and one of the top-level browsing context's for sessionStorage, which the host hands
// over (`storagePartitions`); an area per storage key of each — the document's origin, and its top-level site —
// of the realm whose global's area it is. The sheds outlive the per-visit `rebuild_ctx`: apps that cache state in
// `localStorage` on page A (Forem's `browserStoreCache('set')` inside `fetchBaseData`) find it on page B.
//
// Per HTML spec, modifying a Storage area fires a `storage` event on every OTHER document whose area it is — NOT the
// one that made the change. Which those are is the engine's (storage_areas.rs `changed`), each event a task it queues
// here (`storageTask`); what stays here is the event itself.

import { StorageEvent } from './events.js';
import { PLATFORM, slotsOf, exposeInterface } from './webidl.js';
import { defineStorage } from './generated/bindings.js';
import { fireEvent } from './dispatch.js';
import { QuotaExceededError } from './dom-exception.js';
import { dom, hooksOf, hostNamespace, hostObject, hostSteps, listBuild, realmGlobalOf, realmHooks } from './engine.js';

// The sheds: [localStorage's, sessionStorage's], the host's for this realm's browser — none (0) while it has no host
// (asked again then: a snapshot's boot runs before the host's functions are there).
let partitions = null;
function shedOf(s) {
  if (partitions === null && typeof hostObject.storagePartitions === 'function') {
    partitions = hostObject.storagePartitions();
  }
  // (…sessionStorage the top-level traversable's, its document's window's: the engine's, session_history.rs)
  if (s.kind !== 'local') return dom.sessionStorageShed(realmOf(s));
  return partitions === null ? 0 : partitions[0];
}
// …and the realm whose document's storage key names the area: that of the global it is of.
const realmOf = (s) => (s.realm ??= hostNamespace.contextOf(s.global));

// A `storage` event the engine queues at realm `realm`'s document — a change another document made to an area it has,
// the shed `shed`'s: a task of that realm's event loop (HTML "queue a global task on the DOM manipulation task source").
hostSteps.storageTask = (realm, shed, key, oldValue, newValue, url) => {
  const g = realm === realmHooks.realmId() ? globalThis : realmGlobalOf(realm);
  if (g) hooksOf(g).storageTask(shed, key, oldValue, newValue, url);
};
realmHooks.storageTask = (shed, key, oldValue, newValue, url) => {
  realmHooks.setTimeout(() => {
    fireEvent(globalThis, new StorageEvent('storage', {
      __proto__: null,
      key,
      oldValue,
      newValue,
      url,
      // (…this realm's own area, not a window property the page may have replaced)
      storageArea: shed === shedOf(storageOf(localStorage)) ? localStorage : sessionStorage,
    }));
  }, 0);
};

// Storage (HTML §12.2), generated from its IDL: an area — its kind, 'local' or 'session', its global and that global's
// realm, its slots — whose items the engine keeps. `new Storage()` is not allowed.
const storageOf = (o) => slotsOf(o, 'Storage');
// An area's operations, on its slots — its kind's shed, and its global's realm, whose document's storage key names the
// area (a frame's method on its parent's area reads and writes the parent's) — what both its members and its named
// properties run.
const getItem = (s, key) => dom.storageGet(shedOf(s), realmOf(s), key);
// (…a false return the area's quota exceeded: QuotaExceededError after `prefix`, the caller's — nothing stored, no
// event (WHATWG "setItem"); its name, not just the legacy code 22, which assert_throws_quotaexceedederror checks)
function setItem(s, key, value, prefix) {
  if (!dom.storageSet(shedOf(s), realmOf(s), key, value)) {
    throw new QuotaExceededError(prefix + `Setting the value of '${key}' exceeded the quota.`);
  }
}
const removeItem = (s, key) => dom.storageRemove(shedOf(s), realmOf(s), key);
const length = (s) => dom.storageLength(shedOf(s), realmOf(s));
const key = (s, index) => dom.storageKey(shedOf(s), realmOf(s), index);
// An area is a legacy platform object with named properties (Web IDL §3.9, no [LegacyOverrideBuiltIns]) — its items —
// that its getItem / setItem / removeItem are the getter, setter and deleter of: `localStorage.foo = 'bar'`,
// `localStorage.foo`, `delete localStorage.foo` route through them (Discourse's `lib/key-value-store.js` writes
// `safeLocalStorage[ctx + key] = value`), and an item a builtin (`getItem`) or an author's `Storage.prototype[key]`
// hides is no property of the area's. Its supported property names are its keys, in order.
export const Storage = defineStorage({
  get_length: (area) => length(storageOf(area)),
  key: (area, index) => key(storageOf(area), index),
  getItem: (area, k) => getItem(storageOf(area), k),
  setItem: (area, k, v) => setItem(storageOf(area), k, v, "Failed to execute 'setItem' on 'Storage': "),
  // (…and as the named setter, whose QuotaExceededError is a named property's: Chrome's)
  namedSetter: (area, k, v) => setItem(storageOf(area), k, v, `Failed to set a named property '${k}' on 'Storage': `),
  removeItem: (area, k) => removeItem(storageOf(area), k),
  clear(area) {
    const s = storageOf(area);
    dom.storageClear(shedOf(s), realmOf(s));
  },
  supportedNames(area) {
    const s = storageOf(area);
    return listBuild((add) => {
      for (let i = 0, n = length(s); i < n; i++) add(key(s, i));
    });
  }
});
exposeInterface('Storage', Storage);

function makeStorage(kind) {
  const area = new Storage(PLATFORM);
  const s = storageOf(area);
  s.kind = kind;
  s.global = globalThis;
  s.realm = undefined;
  return area;
}

export const localStorage   = makeStorage('local');
export const sessionStorage = makeStorage('session');
