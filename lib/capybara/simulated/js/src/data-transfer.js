// DataTransfer, DataTransferItemList and DataTransferItem (HTML §6.11.3), generated from their IDL — the drag data
// store a drag event, a clipboard event or a paste's input event carries. Real apps probe `e.dataTransfer instanceof
// DataTransfer` and iterate `dataTransfer.items` to handle a drop or a paste.
//
// The store is the engine's (drag_data_store.rs, a handle on `__dom.DragDataStoreBase`): its items, its mode, its
// `types`, dropEffect, effectAllowed and the current drag operation. A DataTransfer's slots hold that handle, each file
// item's File and each item's DataTransferItem object — by the item's number — and its FileList. Its item list and
// items are views of the store: an item removed from it, or of a store gone, is disabled.

import { defineDataTransferItem, defineDataTransferItemList, defineDataTransfer } from './generated/bindings.js';
import { callbackRetired, slotsOf } from './webidl.js';
import { createFileList } from './file-list.js';
import { asciiLower } from './ascii.js';
import { blobType, copyFile } from './blob.js';
import { DOMException } from './dom-exception.js';
import { dom, keysOf, listAppend, listMap, listPush, listSlice, newList, realmHooks } from './engine.js';
import { InternalMap, InternalSet, InternalWeakMap, objectFreeze } from './intrinsics.js';

// (…what `__dom.dragStoreEffect` / `dragStoreSetEffect` name: drag_data_store.rs)
import { DROP_EFFECT } from './generated/engine/drag_data_store.js';
import { EFFECT_ALLOWED } from './generated/engine/drag_data_store.js';

const transferOf = (o) => slotsOf(o, 'DataTransfer');
const storeOf = (o) => transferOf(o).store;

// The item list: its DataTransfer's slots.
const itemList = defineDataTransferItemList({
  init(list, t) { list.t = t; },
  get_length: (list) => dom.dragStoreLength(list.t.store),
  // (…the same DataTransferItem for an item each time it is asked for)
  getter: (list, index) => {
    const number = dom.dragStoreItemAt(list.t.store, index);
    return number < 0 ? null : itemFor(list.t, number);
  },
  // add(): only in read/write mode (else null); a string under its type ASCII-lowercased — a second string of that type a
  // NotSupportedError (the spec; Chrome adds it under the type as written) — a file under its own type, lowercased.
  add_data_type(list, data, type) {
    const number = dom.dragStoreAdd(list.t.store, false, type, data);
    if (number === -2) {
      throw new DOMException(`Failed to execute 'add' on 'DataTransferItemList': An item already exists for type '${asciiLower(type)}'.`, 'NotSupportedError');
    }
    return added(list.t, number, undefined);
  },
  add_data: (list, file) => addFile(list.t, file),
  // remove(): only in read/write mode (else an InvalidStateError); an index past the end nothing.
  remove(list, index) {
    if (!dom.dragStoreRemove(list.t.store, index)) {
      throw new DOMException("Failed to execute 'remove' on 'DataTransferItemList': The list is not editable.", 'InvalidStateError');
    }
    changed(list.t);
  },
  clear(list) {
    if (dom.dragStoreRemove(list.t.store)) changed(list.t);
  }
});
function addFile(t, file) {
  const number = dom.dragStoreAdd(t.store, true, blobType(file));
  if (number > 0) t.fileOf.set(number, file);
  return added(t, number, file);
}
// (…an item added: nothing let go of — a file item's File the last of the files, as the store's file items end with it —
// in constant time: a list of thousands is built item by item)
function added(t, number, file) {
  if (number < 0) return null;
  if (file !== undefined) listPush(t.files, file);
  return itemFor(t, number);
}
// The item list changed: an item it no longer holds lets its object go — its number never comes back — and the files
// are its file items' again.
function changed(t) {
  const numbers = keysOf(t.itemOf);
  for (let i = 0; i < numbers.length; i++) {
    if (dom.dragStoreItem(t.store, numbers[i]) === null) t.itemOf.delete(numbers[i]);
  }
  syncFiles(t);
}

// An item: its DataTransfer's slots and the number of the store's item it represents — its mode the store's while the
// store holds it, disabled otherwise.
const item = defineDataTransferItem({
  init(slots, t, number) { slots.t = t; slots.number = number; },
  get_kind: (s) => {
    const info = dom.dragStoreItem(s.t.store, s.number);
    return info === null ? '' : info[1] ? 'file' : 'string';
  },
  get_type: (s) => dom.dragStoreItem(s.t.store, s.number)?.[2] ?? '',
  // getAsString(): its text, to the callback in a task — never in protected or disabled mode, nor for a file.
  getAsString(s, callback) {
    if (callback === null) return;
    const data = dom.dragStoreText(s.t.store, s.number);
    if (data === null) return;
    realmHooks.setTimeout(() => {
      if (callbackRetired(callback)) return;
      try { dom.callWatched(callback, undefined, data); } catch (e) { realmHooks.reportCallbackError(callback, e); }
    }, 0);
  },
  // getAsFile(): "a new File object" of its file's data — the same data, unread: a picked file's stays the pick's — in
  // read/write or read-only mode.
  getAsFile(s) {
    const info = dom.dragStoreItem(s.t.store, s.number);
    if (info === null || !info[1] || (info[0] !== 'read/write' && info[0] !== 'read-only')) return null;
    return copyFile(s.t.fileOf.get(s.number));
  }
});
function itemFor(t, number) {
  let made = t.itemOf.get(number);
  if (!made) t.itemOf.set(number, made = item.create(t, number));
  return made;
}

