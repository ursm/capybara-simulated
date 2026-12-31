// The form controls' members (HTML §4.10) that reflect no content attribute — the generated bindings take those
// (gen_bindings.mjs) — as the implementations dom-class-aliases.js installs them with. Each listed element's form owner
// and constraint validation are the shared `constraintValidationMembers`' and `formForControl`'s.

import {
  collectionElements, liveFormControlsCollection, liveHTMLCollection, liveOptionsCollection, optionsCollectionNamedItem,
  setOptionsCollectionIndex
} from './dom-collections.js';
import { ensureOptionSelInit, isFormAssociatedCustomElement, optionSelectednessSet, restoreFormStateOf, updateSelectedContent } from './custom-elements.js';
import {
  CHANGE_STEPS, buttonCommand, childNodeRemove, constraintValidationMembers, finishChanges, referencedElementOf, setReferencedElement, fieldsetControlElements,
  formCheckValidity, formNamedItem, formReportValidity, labelsOf, listOfOptions, resetForm, setLegacyElementObject,
  autofillOf, setTextControlValue, showPickerSteps, submissionURL, textFieldSelectionMembers, tokenListOf, setTextContent, textContentOf, insertBefore, appendChild, replaceChild, submitForm, runFormSubmit, setAttribute, createFactoryElement
} from './dom-nodes.js';
import { formDataOfEntries } from './form-data.js';
import { deserializeFromStorage, serializeForStorage } from './structured-clone.js';
import {
  controlLiveValue, formControlElements, formForControl, optionValue, optionsChanged,
  textareaRawValue
} from './form-helpers.js';
import {
  REFLECT_KEYWORDS_FORM_ENCTYPE, REFLECT_KEYWORDS_FORM_METHOD, legacyHTMLFormElement, legacyHTMLSelectElement
} from './generated/bindings.js';
import { engineWritten } from './mutation-observer.js';
import {
  optionSelectOf, rareDataOf, realmMember, sameObject, selectedIndexOf, selectedOptionsOf, selectOptionAt, selectOptionOfValue, setStateBit,
  STATE_SELECTED_DIRTY, STATE_SELECTED_INIT, parentOrHostOf, liveValueOf, setSelectedness, selectednessOf, getAttributeNS, setLiveValue
} from './native-query-shadow.js';
import { reflectEnum } from './reflect.js';
import { DOMException } from './dom-exception.js';
import { attrsOf, nidOf } from './node-identity.js';
import { dom, hostSteps, listBuild, listEvery, listIndexOf, listMap, NO_ARGUMENTS, pageList, realmHooks } from './engine.js';
import { arrayIsArray, mathMax, mathMin } from './intrinsics.js';
import { ADD_NOT_FOUND as OPTIONS_ADD_NOT_FOUND, ADD_IN_PLACE as OPTIONS_ADD_IN_PLACE } from './generated/engine/select_options.js';

export const listedElementMembers = {
  ...constraintValidationMembers,
  get_form: (control) => formForControl(control) || null
};

// An output element's value mode — "default" (its text is its default value) until its `value` is set, "value" after,
// until a form reset puts it back — and the default value it then holds apart: the engine's, the element's held value
// (`liveValueOf`, a control's live value), which is there in the value mode alone and is that default.
export const htmlOutputElementMembers = {
  ...listedElementMembers,
  get_htmlFor: tokenListOf('for'),
  get_type: () => 'output',
  get_defaultValue: (output) => liveValueOf(output) ?? textContentOf(output),
  // (…in the default mode its text, in the value mode only the default held apart)
  set_defaultValue(output, value) {
    if (liveValueOf(output) === undefined) setTextContent(output, value);
    else setLiveValue(output, value);
  },
  get_value: (output) => textContentOf(output),
  // (…the value mode set — the text it had frozen as its default — and its text replaced)
  set_value(output, value) {
    if (liveValueOf(output) === undefined) setLiveValue(output, textContentOf(output));
    setTextContent(output, value);
  },
  get_labels: labelsOf
};

export const htmlFieldSetElementMembers = {
  ...listedElementMembers,
  get_type: () => 'fieldset',
  // (…its listed-element descendants, live, the same collection every time)
  get_elements: sameObject('fieldsetElements', (fieldset) => liveHTMLCollection(() => fieldsetControlElements(fieldset)))
};

