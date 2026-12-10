// FormData (XMLHttpRequest Standard), generated from its IDL: its entry list — pairs of a name and a value, a string or
// a File. `new FormData(form, submitter?)` is a form's entry list, constructed by the ordered walk of its controls (HTML
// "construct the entry list", form-fields.js `realmHooks.constructEntryList`, which the form's submission shares) and the
// `formdata` event fired at it. Rails-UJS's `data-remote` multipart path constructs `FormData(form)` and at once calls
// `xhr.send(fd)`.

import { FORM_CONSTRUCTING_ENTRY_LIST, elementFlag, setElementFlag } from './element-flags.js';
import { fireEvent }                                         from './dispatch.js';
import { defineFormData }           from './generated/bindings.js';
import { NO_ARGUMENTS, makeSlots, objectCreate, slotsOf }    from './webidl.js';
import { File, blobType, fileLastModified, fileName, isFile } from './blob.js';
import { FormDataEvent }                                     from './events.js';
import { isSubmitButton, formForControl }                    from './form-helpers.js';
import { DOMException } from './dom-exception.js';
import { nidOf } from './node-identity.js';
import { nodeDocumentOf } from './native-query-shadow.js';
import { documentEncoding } from './base-url.js';
import { dom, listFilter, listFind, listFindIndex, listMap, listPush, listSlice, listSome, newList, realmHooks } from './engine.js';
import { exposeInterface } from './webidl.js';
import { stringToWellFormed } from './intrinsics.js';

// (…a Blob value a File of this realm — of `filename` where one is given, else of a File's own name or "blob" — but a
// File given no filename the entry's as it is; any realm's blob, told by its slots)
function blobEntry(blob, filename) {
  if (isFile(blob) && filename === undefined) return blob;
  const name = filename !== undefined ? filename : isFile(blob) ? fileName(blob) : 'blob';
  return new File([blob], name, { type: blobType(blob), lastModified: isFile(blob) ? fileLastModified(blob) : undefined });
}

const formDataOf = (o) => slotsOf(o, 'FormData');
export const isFormData = (o) => formDataOf(o) !== undefined;
// A FormData's entry list: its [name, value] pairs, a value a string or a File — what a submission or a body encodes,
// read here rather than through the iterator a page may have replaced.
export const formDataEntries = (fd) => formDataOf(fd).list;
function formData(o, list) {
  makeSlots(o, 'FormData').list = list;
  return o;
}