// Its FileList ([SameObject], live) kept to its file items' files while the store's data can be read. Once it cannot —
// protected, or the store gone — the DataTransfer is given an empty list of its own, and the one it had is left as it
// stood: an `<input>` that took it (`input.files = e.dataTransfer.files`, the drop-to-upload pattern) keeps its selection
// whatever is read of the DataTransfer later.
function syncFiles(t) {
  const numbers = dom.dragStoreFiles(t.store);
  if (numbers === null) {
    if (t.files.length) {
      t.files = newList();
      t.filesView = createFileList(t.files);
    }
    return;
  }
  // (…a file item the store no longer holds lets its File go)
  const live = new InternalSet(numbers);
  const held = keysOf(t.fileOf);
  for (let i = 0; i < held.length; i++) if (!live.has(held[i])) t.fileOf.delete(held[i]);
  t.files.length = 0;
  listAppend(t.files, listMap(numbers, (n) => t.fileOf.get(n)));
}
// "When the contents of the drag data store item list change, or when the DataTransfer object becomes no longer
// associated with a drag data store": its types array made anew.
function typesOf(t) {
  const made = dom.dragStoreTypes(t.store, t.typesVersion);
  if (made !== null) {
    t.typesVersion = made[0];
    t.types = objectFreeze(listSlice(made, 1));
  }
  return t.types;
}

// The DataTransfer constructor: an empty store in read/write mode, dropEffect and effectAllowed "none".
export const DataTransfer = defineDataTransfer({
  construct(t) {
    t.store = new dom.DragDataStoreBase();
    t.fileOf = new InternalMap();
    t.itemOf = new InternalMap();
    t.types = null;
    t.typesVersion = null;
    t.files = newList();
    t.filesView = null;
    t.list = itemList.create(t);
    t.filesView = createFileList(t.files);
  },
  get_dropEffect: (dt) => dom.dragStoreEffect(storeOf(dt), DROP_EFFECT),
  set_dropEffect(dt, v) { dom.dragStoreSetEffect(storeOf(dt), DROP_EFFECT, v); },
  get_effectAllowed: (dt) => dom.dragStoreEffect(storeOf(dt), EFFECT_ALLOWED),
  set_effectAllowed(dt, v) { dom.dragStoreSetEffect(storeOf(dt), EFFECT_ALLOWED, v); },
  // setDragImage(): no drag image is drawn — a drag's feedback is no part of the page.
  setDragImage() {},
  get_types: (dt) => typesOf(transferOf(dt)),
  getData: (dt, format) => dom.dragStoreGetData(storeOf(dt), format),
  setData(dt, format, data) {
    const t = transferOf(dt);
    dom.dragStoreSetData(t.store, format, data);
    changed(t);
  },
  clearData(dt, format) {
    const t = transferOf(dt);
    dom.dragStoreClearData(t.store, format);
    changed(t);
  },
  // (…`files`, its FileList (`syncFiles`) — its file items' files, none once the store is gone or while protected — no
  // member here: a slot the generated binding reads, `filesView` (gen_bindings.mjs))
});

// A DataTransfer's store, as the engine's ops take it.
export const dataTransferStore = storeOf;
// A DataTransfer's store put in `mode` — null for the store gone, the drag over.
export function setDataTransferMode(dt, mode) {
  const t = transferOf(dt);
  dom.dragStoreSetMode(t.store, mode);
  syncFiles(t);
}
// …its effectAllowed set whatever its mode (a drag's own starts "uninitialized").
export function setEffectAllowed(dt, value) {
  dom.dragStoreSetEffect(storeOf(dt), EFFECT_ALLOWED, value, true);
}

// What the engine did to a DataTransfer's store taken in: "fire a DND event"'s mode for an event, a drag's seeding, its
// end (drag_and_drop.rs) — the items and the files are the store's again.
export const syncDataTransfer = (dt) => changed(transferOf(dt));

// The store of a DataTransfer of this realm and its items' files, as another realm's makes its own of the same drag
// (`transferOver`).
export const sharedTransfer = (dt) => {
  const t = transferOf(dt);
  return t.shared ??= { __proto__: null, store: t.store, fileOf: t.fileOf };
};
// …this realm's DataTransfer over another's, `shared`: one of each drag, as a drag's events in one document have (each realm's
// events carry an object of its own realm: Chrome, Firefox).
const transfersOver = new InternalWeakMap();
export function transferOver(shared) {
  let dt = transfersOver.get(shared);
  if (dt === undefined) {
    dt = new DataTransfer();
    const t = transferOf(dt);
    t.store = shared.store;
    t.fileOf = shared.fileOf;
    transfersOver.set(shared, dt);
  }
  return dt;
}
// A read-only DataTransfer of what `dt` holds, its strings and its files, which outlives the drag: the one a drop's
// InputEvents carry.
export function heldCopy(dt) {
  const from = transferOf(dt), copy = new DataTransfer(), t = transferOf(copy);
  dom.dragStoreCopyStrings(t.store, from.store);
  const numbers = dom.dragStoreFiles(from.store) ?? newList();
  for (let i = 0; i < numbers.length; i++) addFile(t, from.fileOf.get(numbers[i]));
  setDataTransferMode(copy, 'read-only');
  return copy;
}
