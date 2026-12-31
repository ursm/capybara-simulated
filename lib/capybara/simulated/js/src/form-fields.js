// Form-field mutations — the Ruby-side Capybara DSL (`fill_in 'X', with: 'Y'`, `choose`, `select`, `send_keys`) ends up
// routed through these host steps, each one host call from Ruby: the keyboard's gestures the engine sequences
// (keys.rs `KeyGesture`) played, an option picked, files attached.

import { NODE_CDATA, NODE_ELEMENT, NODE_TEXT, isHtml } from './constants.js';
import { handleOf, lookup }           from './handles.js';
import { dispatchEventForUserAction } from './dispatch.js';
import { engineWritten } from './mutation-observer.js';
import { feedStyleEngineSheets, styleEngineCaretEdge } from './cascade.js';
import { ensureInView, ensureLayout, forgetCaretMove, rememberCaretMove, revealCaret, revealOption } from './layout.js';
import { File, blobByteArray, blobFileReference, blobType, chooseFiles, fileName, isFile, pickedFile } from './blob.js';
import { updateSelectedContent } from './custom-elements.js';
import { SELECT_HAS_SELECTED_CONTENT, elementFlag } from './element-flags.js';
import { formDataEntries } from './form-data.js';
import {
  contenteditableHost, isContenteditable, controlLiveValue,
  setControlLiveValue, typeIntoControl, moveTextEntryCursor, controlEdited, editControl,
  isActuallyDisabled, markUserValidity, optionsChanged, selectedCoordinateOf, inputTypeState
} from './form-helpers.js';
import {
  childCountOf, htmlAncestorOf, sanitizedValueOf, TYPE_OVER, editValue, rareDataOf, nodeDocumentOf, optionSelectOf, selectednessOf
} from './native-query-shadow.js';
import { Event, InputEvent, KeyboardEvent, eventState } from './events.js';
import {
  commitChangeKeepingFocus, deleteInEditingHost, deleteRangeContents, deletionTargetRanges, keyboardCommand, runComboboxFilter,
  insertInEditingHost, rangeCollapsed, rangeStart,
  activeElementOf, selectEverything, submissionURL, formActionURL, formsRefused, popupRefused, nodeContains, clickElement, focusElement, focusAndShow, submitForm, setAttribute, focusViewport
} from './dom-nodes.js';
import { selectionStarts } from './selection.js';
import { isConnected } from './walk.js';
import { attrsOf, nidOf, nodeTypeOf } from './node-identity.js';
import { documentEncoding } from './base-url.js';
import {
  builtList, dom, hostSteps, listFlatMap, listMap, listOf, listPush, newList, pageList,
  realmGlobalOf, realmHooks, stepsOf
} from './engine.js';
import { SPIN_NAVIGATION, holdTimersActive } from './timers.js';
import { arrayIsArray, mathMax, mathMin } from './intrinsics.js';
// keys.rs's own numbers and names: a gesture's kind and how a batch of it ends; its steps' kinds; an InputEvent's flags —
// its target ranges the selection's or a deletion's, back or forward, of a character or a word; PLAIN: an `input` that
// is no InputEvent — how a WRITE writes: its live value as given, sanitized first, or its `value` attribute
import {
  SEND_KEYS, SET, KEY_DOWN, KEY_UP, RELEASE, MORE, DONE,
  KEY, INPUT, FOCUS, BLUR, CARET_END, CARET_LAST, CLOSE, ARROW, OPTION_KEY_STEP, COMBOBOX, STEP_VALUE, COMMIT, ACTIVATE, SUBMIT, SELECTION, MOVE,
  INSERT, DELETE, TYPE, EDIT_CONTROL, FOCUS_NAV, SELECT_ALL_STEP, CLIPBOARD, WRITE, PICK as PICK_STEP, CLICK_RESOLVE,
  CLEAR_HOST, COMMAND, REVEAL_FOCUS, SCROLL, PICKER_STEP, FOCUS_OPTION, ACCESS_KEY, TURN, SET_EVENTS, SWITCH, CTRL, META, ALT, SHIFT,
  CANCELABLE, TARGET_SELECTION, PLAIN, TARGET_DELETION, DELETION_FORWARD, DELETION_WORD, WRITE_LIVE, WRITE_SANITIZED,
  MOVE_EXTEND as KEY_MOVE_EXTEND
} from './generated/engine/keys.js';
import { TO_VALUE, TO_EDIT, TO_SCROLL, TEXT_WANTED, KEEP, REVEAL, PAGED } from './generated/engine/caret_moves.js';
import { LAY_OUT_AROUND } from './generated/engine/walk_ops.js';
import { PICK, UNPICK, ALONE, TOGGLE } from './generated/engine/validity.js';
import { ENTRY_TEXT, ENTRY_FILES } from './generated/engine/form_entries.js';

