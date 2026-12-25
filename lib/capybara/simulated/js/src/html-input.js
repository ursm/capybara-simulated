// HTMLInputElement's members (HTML §4.10.5) that reflect no content attribute — the generated binding takes those
// (gen_bindings.mjs) — as the implementation dom-class-aliases.js installs it with: its type and value by the type's
// value mode, its checkedness, its files, its number and date views and steps, its list, its picker, and the members
// the listed elements and the text controls share (html-forms.js, dom-nodes.js).

import {
  labelsOf, runComboboxFilter, autofillOf, setTextControlValue, showPickerSteps,
  submissionURL, textFieldSelectionMembers, setAttribute, madeBy
} from './dom-nodes.js';
import { listedElementMembers, popoverTargetMembers } from './html-forms.js';
import { createFileList, filesOf } from './file-list.js';
import { chooseFiles, fileName } from './blob.js';
import { inputTypeState, setCheckedness } from './form-helpers.js';
import { MODE_FILENAME, MODE_VALUE } from './generated/engine/input_types.js';
import {
  checkednessOf, STATE_INDETERMINATE, hasState, setStateBit, selectedFilesOf, setSelectedFiles, rareDataOf, REALM
} from './native-query-shadow.js';
import { IntrinsicDate } from './webidl.js';
import { attrsOf, nidOf } from './node-identity.js';
import { dom, newList, NO_ARGUMENTS, pageList } from './engine.js';
import { numberIsNaN, reflectApply } from './intrinsics.js';

// The type keyword (`type` limited to known values, text its missing and invalid value default): its type state, the
// engine's.
const inputType = inputTypeState;
// (…a Date of any realm: one whose time value the intrinsic method reads)
function isDate(value) {
  try { reflectApply(IntrinsicDate.prototype.getTime, value, NO_ARGUMENTS); return true; } catch (_) { return false; }
}

// An input's value, the engine's by its type's value mode (input_value.rs `input_value`: an attribute, or a live value
// sanitized by the type), but a file input's: its first file's name behind the `C:\fakepath\` prefix, '' with none.
export function inputValue(input) {
  const value = dom.inputValueOf(input);
  if (value !== null) return value;
  const file = (selectedFilesOf(input) || pageList())[0];
  return file ? 'C:\\fakepath\\' + fileName(file) : '';
}
// …and set, by its type's value mode (input_value.rs `inputValueWrite`): a file input's files cleared; a "value" mode
// type's live value (setTextControlValue); a "default" mode type's `value` attribute. A filter combobox re-filters its
// select or datalist on every value change (`filter=` / `list=`).
function setInputValue(input, value) {
  const mode = dom.inputValueWrite(input, value);
  if (mode === MODE_FILENAME) {
    setSelectedFiles(input, newList());
    return;
  }
  if (mode === MODE_VALUE) setTextControlValue(input, value, inputValue(input));
  else setAttribute(input, 'value', value);
  runComboboxFilter(input);
}

// (…by `delta` steps: input_value.rs `inputStep`) — whether its value changed.
export function stepInput(input, delta, method = delta < 0 ? 'stepDown' : 'stepUp', write = setInputValue) {
  const before = inputValue(input);
  const next = dom.inputStep(input, delta, method);
  if (next !== null) write(input, next);
  return inputValue(input) !== before;
}

export const htmlInputElementMembers = {
  ...listedElementMembers,
  ...textFieldSelectionMembers,
  ...popoverTargetMembers,
  get_labels: labelsOf,
  // (…its `type` attribute's change steps — value mode migration, re-sanitizing, the selection and radio group — run
  // however it is set)
  get_type: inputType,
  set_type(input, value) { setAttribute(input, 'type', value); },
  get_value: inputValue,
  set_value: setInputValue,
  // (…its checkedness — not the `checked` attribute, its default: dirtied by a set; a radio checked its group's others
  // unchecked, the engine's as it writes it)
  get_checked: checkednessOf,
  set_checked(input, value) { setCheckedness(input, value); },
  // (…no content attribute: an `:indeterminate` state of its own)
  get_indeterminate: (input) => hasState(input, STATE_INDETERMINATE),
  set_indeterminate(input, value) {
    if (hasState(input, STATE_INDETERMINATE) === value) return;
    setStateBit(input, STATE_INDETERMINATE, value);
  },
  // (…a file input's selected files, the same FileList until the selection is replaced; null for any other type)
  get_files(input) {
    if (inputType(input) !== 'file') return null;
    if (selectedFilesOf(input) == null) setSelectedFiles(input, newList());
    // (…kept in its rare data with the selection it lists)
    const rare = rareDataOf(input, true);
    if (!rare.fileList || rare.fileListOf !== selectedFilesOf(input)) {
      rare.fileList = madeBy(input, 'fileList', selectedFilesOf(input));
      rare.fileListOf = selectedFilesOf(input);
    }
    return rare.fileList;
  },
  // (…a FileList of any realm shared, not copied — `input.files = dataTransfer.files`; null leaves the selection)
  set_files(input, value) {
    if (value == null || inputType(input) !== 'file') return;
    chooseFiles(input, filesOf(value));
    const rare = rareDataOf(input, true);
    rare.fileList = value;
    rare.fileListOf = selectedFilesOf(input);
  },
  // (…its `list` id's datalist in its own tree — its shadow root's, its document's, a disconnected subtree's — where
  // `list` applies to its type: none for a password field, a checkbox, a button… (Chrome))
  get_list: (input) => dom.listAttribute(nidOf(input)),
  get_valueAsNumber: (input) => dom.inputValueAs(input, false),
  // (…an infinite value a TypeError, before the type's applicability)
  set_valueAsNumber(input, value) {
    if (value === Infinity || value === -Infinity) {
      throw new TypeError("Failed to set the 'valueAsNumber' property on 'HTMLInputElement': The value provided is infinite.");
    }
    setInputValue(input, dom.inputValueFrom(input, value, false));
  },
  get_valueAsDate(input) {
    const time = dom.inputValueAs(input, true);
    return numberIsNaN(time) ? null : new IntrinsicDate(time);
  },
  // (…an `object?`: a non-Date — of any realm — a TypeError, before the type's applicability; null or an invalid Date
  // the empty value)
  set_valueAsDate(input, value) {
    if (value != null && !isDate(value)) {
      throw new TypeError("Failed to set the 'valueAsDate' property on 'HTMLInputElement': The provided value is not a Date.");
    }
    setInputValue(input, dom.inputValueFrom(input, value == null ? NaN : reflectApply(IntrinsicDate.prototype.getTime, value, NO_ARGUMENTS), true));
  },
  stepUp(input, n) { stepInput(input, n, 'stepUp'); },
  stepDown(input, n) { stepInput(input, -n, 'stepDown'); },
  showPicker: showPickerSteps,
  // (…its `formaction` as a URL — the document's address where it is absent or empty)
  get_formAction: (input) => submissionURL(input, attrsOf(input).formaction),
  // (…the autofill processing model's answer; a hidden input's is the anchor mantle's)
  get_autocomplete: (input) => autofillOf(input),
  // (…an image button's as an `<img>`'s; any other type has no image available, so 0)
  get_width: (input) => dom.imageSize(input, false),
  get_height: (input) => dom.imageSize(input, true)
};
// (…the FileList another realm's code asks of an input this one made)
REALM.fileList = createFileList;