// A popover invoker's (PopoverTargetAttributes — a button's and an input's) popover, an element reference.
export const popoverTargetMembers = {
  get_popoverTargetElement: (el) => referencedElementOf(el, 'popoverTargetElement'),
  set_popoverTargetElement(el, value) { setReferencedElement(el, 'popoverTargetElement', value); }
};

export const htmlButtonElementMembers = {
  ...listedElementMembers,
  ...popoverTargetMembers,
  get_command: buttonCommand,
  get_commandForElement: (button) => referencedElementOf(button, 'commandForElement'),
  set_commandForElement(button, value) { setReferencedElement(button, 'commandForElement', value); },
  // (…its `formaction` as a URL — the document's address where it is absent or empty)
  get_formAction: (button) => submissionURL(button, attrsOf(button).formaction),
  // (…its type state, the engine's: element_state.rs `button_type`)
  get_type: (button) => dom.buttonType(nidOf(button)),
  get_labels: labelsOf
};

// (…its text: its descendant text, past HTML and SVG scripts, ASCII whitespace stripped and collapsed — the engine's)
const optionText = (option) => dom.optionText(nidOf(option));
export const htmlOptionElementMembers = {
  // `new Option(…)` (HTML §4.10.10) — Stimulus controllers / select refresh paths build replacement options with it.
  construct_Option(text, value, defaultSelected, selected) {
    const option = createFactoryElement('option');
    if (text !== '') setTextContent(option, text);
    if (value !== undefined) setAttribute(option, 'value', value);
    if (defaultSelected) setAttribute(option, 'selected', '');
    // Its SELECTEDNESS the 4th argument, the dirtiness flag left unset — NOT `o.selected =`, whose setter marks it
    // dirty: initialised, it is not re-derived from the `selected` content attribute, and not dirty, a later change of
    // that attribute still drives `.selected` (option-element-constructor "does not set dirtiness").
    setSelectedness(option, selected);
    setStateBit(option, STATE_SELECTED_INIT, true);
    return option;
  },
  // (…its select's form owner — an option is no listed element itself)
  get_form(option) {
    const select = optionSelectOf(option);
    return select ? (formForControl(select) || null) : null;
  },
  // (…its `label` attribute — in no namespace — else its text)
  get_label: (option) => getAttributeNS(option, null, 'label') ?? optionText(option),
  // (…a parsed `<option selected>` read before it is connected to a select reports its default)
  get_selected(option) {
    ensureOptionSelInit(option);
    return selectednessOf(option) === true;
  },
  // (…dirty from now on, so its `selected` attribute drives it no more; its select re-runs the selectedness algorithm —
  // a single select's other options deselected, one with none selected given its default. But one of a select set to what
  // it is already is left as it was, where HTML has it dirty and its select reset: Chrome and Firefox — but for the
  // `<selectedcontent>`, which follows as HTML says: Firefox has none)
  set_selected(option, value) {
    ensureOptionSelInit(option);
    const select = optionSelectOf(option);
    if (select && selectednessOf(option) === value) {
      updateSelectedContent(select);
      return;
    }
    setStateBit(option, STATE_SELECTED_DIRTY, true);
    setSelectedness(option, value);
    optionSelectednessSet(option);
    engineWritten();
  },
  // (…its `value` attribute — in no namespace — else its text)
  get_value: optionValue,
  get_text: optionText,
  set_text(option, value) { setTextContent(option, value); },
  // (…its place in its select's list of options; 0 with no select)
  get_index(option) {
    const select = optionSelectOf(option);
    return select ? mathMax(0, listIndexOf(listOfOptions(select), option)) : 0;
  }
};

// A textarea's: its raw value — its child text until a set, typing or setRangeText dirties it — its default (its child
// text), the autofill processing model's answer for its `autocomplete`, and the text field selection API. (The "first
// newline removal" is the parsers': its text node lacks the leading line break already, so the value reads it as it is
// — Avo's KeyValueField stores a JSON blob in a hidden textarea and parses its value.)
export const htmlTextAreaElementMembers = {
  ...listedElementMembers,
  ...textFieldSelectionMembers,
  get_autocomplete: (textarea) => autofillOf(textarea),
  get_type: () => 'textarea',
  get_defaultValue: textareaRawValue,
  set_defaultValue(textarea, value) { setTextContent(textarea, value); },
  get_value: (textarea) => controlLiveValue(textarea),
  set_value: (textarea, value) => setTextControlValue(textarea, value),
  // (…its value's length in UTF-16 code units)
  get_textLength: (textarea) => controlLiveValue(textarea).length,
  get_labels: labelsOf
};