// The keyboard's gestures — `send_keys`' keys, Capybara's `set`, the WPT testdriver's key actions — played as the engine
// sequences them (keys.rs `KeyGesture`): which event, at what, with which key and modifiers, and whether at all, and
// which default action runs, all decided there, each step as the page stands once the one before ran; each taken here
// as it says, a batch of them at a time, and the outcome of a batch's last told back — whether the event fired was
// canceled, whether an edit changed anything. Its answer: whether there was an element to play it at (`set`: and a plan
// to play); a string where the host has to act — KEY_TURN, its navigation turn due in the middle of it (the host runs it
// and asks for the rest: `keyResume`), or a name that names no key (the host raises).
const KEY_TURN = 'turn';
const playKeys = (kind, n, what, turns = false) => play(dom.keyGesture(kind, n, what, turns));
// (…a batch `[end, …steps]`, `end` whether the gesture goes on (MORE) or is over and what it answers; a throw out of a step
// leaving its gesture dropped, so a gesture it was nested in goes on with its own steps)
function play(batch, from = 1) {
  let played = false, turned = false;
  try {
    while (typeof batch === 'object') {
      let outcome = 0;
      for (let i = from; i < batch.length; i++) {
        const step = batch[i];
        // (…a task boundary: the event loop run here to the time the engine says — cut short where a navigation turn came
        // due in it, which the host takes first, the gesture going on from this step again: `keyResume`)
        if (step[0] === TURN) {
          if (!turned) holdTimersActive(turned = true);
          if (hostSteps.spinTo(step[1]) === SPIN_NAVIGATION) {
            played = true;
            cutAt = [batch, i];
            return KEY_TURN;
          }
          continue;
        }
        // (…the gesture gone on in another realm — focus went into a child navigable's document: its bindings take it on)
        if (step[0] === SWITCH) {
          played = true;
          const g = realmGlobalOf(step[1]), steps = g ? stepsOf(g) : undefined;
          if (steps === undefined) {
            dom.keyAbort();
            return false;
          }
          return resumeIn(steps);
        }
        outcome = keyStep(step);
      }
      if (batch[0] !== MORE) {
        batch = batch[0] === DONE;
        break;
      }
      batch = dom.keyNext(outcome);
      from = 1;
    }
    played = true;
    dom.showCarets();
    return batch;
  } finally {
    if (!played) dom.keyAbort();
    if (turned) holdTimersActive(false);
  }
}
// The batch and the step of it a navigation turn cut a task boundary short at (`play`), which the gesture goes on from;
// and the bindings of the realm the gesture went on in (`cutIn`), where the cut is theirs — which the engine routes the
// rest to (a SWITCH, or the page's where that realm is gone) and which drop theirs with the gesture.
let cutAt = null, cutIn = null;
function resumeIn(steps) {
  const answer = steps.keyResume();
  if (answer === KEY_TURN) cutIn = steps;
  return answer;
}
// …the rest of a gesture the host ran the event loop in the middle of, or one this realm's bindings take on.
hostSteps.keyResume = () => {
  const at = cutAt;
  cutAt = cutIn = null;
  return at === null ? play(dom.keyNext(0)) : play(at[0], at[1]);
};
// …or dropped, where the host gave up on it — and with it a cut, this realm's or the one it went on in.
hostSteps.keyAbort = () => {
  dropCut();
  dom.keyAbort();
};
hostSteps.keyCutDrop = dropCut;
function dropCut() {
  const inner = cutIn;
  cutAt = cutIn = null;
  // (…a realm gone since has none to drop)
  if (inner !== null) try { inner.keyCutDrop(); } catch (_) {}
}
// (…the modifiers held, as the engine's bits have them)
function keyEventInit(step) {
  const held = step[7];
  return {
    __proto__: null, bubbles: true, cancelable: true, key: step[3], code: step[4], keyCode: step[5], charCode: step[6], location: step[9],
    ctrlKey: (held & CTRL) !== 0, metaKey: (held & META) !== 0, altKey: (held & ALT) !== 0, shiftKey: (held & SHIFT) !== 0
  };
}
const VALUE_INPUT = { __proto__: null, bubbles: true, cancelable: false, composed: true };
export const heldModifiers = (init) => (init.ctrlKey ? CTRL : 0) | (init.metaKey ? META : 0) | (init.altKey ? ALT : 0) | (init.shiftKey ? SHIFT : 0);
export const modifierInit = (held) => ({ ctrlKey: (held & CTRL) !== 0, metaKey: (held & META) !== 0, altKey: (held & ALT) !== 0, shiftKey: (held & SHIFT) !== 0 });
// A step: a KeyboardEvent `[KEY, type, target, key, code, keyCode, charCode, modifiers, forgetCaret, location]`, an InputEvent
// `[INPUT, type, target, inputType, data, flags]` (or a plain Event) — whether it was canceled — or a default action,
// `[kind, …]`.
function keyStep(step) {
  const kind = step[0];
  if (kind === KEY) {
    // (…a key that moves the caret by lines carries on from where the last such move left it; any other forgets that)
    if (step[8]) forgetCaretMove();
    return fire(step[2], new KeyboardEvent(step[1], keyEventInit(step)));
  }
  if (kind === INPUT) {
    const flags = step[5];
    if (flags & PLAIN) return fire(step[2], new Event(step[1], VALUE_INPUT));
    const init = { __proto__: null, bubbles: true, cancelable: (flags & CANCELABLE) !== 0, composed: true, data: step[4], inputType: step[3] };
    // (…an insertion's into an editing host targeting the selection — a collapsed range for a caret, the replaced one for
    // a selection — a deletion's the range it removes)
    if (flags & TARGET_SELECTION) init.targetRanges = listOf(hostSteps.targetRangesFromSelection());
    else if (flags & TARGET_DELETION) init.targetRanges = listOf(deletionTargetRanges((flags & DELETION_FORWARD) !== 0, (flags & DELETION_WORD) !== 0));
    return fire(step[2], new InputEvent(step[1], init));
  }
  // (…a step's own throw — a focus listener's — ends nothing of the gesture's: the steps after it are taken all the same)
  try {
    switch (kind) {
      case SET_EVENTS: setEvents(step[1], step[2], step[3]); break;
      case FOCUS: focusElement(step[1]); break;
      case BLUR: focusViewport(step[1]); break;
      case CARET_END: moveTextEntryCursor(step[1], String(controlLiveValue(step[1])).length); break;
      case CARET_LAST: {
        const last = styleEngineCaretEdge(step[1], true);
        if (last) realmHooks.collapseSelection(last[0], last[1]);
        break;
      }
      // (…a close request to its document: its Window's close watchers processed — close_watchers.rs)
      case CLOSE: dom.closeRequest(nodeDocumentOf(step[1])); break;
      case ARROW: arrowKeyDefault(step[1], step[2]); break;
      case OPTION_KEY_STEP: picked(dom.optionKey(step[1], step[2], step[3])); break;
      case COMBOBOX: dom.comboboxShow(step[1]); break;
      case STEP_VALUE: return stepValue(step[1], step[2]);
      case COMMIT: commitChangeKeepingFocus(step[1]); break;
      case ACTIVATE: clickElement(step[1], modifierInit(step[2])); break;
      case ACCESS_KEY: accessKeyAction(step[1]); break;
      case SUBMIT: submitForm(step[1], null, true, true); break;
      // (…the selection a key edits in an editing host, the engine's of the document's selection: keys.rs `keySelection`)
      case SELECTION: return dom.keySelection(step[1], realmHooks.selectionState(globalThis.document));
      case MOVE: moveCaret(step[1], step[2], step[3]); break;
      case INSERT: insertInEditingHost(step[1], step[2]); return 1;
      case DELETE: deleteInEditingHost(step[1], step[2]); return 1;
      case TYPE: return valueEdited(step[1], typeIntoControl(step[1], step[2], step[3]) !== '');
      case EDIT_CONTROL: return valueEdited(step[1], editControl(step[1], step[2]));
      case FOCUS_NAV: hostSteps.advanceFocus(step[1]); break;
      case SELECT_ALL_STEP: selectEverything(nodeDocumentOf(step[1]), step[1]); break;
      case CLIPBOARD: keyboardCommand(step[1], nodeDocumentOf(step[2])); break;
      case WRITE: {
        const n = step[1], v = step[2], how = step[3];
        if (how === WRITE_LIVE) setControlLiveValue(n, v);
        else if (how === WRITE_SANITIZED) setControlLiveValue(n, sanitizedValueOf(n, inputTypeState(n), v));
        else setAttribute(n, 'value', v);
        break;
      }
      case PICK_STEP: pickOption(step[1], step[2] ? ALONE : PICK, step[2]); break;
      case PICKER_STEP: if (step[2]) dom.openPicker(step[1]); else dom.closePicker(step[1]); break;
      case FOCUS_OPTION: dom.focusOption(step[1]); break;
      case CLICK_RESOLVE: hostSteps.clickResolve(handleOf(step[1]), {}, { leavePending: true }); break;
      case CLEAR_HOST: clearEditingHost(step[1]); break;
      case COMMAND: keyboardCommand(step[1]); break;
      case REVEAL_FOCUS: revealFocus(); break;
      case SCROLL: dom.keyScroll(nidOf(step[1]), step[2]); break;
    }
  } catch (_) {}
  return 0;
}
// (…a number field's or a range's stepped by a key — input_value.rs `ValueKey` — as a user types it: a step to undo)
function stepValue(n, key) {
  const next = dom.steppedByKey(nidOf(n), key);
  return next === null ? 0 : valueEdited(n, typeIntoControl(n, next, TYPE_OVER) !== '');
}
// …and a range's by the pointer, which slides it to `value`: an `input`.
export function slideTo(n, value) {
  if (valueEdited(n, typeIntoControl(n, value, TYPE_OVER) !== '')) tellEdited(n);
}
function tellEdited(n) {
  dom.changeEdited(nidOf(n), true);
  fire(n, new Event('input', VALUE_INPUT));
}
// …and a number field's by a press on its spinner: a `beforeinput` with the value it is to have, and an `input` as a key's.
export function spinNumber(n, key) {
  const next = dom.steppedByKey(nidOf(n), key);
  if (next === null || keyStep([INPUT, 'beforeinput', n, 'insertText', next, CANCELABLE])) return;
  // (…a frame its listener removed has no page left to edit)
  if (!dom.documentFullyActive()) return;
  if (stepValue(n, key)) tellEdited(n);
}
// …and the `change` that commits the user's edit at once: its blur fires none again, one its listener makes neither — and
// what a next edit is told from is what the listener leaves in the field (Chrome 159; Firefox 162 has the value committed).
export function fireChange(n) {
  markUserValidity(n);
  dom.changeEdited(nidOf(n), false);
  fire(n, new Event('change', NO_CHANGE));
  dom.changeEdited(nidOf(n), false);
}
// (…a value the user edited filtering its combobox's options, as one a script sets does: dom-nodes.js `runComboboxFilter`)
function valueEdited(n, changed) {
  if (changed) runComboboxFilter(n);
  return changed ? 1 : 0;
}
// `set`'s events around its write, in their one order (keys.rs `SetEvents`): a keydown and a keyup of no key around them
// where it typed into a field it focused (`keys`); `input`, an InputEvent of a `typed` text, else a plain Event; then
// `change`, committing the user's edit — its blur fires none again.
const NO_KEY = { __proto__: null, bubbles: true, cancelable: true };
const NO_CHANGE = { __proto__: null, bubbles: true, cancelable: false };
function setEvents(n, keys, typed) {
  if (keys) fire(n, new KeyboardEvent('keydown', NO_KEY));
  fire(n, typed ? new InputEvent('input', VALUE_INPUT) : new Event('input', VALUE_INPUT));
  fireChange(n);
  if (keys) fire(n, new KeyboardEvent('keyup', NO_KEY));
}
const revealFocus = (moved = false) => dom.revealFocus(realmHooks.selectionState(globalThis.document), moved);
function fire(target, event) {
  try { dispatchEventForUserAction(target, event); } catch (_) {}
  return eventState(event).canceled ? 1 : 0;
}
// Home / End and the arrows move the caret of `n` as their default action (`motion`, keys.rs): where to is the engine's
// (caret_moves.rs `keyMoveTarget`) — an editing host's selection's focus to a point, a textarea's caret to an offset in
// its value, any other text control an edit — and the bindings set the selection to it, collapsed or (Shift) extended,
// which fires its `selectionchange`; a line-wise move kept as the next sets out from (`rememberCaretMove`), the caret
// revealed in a root that scrolls.
// (…one by the lines of its text, an editing host's or a textarea's, asked again once that is laid out: `TEXT_WANTED`)
function moveCaret(n, motion, editingHost) {
  feedStyleEngineSheets();
  const target = (laidOut) => dom.keyMoveTarget(n, motion, editingHost, realmHooks.selectionState(globalThis.document), laidOut);
  let move = target(false);
  if (move?.[0] === TEXT_WANTED) {
    ensureLayout(LAY_OUT_AROUND, nidOf(n));
    move = target(true);
  }
  if (move === undefined) return;
  const extend = (motion & KEY_MOVE_EXTEND) !== 0;
  if (move[0] === TO_EDIT) {
    const moved = editValue(n, move[1]);
    controlEdited(n, moved);
    // (…with nowhere to go, the page left where it is too: Chrome, Firefox)
    if (moved) revealFocus(true);
    return;
  }
  if (move[0] === TO_SCROLL) {
    dom.keyScroll(nidOf(n), move[1]);
    return;
  }
  const kind = move[0], at = move[1], offset = move[2], x = move[3], upstream = move[4], flags = move[5];
  if (kind === TO_VALUE) {
    const anchor = at;
    if (extend) moveTextEntryCursor(n, mathMin(anchor, offset), mathMax(anchor, offset), offset < anchor ? 'backward' : 'forward');
    else moveTextEntryCursor(n, offset);
    rememberCaretMove({ node: n, offset, x, upstream });
    if (flags & REVEAL) revealCaret(n, n, offset, false);
    return;
  }
  const node = at[0];
  if (extend) {
    const held = realmHooks.selectionRange();
    if (held !== null && dom.rangeCollapsed(held) && !selectionStarts(held, node, offset)) return;
    realmHooks.extendSelection(node, offset);
  }
  else realmHooks.collapseSelection(node, offset);
  if (flags & KEEP) rememberCaretMove({ node, offset, x, upstream });
  if (flags & REVEAL) revealCaret(contenteditableHost(n), node, offset, (flags & PAGED) !== 0);
}

