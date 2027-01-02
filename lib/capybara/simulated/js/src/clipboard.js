// The asynchronous clipboard (Clipboard API and events §7), generated from its IDL: `navigator.clipboard` — a Clipboard
// — and the ClipboardItems it reads and writes, over the session's one system clipboard, which the engine holds
// (system_clipboard.rs: every window's and frame's, kept across visits until the session resets) — the copy-then-paste
// round trip the driver needs (`copy_*_to_clipboard`, ProseMirror / Tiptap paste tests writing a ClipboardItem,
// Discourse's `cdp.copy_test_image` an image/png Blob beside a text/html placeholder), on one page or across them.

import { EventTarget, installEventHandlerAttrs } from './events.js';
import { Blob, File, blobSize, blobText, blobType, engineBytes, isBlob, sliceBlob } from './blob.js';
import { defineClipboard, defineClipboardItem } from './generated/bindings.js';
import {
  IntrinsicPromise,
  PLATFORM,
  pendingPromise,
  promiseAll,
  promiseThen,
  promiseThenChained,
  rejectedPromise,
  resolvedPromise,
  slotsOf
} from './webidl.js';
import { DOMException } from './dom-exception.js';
import {
  dom, hostObject, hostSteps, listBuild, listFilter, listFlatMap, listMap,
  pageList, realmHooks
} from './engine.js';
import { objectFreeze, objectKeys, stringSlice, stringStartsWith, stringToLowerCase } from './intrinsics.js';


// The system clipboard: one item, its representations a Blob for each type (by its type's essence; a web custom format
// "web " and its own) — and its change count, which a ClipboardItem read from it compares at getType(). Held by the
// engine as type and bytes pairs; the Blobs made of them kept here while the count says they are what it holds.
let cached = { count: -1, entries: { __proto__: null } };
let sessionPartition = null;
const partition = () => (sessionPartition ??= hostObject.sessionPartition());
function systemClipboard() {
  if (dom.clipboardCount(partition()) === cached.count) return cached;
  const held = dom.clipboardRead(partition());
  const entries = { __proto__: null };
  for (let k = 1; k + 1 < held.length; k += 2) {
    const type = held[k];
    entries[type] = new Blob([held[k + 1]], { type: stringStartsWith(type, 'web ') ? stringSlice(type, 4) : type });
  }
  cached = { count: held[0], entries };
  return cached;
}
const clipboardEntries = () => systemClipboard().entries;
// (…each Blob of `blobs` held under the key of `keys` at its index)
function writeClipboard(keys, blobs) {
  dom.clipboardWrite(partition(), listFlatMap(keys, (key, i) => [key, engineBytes(blobs[i])]));
  cached = { count: -1, entries: { __proto__: null } };
}

// The data types a page may write and read (§6.4, §6.5), and the key each is held under — the engine's
// (system_clipboard.rs `clipboardKey`: null for one no page may write).
const clipboardKey = (type) => dom.clipboardKey(type);
const knownType = (type) => clipboardKey(type) !== null;
// A representation's data as it resolves, converted to `(DOMString or Blob)` (Web IDL "react to a Promise<T>"): a Blob
// of any realm as it is, anything else its string.
function asData(v) {
  if (isBlob(v)) return v;
  if (typeof v === 'symbol') throw new TypeError('Cannot convert a Symbol value to a string');
  return String(v);
}