// HTMLSelectElement's members (HTML §4.10.7) no attribute reflects, as dom-class-aliases.js installs them with the
// generated binding: its options (a live HTMLOptionsCollection, the same one every time — jQuery's `.val()` reads it
// by index, Avo's city-in-country `options.remove(0)`s it), length, add / item / namedItem / remove, selectedIndex,
// selectedOptions and value over its options' selectedness, type, autocomplete, labels, picker, and the listed
// elements' form owner and constraint validation. Its indices are its options' — a legacy platform object (Web IDL
// §3.9) each select is, made of these members (`setLegacyElementObject` below).
// What HTMLOptionsCollection does through its select — as the select's own members do it, never through those, which a
// page may replace: the tree changes, the engine's (select_options.rs) — `count` blank options appended at once (one
// fragment of them, as HTML says), the options at `from`..`to` of the list removed, the last first, the list grown or
// shrunk to a `length` (to no more than 100,000, a greater one changing nothing), an option added — and its selected
// index read and set.
const optionChanges = {
  selectedIndex: (select) => selectedIndexOf(select),
  setSelectedIndex: (select, index) => selectednessPicked(select, selectOptionAt(select, index)),
  setLength(select, length) {
    const made = dom.optionsSetLength(nidOf(select), length, CHANGE_STEPS);
    if (made !== undefined) finishChanges(made, 1);
  },
  remove(select, from, to = from + 1) {
    const made = dom.optionsRemove(nidOf(select), from, to, CHANGE_STEPS);
    if (made !== undefined) finishChanges(made, 1);
  },
  // (…HTML "setting a new indexed property value" to an option: the list padded up to `index` and the option appended
  // to the select, or put in the place of the index-th option, in that one's parent — select_options.rs `optionsPlace`)
  setAt(select, index, option) {
    const made = dom.optionsPlace(nidOf(select), index, CHANGE_STEPS);
    if (made === undefined) return;
    finishChanges(made, 1);
    const old = made[0];
    if (old === null) appendChild(select, option);
    else replaceChild(parentOrHostOf(old), option, old);
  },
  // (…HTMLOptionsCollection.add: the new one inserted before the reference child the engine finds of `before` — an
  // index into the list of options or an element of the select's, a NotFoundError for one outside it — in its parent,
  // the optgroup of a nested one; appended to the select where it is none or out of range, kept where it is itself:
  // select_options.rs `optionsAddReference`)
  add(select, element, before) {
    const reference = dom.optionsAddReference(nidOf(select), element, before);
    if (reference === OPTIONS_ADD_NOT_FOUND) {
      throw new DOMException('The node before which the new node is to be inserted is not a child of this node.', 'NotFoundError');
    }
    if (reference === OPTIONS_ADD_IN_PLACE) return;
    insertBefore(reference !== null ? parentOrHostOf(reference) : select, element, reference);
  }
};
const selectOptions = sameObject('options', (select) => liveOptionsCollection(select, () => listOfOptions(select), optionChanges));
// (…a selectedness change made by script: `:checked` / `:selected` memos and the settle key moved as the engine wrote
// it — dom.rs `set_state` — and the select's `<selectedcontent>` follows, even a detached one's, appended without a
// connect pass)
function selectednessChanged(select) {
  engineWritten();
  updateSelectedContent(select);
}
export const htmlSelectElementMembers = {
  ...listedElementMembers,
  get_labels: labelsOf,
  showPicker: showPickerSteps,
  get_autocomplete: (select) => autofillOf(select),
  get_type: (select) => (attrsOf(select).multiple != null ? 'select-multiple' : 'select-one'),
  get_options: selectOptions,
  get_length: (select) => collectionElements(selectOptions(select)).length,
  // (…an option set at an index its options collection's, as HTML's setter steps say)
  setter: (select, index, option) => setOptionsCollectionIndex(selectOptions(select), index, option),
  // (…HTMLOptionsCollection's: `optionChanges.setLength`)
  set_length: (select, n) => optionChanges.setLength(select, n),
  add: (select, element, before) => optionChanges.add(select, element, before),
  item(select, index) {
    const options = collectionElements(selectOptions(select));
    return index < options.length ? options[index] : null;
  },
  namedItem: (select, name) => optionsCollectionNamedItem(selectOptions(select), name),
  // (…its two overloads: ChildNode's remove() the select itself detached; remove(index) its index-th option's)
  remove_none: (select) => childNodeRemove(select),
  remove_index: (select, index) => { if (index >= 0) optionChanges.remove(select, index); },
  // (…the first selected option's index, -1 with none)
  get_selectedIndex: selectedIndexOf,
  // (…every option deselected and the index-th selected, dirty — out of range none, not re-defaulted: -1 reads back)
  set_selectedIndex: (select, index) => selectednessPicked(select, selectOptionAt(select, index)),
  get_selectedOptions: sameObject('selectedOptions', (select) => liveHTMLCollection(() => selectedOptionsOf(select))),
  // (…the first selected option's value — a DOMString even for a multiple select — '' with none: Redmine's
  // `updateIssueFrom` serializes the form through it)
  get_value(select) {
    const parts = selectedOptionsOf(select, true), first = parts[0];
    return first === undefined ? '' : optionValue(first);
  },
  // (…the first option of that value selected, dirty, every other deselected — as a user's pick, not through the
  // `selected` attribute; with no match none, not re-defaulted, as Chrome)
  set_value: (select, value) => selectednessPicked(select, selectOptionOfValue(select, value))
};
// …what the engine picked: the options whose selectedness changed, which the select shows laid out in it and
// `:checked` matches.
function selectednessPicked(select, changed) {
  optionsChanged(changed);
  selectednessChanged(select);
}