// (…the element scrolled into view first where it is not, as `set`'s is: WebDriver's Element Send Keys — what Selenium's
// `set` types through too — "scroll into view the element"; but a file input given its files: Chrome and Firefox)
// — the session's own keys, no element's (`h` 0), to what is focused as a user's are, nothing shown first: PageDown pressed
// three times on a link pages three times (Chrome, and Firefox but through geckodriver, which shows the link again).
hostSteps.sendKeys = (h, atoms, turns = false) => playKeys(SEND_KEYS, shown(lookup(h)), atoms, turns);
function shown(n) {
  if (n != null && !(isHtml(n, 'input') && inputTypeState(n) === 'file')) ensureInView(n);
  return n;
}
// The WPT testdriver's key actions (resources/testdriver.js): the key `value` — a character, or a code point WebDriver
// names a key by — pressed (`down`) or released at what is focused, WebDriver's keyboard keeping what is held between
// actions; and the keyboard released as an action sequence begins.
hostSteps.keyAction = (down, value) => playKeys(down ? KEY_DOWN : KEY_UP, null, String(value));
hostSteps.keyRelease = () => playKeys(RELEASE, null, null);
hostSteps.keysHeld = () => dom.keysHeld();
// …and the flags of a click's modifier keys named (`[:shift, :alt]`, the host's names): keys.rs `modifier`.
hostSteps.keyModifiers = (names) => modifierInit(dom.keyModifiers(names));