// A FormData of an entry list — `[name, value]` pairs — the page's own `FormData` and `append` never asked.
export const formDataOfEntries = (list) => formData(objectCreate(FormData.prototype), listMap(list, (entry) => [entry[0], entry[1]]));
// The FormData a form's submission encodes (form submission's "construct the entry list"): its submitter not checked
// again, and the list constructed in the form's submission encoding (a `_charset_` control's value: the engine's,
// form_entries.rs `formSubmission`), where a script's FormData's is UTF-8.
export function submissionFormData(form, submitter) {
  const doc = nodeDocumentOf(form);
  const encoding = dom.formSubmission(nidOf(form), -1, doc ? documentEncoding(doc) : 'UTF-8')[5];
  return construct(formData(objectCreate(FormData.prototype), newList()), form, submitter, encoding);
}
function construct(fd, form, submitter, encoding) {
  // HTML "construct the entry list" step 1: a form already constructing its entry list (we're inside its `formdata`
  // handler) makes it return null, and the FormData constructor throw InvalidStateError — a handler that does
  // `new FormData(e.target)` would recurse (formdata-event re-entrancy).
  if (elementFlag(form, FORM_CONSTRUCTING_ENTRY_LIST)) {
    throw new DOMException("Failed to construct 'FormData': The form is constructing its entry list.", 'InvalidStateError');
  }
  // The form OBJECT is passed (not its handle): a cross-realm `new FormData(iframeForm)` constructs the list in this
  // realm for a form whose handle lives in the child's registry. The submitter's name/value lands at the control's tree
  // position with the walk's image-button `.x`/`.y` and disabled-exemption handling. The pairs come back in tree order
  // and carry live Files (a file control's selection, a form-associated custom element's submission value) — of the
  // CHILD realm for a cross-realm form, so a value is told a string by its type, not a File by `instanceof` — and only
  // the strings are converted to scalar values (an unpaired surrogate U+FFFD); `_charset_` is already resolved to the
  // encoding by the walk.
  const list = formDataOf(fd).list;
  const entries = realmHooks.constructEntryList(form, submitter ?? 0, encoding) || NO_ARGUMENTS;
  for (let i = 0; i < entries.length; i++) {
    const value = entries[i][1];
    listPush(list, [stringToWellFormed(entries[i][0]), typeof value === 'string' ? stringToWellFormed(value) : value]);
  }
  // The `formdata` event's `formData` is a SEPARATE FormData sharing this entry list while it fires (a handler's
  // mutations land in it); afterwards this one takes a CLONE — so a mutation of the event's object after the event does
  // not leak into it (HTML "construct the entry list": fire at `formData`, return a clone of the entry list). The form's
  // constructing-entry-list flag is set meanwhile: a submit of any kind (form.submit() included) re-entered from a
  // handler bails (the submit algorithm checks it at step 2), and a re-entrant `new FormData(form)` throws (above).
  // Saved and restored, as a construction nested in one may have set it already.
  const eventFormData = formData(objectCreate(FormData.prototype), list);
  const wasConstructing = elementFlag(form, FORM_CONSTRUCTING_ENTRY_LIST);
  setElementFlag(form, FORM_CONSTRUCTING_ENTRY_LIST, true);
  try {
    fireEvent(form, new FormDataEvent('formdata', { __proto__: null, bubbles: true, cancelable: false, formData: eventFormData }));
  } catch (_) {
  } finally {
    setElementFlag(form, FORM_CONSTRUCTING_ENTRY_LIST, wasConstructing);
  }
  formDataOf(fd).list = listSlice(formDataOf(eventFormData).list);
  return fd;
}

// The entry list stays RAW: newlines are normalized not here but by the submission's encoders
// (newline-normalization.html / constructing-form-data-set.html assert a stored name / value keeps a bare CR / LF).
function append(fd, name, value) {
  listPush(formDataOf(fd).list, [name, value]);
}
// `set` replaces the FIRST entry of the name, in place, and removes the rest; none, the entry is appended.
function set(fd, name, value) {
  const s = formDataOf(fd);
  const first = listFindIndex(s.list, (e) => e[0] === name);
  if (first < 0) {
    listPush(s.list, [name, value]);
    return;
  }
  s.list = listFilter(s.list, (e, i) => i <= first || e[0] !== name);
  s.list[first] = [name, value];
}
export const FormData = defineFormData({
  construct(slots, form, submitter) {
    slots.list = newList();
    if (form === undefined) return;
    // A submitter must be a submit button (TypeError otherwise) of this form (NotFoundError otherwise) — the checks
    // requestSubmit() makes.
    if (submitter !== null) {
      if (!isSubmitButton(submitter)) {
        throw new TypeError("Failed to construct 'FormData': The specified element is not a submit button.");
      }
      if (formForControl(submitter) !== form) {
        throw new DOMException("Failed to construct 'FormData': The specified element is not owned by this form element.", 'NotFoundError');
      }
    }
    construct(slots.owner, form, submitter, 'UTF-8');
  },
  append_name_value: append,
  append_name_blobValue_filename: (fd, name, blob, filename) => append(fd, name, blobEntry(blob, filename)),
  delete(fd, name) {
    const s = formDataOf(fd);
    s.list = listFilter(s.list, (e) => e[0] !== name);
  },
  get(fd, name) {
    const entry = listFind(formDataOf(fd).list, (e) => e[0] === name);
    return entry ? entry[1] : null;
  },
  getAll: (fd, name) => listMap(listFilter(formDataOf(fd).list, (e) => e[0] === name), (e) => e[1]),
  has: (fd, name) => listSome(formDataOf(fd).list, (e) => e[0] === name),
  set_name_value: set,
  set_name_blobValue_filename: (fd, name, blob, filename) => set(fd, name, blobEntry(blob, filename)),
  pairs: formDataEntries
});

exposeInterface('FormData', FormData);