// HTMLFormElement's members (HTML §4.10.3) no attribute reflects, as dom-class-aliases.js installs them with the
// generated binding: its action (a URL, the document's address where it is absent or empty), method / enctype
// (limited to known values), elements and length, relList, and submitting, requesting submission, resetting and
// validating it. Its indices and names are its controls' — a legacy platform object
// (Web IDL §3.9) each form is: `legacyHTMLFormElement`. Rails-UJS's `handleMethod` builds a form with `form.method = 'post'` / `form.action = href`.
const formElements = sameObject('formElements', (form) => liveFormControlsCollection(() => formControlElements(form)));
export const htmlFormElementMembers = {
  get_action: (form) => submissionURL(form, attrsOf(form).action),
  get_method: (form) => reflectEnum(form, 'method', REFLECT_KEYWORDS_FORM_METHOD),
  set_method(form, value) { setAttribute(form, 'method', value); },
  get_enctype: (form) => reflectEnum(form, 'enctype', REFLECT_KEYWORDS_FORM_ENCTYPE),
  set_enctype(form, value) { setAttribute(form, 'enctype', value); },
  // (…`encoding`, the legacy name of `enctype`)
  get_encoding: (form) => htmlFormElementMembers.get_enctype(form),
  set_encoding: (form, value) => htmlFormElementMembers.set_enctype(form, value),
  get_elements: formElements,
  get_length: (form) => collectionElements(formElements(form)).length,
  // (…its indexed and named properties: its listed elements — `elements`' — by index; a control a name names, the past
  // names map's too, by name: dom-nodes.js `formNamedItem`)
  getter(form, index) {
    const controls = collectionElements(formElements(form));
    return index < controls.length ? controls[index] : null;
  },
  namedGetter: formNamedItem,
  // (…none of its names among its own keys: Web IDL's [[OwnPropertyKeys]] lists the supported property names of any legacy
  // platform object, which Chrome 159 and Firefox 162 do of every other one, and of a form's neither)
  supportedNames: () => NO_ARGUMENTS,
  get_relList: tokenListOf('rel'),
  // (…the "submit a form" algorithm from the submit() method: no submit event, no constraint validation — but its
  // entry list (and `formdata`) all the same. The intent rides a global slot the click resolver reads: Rails-UJS's
  // data-method chain ends in form.submit() inside a click handler)
  submit: realmMember('submitForm', (form) => { runFormSubmit(form, null, true); }),
  // (…a submit button the form owns, or none — a TypeError for another element, a NotFoundError for another form's —
  // then submitted interactively: constraint validation and the submit event)
  requestSubmit: realmMember('requestSubmit', (form, submitter) => {
    if (submitter != null) dom.checkSubmitter(nidOf(form), nidOf(submitter), "Failed to execute 'requestSubmit' on 'HTMLFormElement'");
    submitForm(form, submitter ?? null, true);
  }),
  reset: realmMember('resetForm', resetForm),
  checkValidity: realmMember('checkFormValidity', formCheckValidity),
  reportValidity: realmMember('reportFormValidity', formReportValidity)
};
// …the legacy platform objects a form and a select are, of those members (dom-nodes.js makes each of the element)
setLegacyElementObject('form', legacyHTMLFormElement(htmlFormElementMembers));
setLegacyElementObject('select', legacyHTMLSelectElement(htmlSelectElementMembers));