// A point the engine answers, [nodes, offsets…], as nodes and offsets: [node, offset, node, offset…].
function caretPoint(answer) {
  if (answer === undefined) return null;
  return listFlatMap(answer[0], (node, i) => [node, answer[i + 1]]);
}

// A second press's default action (pointer.rs `MousePointer`, a double click's): the word under the pointer selected —
// in an editing host, the word at the caret its press set. PM / Tiptap pick this up via `selectionchange`, and read it
// on the `dblclick` that follows, to wrap the selected word with marks the subsequent paste applies.
export function selectWordAt(n) {
  if (nodeTypeOf(n) !== NODE_ELEMENT) return;
  const sel = realmHooks.getSelection();
  if (!sel) return;
  // The word at the selection's start where that is a text node inside the target, else at the start of the target's
  // first non-empty text leaf — PM wraps freshly-marked inline content with cursor / placeholder span widgets, so the
  // text leaf may not be the deepest first child — the engine's (caret.rs `caret_word`): real-browser word selection
  // crosses adjacent inline text nodes (`<code>code</code><strong>bold</strong>not` is one run, which Discourse's "wrap
  // URL paste over a selection with existing marks" needs whole), stopping at a non-word character or a block's edge.
  const r = realmHooks.selectionRange();
  const at = r ? rangeStart(r) : null, start = at ? at[0] : null, startOffset = at ? at[1] : 0;
  const inside = start && nodeContains(n, start) && (nodeTypeOf(start) === NODE_TEXT || nodeTypeOf(start) === NODE_CDATA);
  // (…in the page's own text, the word pressed alone)
  if (!inside && !isContenteditable(n)) return;
  const from = inside ? start : n;
  const word = caretPoint(dom.caretWord(nidOf(from), inside ? startOffset : 0));
  if (word) realmHooks.select(word[0], word[1], word[2], word[3]);
}