// A ClipboardItem's slots: its types (frozen, the same array each time) — each a MIME type serialized, a web custom
// format's after its "web " — its representations, `{data}`, at the same indexes, each's data a promise of a string or
// a Blob, its presentation style, and, for one read from the clipboard, the change count it was read at (null for one a
// page made).
const itemOf = (o) => slotsOf(o, 'ClipboardItem');
function fillItem(slots, types, data, presentationStyle, changeCountAtRead) {
  slots.types = objectFreeze(types);
  slots.representations = listMap(data, (data) => ({ data }));
  slots.presentationStyle = presentationStyle;
  slots.changeCountAtRead = changeCountAtRead;
}
export const ClipboardItem = defineClipboardItem({
  // The constructor steps (§7.2): its types the engine's (system_clipboard.rs `clipboardItemTypes`), which refuses what
  // is none.
  construct(slots, items, options) {
    const types = dom.clipboardItemTypes(listMap(items, (item) => item[0]));
    fillItem(slots, types, listMap(items, (item) => item[1]), options.presentationStyle, null);
  },
  // …and one read from the clipboard (`read`: its types, their data and the change count it was read at)
  init(slots, read) {
    fillItem(slots, read.types, read.data, 'unspecified', read.changeCount);
  },
  // getType(): its representation of the type — a string made a Blob of that type — or a NotFoundError; for an item
  // read from the clipboard, an InvalidStateError once the clipboard has changed since (stale data is never returned).
  getType(item, type) {
    const s = itemOf(item);
    const index = dom.clipboardItemIndex(s.types, type);
    if (index === undefined) {
      return rejectedPromise(new DOMException("Failed to execute 'getType' on 'ClipboardItem': The type was not found", 'NotFoundError'));
    }
    if (s.changeCountAtRead !== null && s.changeCountAtRead !== systemClipboard().count) {
      return rejectedPromise(new DOMException("Failed to execute 'getType' on 'ClipboardItem': The clipboard has changed since it was read.", 'InvalidStateError'));
    }
    // (…its data a Blob of the type — a read item's a new one of its bytes, an item's own a string's or the Blob it was
    // given — and a rejection a NotFoundError, as §7.2.3 says, whatever the page's promise rejected with)
    // (…a read item's one promise per type, however many times it is asked: §7.2.3's representations with resolvers)
    const representation = s.representations[index], asType = s.types[index];
    if (representation.blob) return representation.blob;
    const blob = promiseThen(representation.data, (v) => {
      const data = asData(v);
      if (typeof data === 'string') return new Blob([data], { type: asType });
      return s.changeCountAtRead === null ? data : sliceBlob(data, 0, blobSize(data), asType);
    }, () => {
      throw new DOMException("Failed to execute 'getType' on 'ClipboardItem': The type was not found", 'NotFoundError');
    });
    if (s.changeCountAtRead !== null) representation.blob = blob;
    return blob;
  },
  // (…a type as the clipboard names it alone: `TEXT/plain` and `text/plain;charset=utf-8` are none — Chrome, Firefox)
  // (…but a web custom format's in any case)
  supports: (self, type) => clipboardKey(type) === (stringStartsWith(type, 'web ') ? stringToLowerCase(type) : type)
});

// A representation's data as the Blob write() puts on the clipboard: a string one of its type — but no PNG, which the Clipboard API
// refuses with a NotAllowedError (Chrome 159 with a DataError, Firefox 162 with a TypeError).
const blobToWrite = (data, type) => {
  if (typeof data !== 'string') return data;
  if (type === 'image/png') throw new DOMException("Failed to execute 'write' on 'Clipboard': A string is no image/png data.", 'NotAllowedError');
  return new Blob([data], { type });
};