// A document's controls' persisted user state (form_state.rs): what each remembers, which the host keeps with the
// session history entry the document is navigated away from (`capturePersistedState`, serialized: the bytes the entry
// keeps), and puts back into the controls of the document fetched again for it (`restoreFormState`) — the same
// controls, in the same order, each given what it remembered where it would remember the same kind of thing now. Put
// back as a script's write would put it — dirty, with no `input` or `change` — a select's options as a user's pick. Its
// form-associated custom elements are a list of their own — every element that may be one, defined or not — each one's
// state, the one its internals were last given, handed back to its formStateRestoreCallback with "restore"
// (`restoreFormStateOf`): a string, or a FormData of strings (one holding a File is not kept).
// (…with where its viewport is, which entry `entry` keeps itself: document_scroll.rs `keepScroll`)
hostSteps.capturePersistedState = function (entry) {
  const doc = globalThis.document;
  if (!doc) return null;
  dom.keepScroll(entry);
  const custom = listBuild((add) => eachPersistedCustomElement(doc, (el, kept) => {
    add(kept && isFormAssociatedCustomElement(el) ? keptFormState(rareDataOf(el)?.formState) : null);
  }));
  return serializeForStorage({ controls: dom.persistedFormState(nidOf(doc)), custom });
};
// (…a state as the host keeps it: `{state}` for a string, `{entries}` for a FormData's, null for none it can keep)
function keptFormState(state) {
  if (typeof state === 'string') return { state };
  if (arrayIsArray(state) && listEvery(state, (entry) => typeof entry[1] === 'string')) return { entries: listMap(state, (e) => [e[0], e[1]]) };
  return null;
}
hostSteps.restoreFormState = function (serialized) {
  const doc = globalThis.document;
  if (!doc || serialized == null) return;
  const state = deserializeFromStorage(serialized);
  restoreControls(doc, state.controls);
  const custom = state.custom || pageList();
  let i = 0;
  eachPersistedCustomElement(doc, (el, kept) => {
    const saved = custom[i++];
    if (saved != null && kept) restoreFormStateOf(el, saved.entries ? formDataOfEntries(saved.entries) : saved.state);
  });
};
// (…the document's elements that are or may become form-associated custom elements, each with whether its state is
// kept: form_state.rs `persisted_custom_elements`)
function eachPersistedCustomElement(doc, fn) {
  const list = dom.persistedCustomElements(nidOf(doc));
  for (let i = 0; i < list.length; i += 2) fn(list[i], list[i + 1]);
}
// (…each control's put back by the engine — form_state.rs `restoreFormControl` — in order, each select's options whose
// selectedness changed then shown and its `<selectedcontent>` following before the next is, and each text control whose
// cursor moved owed its `selectionchange`)
function restoreControls(doc, state) {
  if (!arrayIsArray(state) || state.length === 0) return;
  const controls = dom.persistedStateControls(nidOf(doc));
  for (let i = 0; i < mathMin(controls.length, state.length); i++) {
    const c = controls[i], restored = dom.restoreFormControl(nidOf(c), state[i]);
    if (restored === true) realmHooks.scheduleSelectionChange(c);
    else if (restored !== undefined) selectednessPicked(c, restored);
  }
  engineWritten();
}