// The request (`formSerialize`) of the submission the driver makes of the form that is the node behind handle `h`, or the
// nearest around it (Capybara's `Node#submit`, WebDriver's submit atom), null for none, or where its document refuses it
// one, as `form.submit()`'s steps do — its sandbox, without `allow-forms` or, for a target that would open a new window,
// `allow-popups`; its form-action (csp.rs `form_blocked`).
hostSteps.formSubmitted = function (h) {
  const node = lookup(h);
  const form = node && htmlAncestorOf(node, 'form', true);
  if (!form || formsRefused(form)) return null;
  if (popupRefused(dom.formSubmission(nidOf(form), -1, '')[3], form, () => formActionURL(form, null))) return null;
  const request = hostSteps.formSerialize(form, 0);
  return dom.formActionBlocked(request) ? null : request;
};

// Called by the Ruby side after `attach_file` resolves a list of paths: the input's FileList-shaped array, which
// `el.files` exposes to JS consumers (jQuery file widgets, Redmine's attachments.js).
hostSteps.setFiles = function (h, fileInfos) {
  const n = lookup(h);
  if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return false;
  const list = arrayIsArray(fileInfos) ? fileInfos : pageList();
  chooseFiles(n, listMap(list, pickedFile));
  return true;
};
// Capybara's `set`, as Selenium does it — the engine's (keys.rs `KeyGesture`, `set_plan`): the element written
// focused first, its value typed over, set, sanitized, clicked or picked, its `input` and `change` fired, and a value
// ending in a line feed submitting — or, an editing host's, its content typed key by key. The element vanished between
// the test's `find` and the `set` (null) the focused text control or editing host instead.
hostSteps.setValue = (h, value, turns = false) => playKeys(SET, shown(lookup(h)), value, turns);
// An editing host's content selected and deleted, the caret at the first caret position of what is left — the
// emptied host's start (caret.rs `caret_edge`) — as a user empties it before typing.
function clearEditingHost(n) {
  if (!realmHooks.getSelection()) return;
  realmHooks.select(n, 0, n, childCountOf(n, false));
  const r0 = realmHooks.selectionRange();
  if (r0 && !rangeCollapsed(r0)) deleteRangeContents(r0);
  const first = styleEngineCaretEdge(n, false);
  if (first) realmHooks.collapseSelection(first[0], first[1]);
}
// Real browsers (and selenium's `.select_by(...)`) fire `input`
// and `change` on the parent `<select>` when the user picks a
// different option — `input` a plain Event, bubbling and composed (HTML;
// Chrome and Firefox). Redmine's `<select onchange=
// "updateIssueFrom(...)">` relies on `change` to refire the form
// AJAX.
export function notifySelectPicked(select) {
  try { dispatchEventForUserAction(select, new Event('input', { __proto__: null, bubbles: true, cancelable: false, composed: true })); } catch (_) {}
  try { dispatchEventForUserAction(select, new Event('change', { __proto__: null, bubbles: true, cancelable: false })); } catch (_) {}
}
// …once the engine picked: the options whose selectedness changed, which the select shows laid out in it and
// `:checked` matches, its `<selectedcontent>` and the generations.
export function showPicked(select, changed) {
  optionsChanged(changed);
  engineWritten();
  if (select && elementFlag(select, SELECT_HAS_SELECTED_CONTENT)) updateSelectedContent(select);
}
// …of what no press of the pointer picked — the engine's answer, `[select, changed, shown]` (validity.rs `picked_value`),
// the option it shows scrolled to in its list box — then its events, where something changed: false where the user
// could pick nothing.
function picked(answer, events = true) {
  if (answer === undefined) return false;
  const select = answer[0], changed = answer[1], shown = answer[2];
  showPicked(select, changed);
  if (shown) revealOption(select, shown);
  if (events && select && changed.length) notifySelectPicked(select);
  return true;
}
// A user's pick of an option, or its unpick (validity.rs `optionPick`): false where the user can pick nothing — a
// disabled option (its own `disabled`, or its optgroup's), one in a disabled select.
const pickOption = (option, how, events) => picked(dom.optionPick(option, how), events);
// The action of an element whose access key was pressed (HTML §4.11.3): an option picked, or toggled in a `multiple` select;
// any other focused, where it can be, and clicked — but one its focusing took out of the document (Chrome, Firefox).
function accessKeyAction(el) {
  if (isHtml(el, 'option')) {
    pickOption(el, TOGGLE);
    return;
  }
  dom.accessKeyFocus(nidOf(el));
  if (isConnected(el)) clickElement(el, modifierInit(0));
}
// Capybara's `select` and `unselect`: an element click of the option where it is not (or is) selected already, as
// Selenium's node does — nothing where the user can't pick it. One no click reaches (in no select, or in a select not
// rendered, or a list box of base appearance: list_box.rs `option_click_target`) is picked all the same.
function clickToPick(option, how) {
  if (!option || !dom.optionClickTarget(option)) return pickOption(option, how);
  if (selectednessOf(option) === (how === PICK) || isActuallyDisabled(option) || isActuallyDisabled(optionSelectOf(option))) return false;
  hostSteps.clickResolve(handleOf(option), {}, { leavePending: true });
  return true;
}
hostSteps.selectOption = (h) => clickToPick(lookup(h), PICK);
hostSteps.unselectOption = (h) => clickToPick(lookup(h), UNPICK);

