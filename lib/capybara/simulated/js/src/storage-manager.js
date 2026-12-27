// The Storage Standard's StorageManager (`navigator.storage`), generated from its IDL. Its answers are the same on every
// machine: a quota of 10 GiB, Firefox's (Chrome's is that and the usage over it); the usage the engine's count of what the
// storage key's databases, caches and localStorage hold (storage_manager.rs); and a bucket that is never persistent — a
// headless Chrome's answer, where Firefox asks the user, whose "persistent-storage" permission is `prompt` here. Each promise
// is settled from a task, a TypeError for an opaque origin, which has no storage shelf.
import { defineStorageManager } from './generated/bindings.js';
import { IntrinsicPromise, PLATFORM } from './webidl.js';
import { dom, hostObject } from './engine.js';
import { queueTask } from './timers.js';

const QUOTA = 10 * 1024 ** 3;

const answered = (method, answer) => new IntrinsicPromise((resolve, reject) => {
  const usage = dom.storageUsage(hostObject.sessionPartition());
  queueTask(() => {
    if (usage === null) reject(new TypeError(`Failed to execute '${method}' on 'StorageManager': The operation is not supported in this context.`));
    else resolve(answer(usage));
  });
});
const StorageManager = defineStorageManager({
  persisted: () => answered('persisted', () => false),
  persist: () => answered('persist', () => false),
  estimate: () => answered('estimate', (usage) => ({ quota: QUOTA, usage }))
});
// (…made as a page first asks for it)
let manager = null;
export const storageManager = () => (manager ??= new StorageManager(PLATFORM));