// The Clipboard: one per realm, `navigator.clipboard` ([SameObject]), made by the platform alone. Its reads and writes
// are the clipboard task source's: each settles in a task, as a browser's do.
const inTask = (steps) => new IntrinsicPromise((resolve, reject) => {
  realmHooks.setTimeout(() => {
    try { resolve(steps()); } catch (e) { reject(e); }
  }, 0);
});
// (…its text the bytes UTF-8 decoded natively, no page's TextDecoder in the way)
const textOf = blobText;
// …where the script may: the engine's (system_clipboard.rs `script_may_access`), as it is called — else a NotAllowedError.
// (…and never settled for a document no longer fully active: the permission check's answer, either way, is a task of
// that document's, which no event loop runs — Firefox's, measured)
const allowedTo = (write, what, steps) => {
  if (!dom.documentFullyActive()) return pendingPromise();
  if (dom.clipboardAllowed(partition(), write)) return steps();
  return rejectedPromise(new DOMException(`Failed to execute '${what}' on 'Clipboard': ${write ? 'Write' : 'Read'} permission denied.`, 'NotAllowedError'));
};
export const Clipboard = defineClipboard(EventTarget, {
  // read(): the clipboard's item, its representations' data each the Blob it holds — no items for an empty clipboard.
  // (…a string a copy event's page held under a type of its own is for a paste event, as Chrome's custom data: none here)
  read: () => allowedTo(false, 'read', () => inTask(() => {
    const { count, entries } = systemClipboard();
    const types = listFilter(objectKeys(entries), knownType);
    if (types.length === 0) return pageList();
    const data = listMap(types, (type) => resolvedPromise(entries[type]));
    return [new ClipboardItem(PLATFORM, { types, data, changeCount: count })];
  })),
  // readText(): its text/plain, UTF-8 decoded — the empty string where it has none, over the Clipboard API's text on
  // purpose ("Reject p with a "NotFoundError" DOMException"): Chrome and Firefox resolve with it, of an empty clipboard
  // and of one that holds an image or markup alone (measured 2026-12-24).
  readText: () => allowedTo(false, 'readText', () => inTask(() => {
    const blob = clipboardEntries()['text/plain'];
    return blob ? textOf(blob) : '';
  })),
  // write(): the item's representations — a string a Blob of its type — each of a type a page may write (else a
  // NotAllowedError, the clipboard untouched); no item writes nothing, and more than one, which the clipboard doesn't hold,
  // is refused, where the Clipboard API's text writes the first (Chrome 159 and Firefox 162: a NotAllowedError).
  write: (clipboard, data) => allowedTo(true, 'write', () => promiseThenChained(inTask(() => {
    if (data.length > 1) throw new DOMException("Failed to execute 'write' on 'Clipboard': Support for multiple ClipboardItems is not implemented.", 'NotAllowedError');
    return data[0];
  }), (item) => {
    if (!item) return undefined;
    const s = itemOf(item);
    const blobs = promiseAll(listMap(s.representations, (r, i) => promiseThen(r.data, (v) => blobToWrite(asData(v), s.types[i]), () => { throw new DOMException("Failed to execute 'write' on 'Clipboard': A representation's data was rejected.", 'NotAllowedError'); })));
    return promiseThenChained(blobs, (blobs) => {
      // (…the key each is held under the engine's — system_clipboard.rs `clipboardWriteKeys` — which refuses a type no
      // page may write, a Blob of another, and two of one key, not one dropped)
      const keys = dom.clipboardWriteKeys(s.types, listMap(blobs, blobType));
      writeClipboard(keys, blobs);
    });
  })),
  // writeText(): text/plain, as a UTF-8 Blob.
  writeText: (clipboard, text) => allowedTo(true, 'writeText', () => inTask(() => writeClipboard(['text/plain'], [new Blob([text], { type: 'text/plain' })]))),
  installEventHandlers: installEventHandlerAttrs
});
export const clipboard = new Clipboard(PLATFORM);

// The driver's own reads of the system clipboard, and the session's partition its writes take — the paste / copy / cut
// actions (dom-nodes.js) — through hooks, as the modules that use them are in import cycles with this one.
realmHooks.clipboardPartition = partition;
// …and what a session's driver, or a test's `test_driver.set_permission`, says of the clipboard's permissions.
hostSteps.setClipboardPermission = (name, state) => dom.clipboardSetPermission(partition(), name, state);
// The Files of a paste event's `clipboardData.files`: the clipboard's binaries, each a `File` (not a `Blob`) named by
// its kind and extension ("image.png"), as real browsers give them — which the engine picks and names
// (system_clipboard.rs `clipboardFiles`). Discourse's PM paste handler filters by `file.name` / `file.type` to decide
// between processing the binary and falling back to text/html.
hostSteps.clipboardFiles = function () {
  const entries = clipboardEntries(), files = dom.clipboardFiles(partition());
  return listBuild((add) => {
    for (let k = 0; k + 1 < files.length; k += 2) add(new File([entries[files[k]]], files[k + 1], { type: files[k] }));
  });
};