// An arrow key's default action at a focused radio button (keys.rs `ARROW_CHOICE`): the one the engine names (validity.rs
// `arrowDefault`) takes focus and is clicked — a trusted click, whose activation checks it and fires its input + change
// (Chrome).
function arrowKeyDefault(radio, key) {
  const target = dom.arrowDefault(radio, key);
  if (target === undefined) return;
  focusAndShow(target);
  clickElement(target, {});
}

// An entry list flattened to a plain JSON list the Ruby submission encoder consumes:
// each entry is a string `{name, value}` or a file `{name, file, filename, type, path,
// bytes}`: a picked File names its file on disk (`path`, its bytes), which the encoder
// reads only where the body carries it — whichever input the page moved it onto. Any
// other File's bytes live in the VM, so we carry them for the classic submit to encode.
export function serializeEntryList(entryList) {
  if (!entryList) return null;
  const out = newList();
  for (let i = 0; i < entryList.length; i++) {
    const name = entryList[i][0], value = entryList[i][1];
    if (isFile(value)) {
      const path = blobFileReference(value);
      listPush(out, {
        name:     String(name),
        file:     true,
        filename: fileName(value),
        type:     blobType(value),
        path,
        bytes:    path ? null : blobByteArray(value)
      });
    } else {
      listPush(out, { name: String(name), value: String(value) });
    }
  }
  return builtList(out);
}

// Accept either a handle (the submission path) OR the element OBJECT directly.
// `new FormData(iframeForm)` constructs the entry list in the PARENT realm for a form
// living in a CHILD realm — that form's handle is in the child's per-realm registry,
// not ours, so a `lookup` would miss it. The object is cross-realm reachable (same
// isolate), so resolve to it directly.
function resolveFormArg(handleOrEl) {
  if (!handleOrEl) return null;
  return typeof handleOrEl === 'object' ? handleOrEl : lookup(handleOrEl);
}

// HTML "construct the entry list", the ordered walk every submission path shares — the engine's (form_entries.rs
// `entry_list`), each field's value sanitized as its `value` getter has it, but what only the bindings hold: a file
// input's files and a form-associated custom element's submission value, which the engine names and these fill in.
// Returns `[name, value]` pairs in TREE ORDER; a value is a string OR a live `File`. `new FormData(form)` IS this list,
// so it consumes the pairs as-is; `formSerialize` flattens them for the Ruby boundary, which can't hold a File.
const ZERO_COORDINATE = [0, 0];
function constructEntryList(form, submitter, encoding) {
  const coordinate = submitter ? selectedCoordinateOf(submitter) : ZERO_COORDINATE;
  const entries = dom.formEntries(nidOf(form), submitter ? nidOf(submitter) : -1, encoding, coordinate[0], coordinate[1]);
  const flat = entries[0], nodes = entries[1];
  const fields = newList();
  for (let i = 0; i < flat.length; i += 3) {
    const kind = flat[i], name = flat[i + 1], value = flat[i + 2];
    if (kind === ENTRY_TEXT) {
      listPush(fields, [name, value]);
    } else if (kind === ENTRY_FILES) {
      // Each selected File, as the live object: a picked one's bytes are its file's (blob_data.rs), so the multipart
      // serialiser resolves them even for a file moved onto a DIFFERENT input via JS (`input.files =
      // dataTransfer.files`). An input with no selection still contributes one empty entry, per HTML's form-data
      // construction.
      const files = nodes[value].files;
      if (files && files.length) {
        for (let k = 0; k < files.length; k++) listPush(fields, [name, files[k]]);
      } else {
        listPush(fields, [name, new File(pageList(), '', { type: 'application/octet-stream' })]);
      }
    } else {
      const el = nodes[value];
      appendCustomElementEntries(fields, el, attrsOf(el).name);
    }
  }
  return builtList(fields);
}

// HTML's "entry construction algorithm" for a form-associated custom element: its
// submission value — whatever `internals.setFormValue()` last stored — is either a
// list of entries (a FormData, whose own names REPLACE the element's `name`), a
// single File / string submitted under `name`, or null (nothing).
function appendCustomElementEntries(fields, el, name) {
  const value = rareDataOf(el)?.submissionValue;
  if (arrayIsArray(value)) {
    for (let k = 0; k < value.length; k++) listPush(fields, [value[k][0], value[k][1]]);
    return;
  }
  if (!name || value == null) return;
  listPush(fields, [name, value]);
}

// Cross-realm entry point for `new FormData(form, submitter)` — see resolveFormArg.
realmHooks.constructEntryList = function (formHandle, submitterHandle, encoding) {
  const form = resolveFormArg(formHandle);
  if (!form || !isHtml(form, 'form')) return null;
  return constructEntryList(form, resolveFormArg(submitterHandle), encoding);
};

// Where and how the form submits — everything about the submission EXCEPT its entry list, so a caller that only needs to
// route the navigation doesn't pay for the walk: the engine's (form_entries.rs `formSubmission`) — a submitter's
// `formaction` / `formmethod` / `formenctype` / `formtarget` over the form's own, the method and enctype their states, a
// `<base target>` the default target, the submission character encoding — the action URL resolved HERE, in the form's
// own realm, against its document's base URL (a form submitted inside an iframe resolves against the IFRAME's document
// and honours its `<base>`).
function formSubmissionSpec(form, submitter) {
  const doc = nodeDocumentOf(form);
  const parts = dom.formSubmission(nidOf(form), submitter ? nidOf(submitter) : -1, doc ? documentEncoding(doc) : 'UTF-8');
  const action = parts[0], method = parts[1], enctype = parts[2], target = parts[3], rel = parts[4];
  const encoding = parts[5];
  return { action: submissionURL(form, action), method, enctype, target, rel, encoding };
}

// A form's submission as the host sends it — Ruby's for a form it submits, and a submission's request as it is planned
// (dom-nodes.js `recordFormSubmission`): the spec plus the entry list flattened for the host boundary — `entryList` the
// FormData its `formdata` event left where the submission built one, else the form's now — a File can't cross it, so
// it becomes a byte reference (a picked file's path, or its bytes inline).
hostSteps.formSerialize = function (formHandle, submitterHandle, entryList = null) {
  const form = resolveFormArg(formHandle);
  if (!form || !isHtml(form, 'form')) return null;
  const submitter = resolveFormArg(submitterHandle);
  const spec = formSubmissionSpec(form, submitter);
  spec.entries = serializeEntryList(entryList ? formDataEntries(entryList) : constructEntryList(form, submitter, spec.encoding));
  return spec;
};
