// `document.execCommand`'s editing commands in an editing host — the engine's edit of each: a list toggled, retagged
// or wrapped around the selection's block; the selected text wrapped innermost in a formatting element (superscript and
// subscript exclusive), a link or a span; the block wrapped in a blockquote, or out of one; the host's inline content
// wrapped in a block to align; a horizontal rule at the caret; the links the selection touches unwrapped. Each a plain
// shape of the edit — the shapes editors and the exec-command tests take — not the Editing spec's styling algorithm
// (merging runs, `<font>`, lists inside blocks), which is in-scope backlog. Every change of children the engine's; the
// bindings finish them, set the CSS a command gives the elements it answers (a colour, a font, an alignment, a cleared
// style), put the selection where it says, and fire `input`. And how a command is carried out (`commandGesture`), which
// holds the clipboard's actions too, whichever of a script and the user asks: what is decided here, and what the bindings
// walk, firing the events it names — page code runs between them, so each part of the plan is asked after the last's has.

use crate::dom::{realm, NodeId, NodeKind, RealmArena};
use crate::editing_insert::Edit;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "editCommand", edit_command, context_id);
    crate::dom::register(scope, ns, "commandSupport", command_support_op, context_id);
    crate::dom::register(scope, ns, "commandTarget", command_target_op, context_id);
    crate::dom::register(scope, ns, "commandGesture", command_gesture_op, context_id);
    crate::dom::register(scope, ns, "commandNext", command_next_op, context_id);
    crate::dom::register(scope, ns, "commandAbort", command_abort_op, context_id);
    crate::dom::register(scope, ns, "selectAllTarget", select_all_target_op, context_id);
    crate::dom::register(scope, ns, "selectAllWhat", select_all_what_op, context_id);
    crate::dom::register(scope, ns, "clipboardMarkup", clipboard_markup_op, context_id);
    crate::dom::register(scope, ns, "editInsertFragment", edit_insert_fragment, context_id);
    crate::dom::register(scope, ns, "pasteRemovals", paste_removals_op, context_id);
}

// What carrying a command out comes to, beyond `inputType`'s `input`: the engine's edit of it alone; text inserted (the
// selection deleted, for none); the selection's deletion, backward or forward; a line break, a paragraph; a span carrying
// a CSS property; the block aligned (its `text-align`); the styles cleared; a link; the clipboard's cut, copy and paste;
// markup — in a text control, its text; in an editing host, the edit; everything selected.
#[derive(Clone, Copy, PartialEq)]
enum Action {
    Edit,
    Text,
    Delete,
    ForwardDelete,
    LineBreak,
    Paragraph,
    Style(&'static str),
    FontSize,
    Align(&'static str),
    RemoveFormat,
    Link,
    Cut,
    Copy,
    Paste,
    Html,
    SelectAll,
}

// The commands `execCommand` carries out, by name (matched ASCII case-insensitively), each with whether it is one a
// focused text control takes as well as an editing host (Chrome's `queryCommandEnabled` with a selection in one), and
// the `inputType` of the `input` event it fires (Input Events §5.1, as Chrome names each; '' for none: `unlink`'s
// `input` carries none, `copy` fires no `input`), and what the bindings do for it (`Action`). (…`paste` among them, which a
// script is allowed only with the permission granted: `clipboard_allowed`.)
const COMMANDS: [(&str, bool, &str, Action); 33] = [
    ("bold", false, "formatBold", Action::Edit),
    ("italic", false, "formatItalic", Action::Edit),
    ("underline", false, "formatUnderline", Action::Edit),
    ("strikethrough", false, "formatStrikeThrough", Action::Edit),
    ("superscript", false, "formatSuperscript", Action::Edit),
    ("subscript", false, "formatSubscript", Action::Edit),
    ("forecolor", false, "formatFontColor", Action::Style("color")),
    ("backcolor", false, "formatBackColor", Action::Style("background-color")),
    ("hilitecolor", false, "formatBackColor", Action::Style("background-color")),
    ("fontname", false, "formatFontName", Action::Style("font-family")),
    ("fontsize", false, "", Action::FontSize),
    ("justifycenter", false, "formatJustifyCenter", Action::Align("center")),
    ("justifyfull", false, "formatJustifyFull", Action::Align("justify")),
    ("justifyright", false, "formatJustifyRight", Action::Align("right")),
    ("justifyleft", false, "formatJustifyLeft", Action::Align("left")),
    ("removeformat", false, "formatRemove", Action::RemoveFormat),
    ("indent", false, "formatIndent", Action::Edit),
    ("outdent", false, "formatOutdent", Action::Edit),
    ("createlink", false, "insertLink", Action::Link),
    ("unlink", false, "", Action::Edit),
    ("inserthorizontalrule", false, "insertHorizontalRule", Action::Edit),
    ("insertorderedlist", false, "insertOrderedList", Action::Edit),
    ("insertunorderedlist", false, "insertUnorderedList", Action::Edit),
    ("inserttext", true, "insertText", Action::Text),
    ("inserthtml", true, "", Action::Html),
    ("insertlinebreak", true, "insertLineBreak", Action::LineBreak),
    ("insertparagraph", true, "insertParagraph", Action::Paragraph),
    ("delete", true, "deleteContentBackward", Action::Delete),
    ("forwarddelete", true, "deleteContentForward", Action::ForwardDelete),
    ("cut", true, "deleteByCut", Action::Cut),
    ("copy", true, "", Action::Copy),
    ("paste", true, "insertFromPaste", Action::Paste),
    ("selectall", true, "", Action::SelectAll),
];
fn command(name: &str) -> Option<&'static (&'static str, bool, &'static str, Action)> {
    COMMANDS.iter().find(|(c, _, _, _)| c.eq_ignore_ascii_case(name))
}
// What `queryCommandSupported` / `queryCommandEnabled` answer of `command`: None for one not carried out — 1 where a
// text control's selection takes it as well as an editing host's, 0 where only an editing host's.
pub(crate) fn command_support(name: &str) -> Option<u32> {
    command(name).map(|&(_, text, _, _)| u32::from(text))
}
// __dom.commandSupport(command) -> `command_support`, -1 for none.
fn command_support_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let command = args.get(0).to_rust_string_lossy(scope);
    rv.set_int32(command_support(&command).map_or(-1, |s| s as i32));
}
// What a command of a document acts on (execCommand's, queryCommandEnabled's): none for a command it does not carry
// out; a focused text control — one text is typed into, a number or an email field too — first, as focusing one moves
// the selection into it: for a text command (`command_support` 1), one not `readonly` nor disabled (`TARGET_CONTROL`),
// and for a cut one with something selected (Blink's needs a range), else none; else the root editable element the
// selection's anchor is in (its own range's, a shadow tree's too — the anchor, which the engine's edits go by:
// element_state.rs `editing_root` — a `contenteditable=true` nested in an editable element no root of its own, the
// body in design mode), its kind deciding — a `plaintext-only` one takes the text commands alone (`TARGET_HOST`). None
// for no range at all, and for `unlink` and `cut` with one that selects nothing. `selectAll` selects in any focused text control,
// a readonly or disabled one's too (Chrome), and in no host the document's body — its document element where it has
// none, and none at all (`TARGET_HOST` with no node: the selection emptied) where it has no document element either
// (the Editing draft's selectAll; Chrome).
const TARGET_NONE: u32 = 0;
const TARGET_CONTROL: u32 = 1;
const TARGET_HOST: u32 = 2;
fn command_target(scope: &mut v8::PinScope<'_, '_>, cid: i32, name: &str, active: Option<NodeId>, selection: v8::Local<'_, v8::Value>) -> (u32, Option<NodeId>) {
    let Some(support) = command_support(name) else { return (TARGET_NONE, None) };
    let select_all = name.eq_ignore_ascii_case("selectall");
    let cut = name.eq_ignore_ascii_case("cut");
    let arena = realm(scope, cid);
    if let Some(control) = typed_control(arena, active) {
        let n = arena.get(control).expect("filtered above");
        let refused = support != 1 || (!select_all && (n.is_read_only() || arena.is_actually_disabled(control)));
        let nothing_cut = cut && arena.selected_text(control).is_none();
        return if refused || nothing_cut { (TARGET_NONE, None) } else { (TARGET_CONTROL, Some(control)) };
    }
    let page = |scope: &mut v8::PinScope<'_, '_>| -> (u32, Option<NodeId>) {
        if !select_all {
            return (TARGET_NONE, None);
        }
        let Some(doc) = crate::selection::document_of(scope, selection) else { return (TARGET_NONE, None) };
        let arena = realm(scope, cid);
        (TARGET_HOST, arena.relative(doc, crate::dom::RELATIVE_BODY).or_else(|| arena.get(doc)?.children.iter().copied().find(|&c| arena.is_element(c))))
    };
    let Some((anchor, collapsed)) = crate::selection::document_anchor(scope, cid, selection) else { return page(scope) };
    if (cut || name.eq_ignore_ascii_case("unlink")) && collapsed {
        return (TARGET_NONE, None);
    }
    // (…the arena again: reading the selection needed the scope it was borrowed from)
    let arena = realm(scope, cid);
    let Some(host) = arena.editing_root(anchor) else { return page(scope) };
    if support != 1 && arena.get(host).is_some_and(plaintext_only) { (TARGET_NONE, None) } else { (TARGET_HOST, Some(host)) }
}
fn plaintext_only(n: &crate::dom::NodeData) -> bool {
    n.plain_attr("contenteditable").is_some_and(|v| v.eq_ignore_ascii_case("plaintext-only"))
}
// Whether a script may ask this clipboard command of the page: an action of the clipboard's by what `script_may_access`
// answers (Clipboard API §5.3.1, §5.3.2) — any other command needs nothing.
fn clipboard_allowed(scope: &mut v8::PinScope<'_, '_>, cid: i32, action: Action, partition: u64) -> bool {
    let write = match action {
        Action::Cut | Action::Copy => true,
        Action::Paste => false,
        _ => return true,
    };
    let activated = realm(scope, cid).transiently_activated(cid);
    crate::system_clipboard::script_may_access(partition, write, activated)
}
// __dom.commandTarget(command, activeNid | -1, selection | null, partition) -> [kind, node | null]: what the command acts
// on (`command_target`, `TARGET_*`), the document's active element and its selection's state given: none for a clipboard
// action no script may ask.
fn command_target_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let active = crate::dom::nid_arg(scope, &args, 1);
    let cid = crate::dom::realm_id(scope, &args);
    let partition = args.get(3).integer_value(scope).unwrap_or(0) as u64;
    let allowed = command(&name).is_some_and(|&(_, _, _, action)| clipboard_allowed(scope, cid, action, partition));
    let (kind, node) = if allowed { command_target(scope, cid, &name, active, args.get(2)) } else { (TARGET_NONE, None) };
    let items = [v8::Integer::new_from_unsigned(scope, kind).into(), crate::dom::node_value(scope, node)];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// How a command is carried out (`command_plan`): not at all (it answers false) — a script's in a document with no browsing
// context, whose selection is no window's, nothing, and a clipboard action no script may ask (`clipboard_allowed`, no
// event: Chrome, Firefox); everything in what `command_target` answers selected (`selectAll`); a clipboard action, its
// event first, whose listeners may move the selection the rest acts on (§5.3.5), so the rest is planned after it — a
// script's cut, copy and paste whatever is selected, as Clipboard API §5.3.3 has them; the selection copied, whatever it is
// in — a frame its copy's listener removed too (§8.1, true); in a focused text control, its `Action` — the ones a control
// takes: text typed, the selection's deletion, a line break (which an input takes as nothing: true all the same, Chrome),
// markup's text (a textarea's or a free-text input's), a cut in any, and a paste where its selection APIs apply — a user's in
// a number or an email field too (Chrome, Firefox); in an editing host, its `Action`.
const STEP_NONE: u32 = 0;
const STEP_COPY: u32 = 1;
const STEP_CONTROL: u32 = 2;
const STEP_HOST: u32 = 3;
const STEP_SELECT_ALL: u32 = 4;
const STEP_CLIPBOARD_EVENT: u32 = 5;
// Who asks: a script's `execCommand`; the rest of a clipboard action's, or of a user's gesture, its event dispatched; and
// that user's edit once its `beforeinput` is, which may have changed what there is to edit (the Editing draft: "the
// beforeinput handler might have done something annoying").
const ASKED_BY_SCRIPT: u32 = 0;
const SCRIPT_AFTER_EVENT: u32 = 1;
const GESTURE_AFTER_EVENT: u32 = 2;
const GESTURE_EDIT: u32 = 3;
// What the bindings do around the edit of a step: the selection written to the clipboard (a cut's, canceled or not a
// beforeinput — Chrome); a cancelable `beforeinput` first (a user's cut and paste; a script's edit fires only `input`:
// the input-events tests, Chrome, Firefox — the Editing draft's step otherwise is w3c/editing#200, open); the paste's
// clipboard flavors a read-only DataTransfer on the InputEvents, its `data` null (Input Events §4: an editing host's); the
// value markup whose text is what goes in (a control's `insertHTML`, and a `plaintext-only` host's: Chrome, Firefox); the
// value markup whose fragment goes in (`insertHTML` in a host, the Editing draft's); that fragment one parsed as a paste's,
// nothing of it running (Clipboard API: the page's own markup is none it asked for); the `beforeinput`'s target ranges the
// selection (Input Events: an editing host's).
const PLAN_WRITE_SELECTION: u32 = 1;
const PLAN_BEFORE_INPUT: u32 = 2;
const PLAN_PASTE_TRANSFER: u32 = 4;
const PLAN_MARKUP_TEXT: u32 = 8;
const PLAN_MARKUP_FRAGMENT: u32 = 16;
const PLAN_PASTED_FRAGMENT: u32 = 32;
const PLAN_TARGET_RANGES: u32 = 64;
fn plan_flags(step: u32, action: Action, asked: u32, plaintext: bool, pasted_markup: bool) -> u32 {
    // (…a user's: a clipboard action's edit, or a formatting command a key asks — Control + B — keys.rs `Command`)
    let user_edit = asked == GESTURE_AFTER_EVENT && matches!(action, Action::Cut | Action::Paste | Action::Edit);
    let html = action == Action::Html;
    (if action == Action::Cut && asked != GESTURE_EDIT { PLAN_WRITE_SELECTION } else { 0 })
        | (if user_edit && step == STEP_HOST { PLAN_TARGET_RANGES } else { 0 })
        | (if user_edit { PLAN_BEFORE_INPUT } else { 0 })
        | (if step == STEP_HOST && action == Action::Paste { PLAN_PASTE_TRANSFER } else { 0 })
        | (if html && (step == STEP_CONTROL || (step == STEP_HOST && plaintext)) { PLAN_MARKUP_TEXT } else { 0 })
        | (if html && step == STEP_HOST && !plaintext { PLAN_MARKUP_FRAGMENT } else { 0 })
        | (if pasted_markup && step == STEP_HOST && action == Action::Paste && !plaintext { PLAN_PASTED_FRAGMENT } else { 0 })
}
#[allow(clippy::too_many_arguments)]
fn command_plan(scope: &mut v8::PinScope<'_, '_>, cid: i32, name: &str, action: Action, active: Option<NodeId>, selection: v8::Local<'_, v8::Value>, has_view: bool, asked: u32, partition: u64) -> (u32, Option<NodeId>) {
    if asked == ASKED_BY_SCRIPT {
        if !has_view || !clipboard_allowed(scope, cid, action, partition) {
            return (STEP_NONE, None);
        }
        if matches!(action, Action::Cut | Action::Copy | Action::Paste) {
            return (STEP_CLIPBOARD_EVENT, None);
        }
    }
    if action == Action::Copy {
        return (STEP_COPY, typed_control(realm(scope, cid), active));
    }
    match command_target(scope, cid, name, active, selection) {
        (TARGET_NONE, _) => (STEP_NONE, None),
        (_, node) if action == Action::SelectAll => (STEP_SELECT_ALL, node),
        (TARGET_HOST, host) => (STEP_HOST, host),
        (TARGET_CONTROL, Some(control)) => {
            let arena = realm(scope, cid);
            let n = arena.get(control).expect("a target is a node");
            let takes = match action {
                Action::Text | Action::Delete | Action::ForwardDelete | Action::LineBreak | Action::Paragraph => true,
                Action::Cut => true,
                Action::Paste => asked >= GESTURE_AFTER_EVENT || arena.selection_applies(n, false),
                Action::Html => n.is_html_named("textarea") || (n.is_html_named("input") && n.input_has(crate::input_types::FREE_TEXT)),
                _ => false,
            };
            if takes { (STEP_CONTROL, Some(control)) } else { (STEP_NONE, None) }
        }
        _ => (STEP_NONE, None),
    }
}
// …the active element where it is a text control, one text is typed into — what holds the selection while it is focused.
fn typed_control(arena: &RealmArena, active: Option<NodeId>) -> Option<NodeId> {
    active.filter(|&a| arena.get(a).is_some_and(|n| n.is_html_named("textarea") || (n.is_html_named("input") && n.input_has(crate::input_types::TYPED))))
}
fn data_value<'s>(scope: &mut v8::PinScope<'s, '_>, data: Option<&[u16]>) -> v8::Local<'s, v8::Value> {
    match data {
        Some(units) => crate::dom::utf16_value(scope, units),
        None => v8::null(scope).into(),
    }
}
fn str_value<'s>(scope: &mut v8::PinScope<'s, '_>, s: &str) -> v8::Local<'s, v8::Value> {
    v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into)
}
// A command being carried out: `document.execCommand`'s, or a user's — a clipboard action's keys (Control + X, C, V:
// keys.rs `Clipboard`) or a formatting command's (Control + B: `Command`). The bindings walk it (dom-nodes.js
// `playCommand`) as they do a pointer's gesture and a key's: they ask for it (`commandGesture`) and for each step in turn
// (`commandNext`), answering what the step asks — whether the event they fired was canceled, the fragment markup parsed
// to, whether an editing host's edit did anything — and giving the document's focused element and selection as they
// are then: page code runs between the steps, so each part is planned (`command_plan`) of what the last one's left. What
// is decided here: whether there is anything to do and in what, the clipboard event and what its cancellation writes,
// the selection written to the clipboard, the `beforeinput` and its cancellation, a text control's edit — made here —
// and an editing host's, which the bindings finish (`editCommand`); and what the command answers.
pub(crate) struct Command {
    cid: i32,
    // The document whose "a command is running" the command holds (`DocumentStates::command_begin`): none of a user's
    // clipboard action, whose `paste` listener's own `execCommand('insertText')` is carried out.
    guarded: Option<NodeId>,
    name: &'static str,
    action: Action,
    input_type: &'static str,
    value: Vec<u16>,
    asked: u32,
    partition: u64,
    steps: std::collections::VecDeque<CommandStep>,
    last: Option<Asks>,
    // What the command answers once its steps are taken: none while a step's answer decides it.
    answer: Option<bool>,
}
// A step of a command, as the bindings take it.
enum CommandStep {
    // "Fire a clipboard event" of the command's name at the element (none: no event), its clipboard data the bindings'.
    ClipboardEvent(Option<NodeId>),
    // The document's selection written to the clipboard.
    WriteSelection,
    // Everything in the node selected (dom-nodes.js `selectEverything`).
    SelectAll(Option<NodeId>),
    // A cancelable `beforeinput` at the target, its `data` (`TRANSFER`: none, a paste's flavors a DataTransfer; `RANGES`:
    // its target ranges the selection).
    BeforeInput(NodeId, Option<Vec<u16>>, u32),
    // The text control edited: what the bindings finish of it (`ControlEdited`).
    Edited(NodeId, ControlEdited),
    // The editing host's edit of the command, with the text, by the bindings (`editCommand`) — `TRANSFER` as above.
    HostEdit(NodeId, Vec<u16>, u32),
    // …and of markup's fragment — a paste's parsed as one, nothing of it running.
    HostFragment(NodeId, Vec<u16>, bool, u32),
    // Markup parsed where nothing of it runs; its answer the fragment, whose text the node takes.
    MarkupText(Vec<u16>),
}
// What the step last handed out asks, where the command goes on from its answer.
enum Asks {
    Canceled(Canceled),
    // (…the control or the host the markup's text is for: `STEP_CONTROL` / `STEP_HOST`, the node)
    Fragment(u32, NodeId),
    Did,
}
#[derive(PartialEq)]
enum Canceled {
    ClipboardEvent,
    BeforeInput,
}
const TRANSFER: u32 = 1;
const RANGES: u32 = 2;

// The document's state as a part of a command is planned: its focused element, its selection, whether it has a
// browsing context — the bindings', read as the step before returned.
struct Now<'a> {
    active: Option<NodeId>,
    selection: v8::Local<'a, v8::Value>,
    has_view: bool,
}
impl<'a> Now<'a> {
    fn of(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'a>, from: i32) -> Self {
        Now { active: crate::dom::nid_arg(scope, args, from), selection: args.get(from + 1), has_view: args.get(from + 2).is_true() }
    }
}

// The command carried out from where it stands (`asked`): planned of the document as it is now, its steps told.
fn carry_out(scope: &mut v8::PinScope<'_, '_>, cmd: &mut Command, now: &Now<'_>) {
    let (step, node) = command_plan(scope, cmd.cid, cmd.name, cmd.action, now.active, now.selection, now.has_view, cmd.asked, cmd.partition);
    let (asked, action) = (cmd.asked, cmd.action);
    match (step, node) {
        (STEP_CLIPBOARD_EVENT, _) => clipboard_event(scope, cmd, now),
        (STEP_COPY, control) => {
            write_selection(scope, cmd, control, now);
            cmd.answer = Some(true);
        }
        (STEP_SELECT_ALL, node) => {
            cmd.steps.push_back(CommandStep::SelectAll(node));
            cmd.answer = Some(true);
        }
        (STEP_CONTROL | STEP_HOST, Some(node)) => {
            let arena = realm(scope, cmd.cid);
            let plaintext = step == STEP_HOST && arena.get(node).is_some_and(plaintext_only);
            // What a paste goes on to insert, that the session's clipboard holds: its markup in an editing host that
            // takes it (an image's, `pasted_image`, where it holds that alone), else its text.
            let pasting = action == Action::Paste && asked != ASKED_BY_SCRIPT;
            let markup = if pasting && step == STEP_HOST && !plaintext {
                let html = crate::system_clipboard::text_of(cmd.partition, "text/html");
                if html.is_empty() { crate::system_clipboard::pasted_image(cmd.partition).map_or_else(Vec::new, |m| m.encode_utf16().collect()) } else { html }
            } else {
                Vec::new()
            };
            let flags = plan_flags(step, action, asked, plaintext, !markup.is_empty());
            let pasted = if !markup.is_empty() {
                Some(markup)
            } else {
                Some(crate::system_clipboard::text_of(cmd.partition, "text/plain")).filter(|t| pasting && !t.is_empty())
            };
            let transfer = if flags & PLAN_PASTE_TRANSFER != 0 { TRANSFER } else { 0 };
            if flags & PLAN_WRITE_SELECTION != 0 {
                write_selection(scope, cmd, Some(node).filter(|_| step == STEP_CONTROL), now);
            }
            if flags & PLAN_BEFORE_INPUT != 0 {
                let ranges = if flags & PLAN_TARGET_RANGES != 0 { RANGES } else { 0 };
                cmd.steps.push_back(CommandStep::BeforeInput(node, pasted.filter(|_| transfer == 0), transfer | ranges));
                cmd.last = Some(Asks::Canceled(Canceled::BeforeInput));
            } else if flags & (PLAN_MARKUP_FRAGMENT | PLAN_PASTED_FRAGMENT) != 0 {
                let markup = pasted.unwrap_or_else(|| cmd.value.clone());
                cmd.steps.push_back(CommandStep::HostFragment(node, markup, flags & PLAN_PASTED_FRAGMENT != 0, transfer));
                cmd.last = Some(Asks::Did);
            } else if let Some(text) = pasted.or_else(|| (flags & PLAN_MARKUP_TEXT == 0).then(|| cmd.value.clone())) {
                edit(scope, cmd, step, node, text, transfer);
            } else {
                cmd.steps.push_back(CommandStep::MarkupText(cmd.value.clone()));
                cmd.last = Some(Asks::Fragment(step, node));
            }
        }
        _ => cmd.answer = Some(false),
    }
}
// The selected contents written to the clipboard: what is selected in the text control (none of a password, and
// nothing selected leaving the clipboard as it was), written here; else the document's selection, its text and its
// markup the bindings'. Nothing of a document with no browsing context — one its copy's listener took out of its
// frame (Chrome, Firefox).
fn write_selection(scope: &mut v8::PinScope<'_, '_>, cmd: &mut Command, control: Option<NodeId>, now: &Now<'_>) {
    match control {
        _ if !now.has_view => {}
        Some(control) => {
            if let Some(text) = realm(scope, cmd.cid).selected_text(control) {
                crate::system_clipboard::write_selected(cmd.partition, &text, "");
            }
        }
        None => cmd.steps.push_back(CommandStep::WriteSelection),
    }
}
// A clipboard action's event (Clipboard API §8, whether a script's `execCommand` or a user's keys): at the element the
// document's state names; the rest of the command planned once it is dispatched, of what its listeners left.
fn clipboard_event(scope: &mut v8::PinScope<'_, '_>, cmd: &mut Command, now: &Now<'_>) {
    let target = clipboard_event_target(scope, cmd.cid, now.active, now.selection);
    cmd.steps.push_back(CommandStep::ClipboardEvent(target));
    cmd.last = Some(Asks::Canceled(Canceled::ClipboardEvent));
}
// The command's edit with `text`: a text control's made here — at the selection a script reads, or, a user's, the one
// the user made (an email or a number field's too, which a script reads none of) — an editing host's the bindings'.
fn edit(scope: &mut v8::PinScope<'_, '_>, cmd: &mut Command, step: u32, node: NodeId, text: Vec<u16>, transfer: u32) {
    if step == STEP_HOST {
        cmd.steps.push_back(CommandStep::HostEdit(node, text, transfer));
        cmd.last = Some(Asks::Did);
        return;
    }
    let at = if cmd.asked == GESTURE_EDIT { crate::text_selection::TYPE_AT_CARET } else { crate::text_selection::TYPE_AT_SELECTION };
    let edited = control_command(realm(scope, cmd.cid), node, cmd.action, cmd.input_type, &text, at);
    if edited.changed & crate::text_selection::TYPED_VALUE != 0 {
        let control = crate::dom::node_value(scope, Some(node));
        crate::node_handle::forget_live_value(scope, control);
    }
    cmd.steps.push_back(CommandStep::Edited(node, edited));
    cmd.answer = Some(true);
}

// "selectAll" — execCommand's and Ctrl+A's — of the node `node` (none: the page) in the document `doc`: a cancelable
// `selectstart` first (`selectAllTarget`), and where none canceled it everything in it selected (`selectAllWhat`) — a
// text control's value, else the element's content (an editing host's, the body's, the document element's), else
// nothing, the selection emptied (the Editing draft's selectAll). As Chrome has it: the `selectstart` is at a page's body
// (none with no body), at a text control itself, at an editing host in a shadow tree that tree's host; and what the
// listener changed is what is selected — the page's body read again, a host or a control taken out of the document, or a
// control no longer focused, selecting nothing. The bindings fire the event and select (dom-nodes.js `selectEverything`).
fn select_all_page(arena: &RealmArena, doc: NodeId, node: Option<NodeId>) -> bool {
    node.is_none_or(|n| Some(n) == arena.body_element(doc) || Some(n) == arena.first_element_child(doc))
}
fn select_all_control(arena: &RealmArena, node: NodeId) -> bool {
    arena.get(node).is_some_and(|n| n.is_html_named("input") || n.is_html_named("textarea"))
}
// __dom.selectAllTarget(doc, node | -1, selection) -> `[target | null, subject | null]`: the element its `selectstart` is
// fired at, null for none — none either where the document's selection is a range already, which this only extends
// (Chrome and Firefox, WPT selection/onselectstart-on-key-in-contenteditable), but a text control's, whose selection is
// its own — and what `selectAllWhat` is then asked of: the node, null for the page (its body or its document element
// now, whatever the listener made of them).
fn select_all_target_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(doc), node) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 1)) else {
        let none = v8::null(scope).into();
        return rv.set(v8::Array::new_with_elements(scope, &[none, none]).into());
    };
    let cid = crate::dom::realm_id(scope, &args);
    let arena = realm(scope, cid);
    let page = select_all_page(arena, doc, node);
    let control = !page && node.is_some_and(|n| select_all_control(arena, n));
    let target = match node {
        _ if page => arena.body_element(doc),
        Some(n) if control => Some(n),
        Some(n) => Some(arena.relative(arena.root_of(n), crate::dom::RELATIVE_HOST).unwrap_or(n)),
        None => None,
    };
    let extends = !control && crate::selection::document_anchor(scope, cid, args.get(2)).is_some_and(|(_, collapsed)| !collapsed);
    let items = [crate::dom::node_value(scope, target.filter(|_| !extends)), crate::dom::node_value(scope, node.filter(|_| !page))];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// …and, the event dispatched and not canceled, what is selected: `[SELECT_ALL_TEXT, control]` all of a text control's
// value, `[SELECT_ALL_CONTENTS, element]` all of the element's content, `[SELECT_ALL_EMPTIED, null]` nothing — `[SELECT_ALL_NOTHING,
// null]` leaving the selection as it is — the document's focused element given (`active`, -1 for none).
const SELECT_ALL_NOTHING: u32 = 0;
const SELECT_ALL_TEXT: u32 = 1;
const SELECT_ALL_CONTENTS: u32 = 2;
const SELECT_ALL_EMPTIED: u32 = 3;
// __dom.selectAllWhat(doc, subject | -1, active | -1) -> `[how, node | null]`.
fn select_all_what_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (doc, node, active) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 1), crate::dom::nid_arg(scope, &args, 2));
    let cid = crate::dom::realm_id(scope, &args);
    let arena = realm(scope, cid);
    let (how, node) = match (doc, node) {
        (Some(doc), None) => match arena.body_element(doc).or_else(|| arena.first_element_child(doc)) {
            Some(n) => (SELECT_ALL_CONTENTS, Some(n)),
            None => (SELECT_ALL_EMPTIED, None),
        },
        (Some(doc), Some(n)) if arena.shadow_including_root(n) != doc => (SELECT_ALL_NOTHING, None),
        (Some(_), Some(n)) if select_all_control(arena, n) => if active == Some(n) { (SELECT_ALL_TEXT, Some(n)) } else { (SELECT_ALL_NOTHING, None) },
        (Some(_), Some(n)) => (SELECT_ALL_CONTENTS, Some(n)),
        _ => (SELECT_ALL_NOTHING, None),
    };
    let items = [v8::Integer::new_from_unsigned(scope, how).into(), crate::dom::node_value(scope, node)];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// A step as the bindings take it: `[CLIPBOARD_EVENT, kind, target | null]`; `[WRITE_SELECTION]`;
// `[SELECT_ALL, node | null]`; `[BEFORE_INPUT, target, inputType, data | null, flags]`; `[EDITED, control, changed,
// fire, data, inputType]`; `[HOST_EDIT, host, command, text, inputType, flags]`; `[HOST_FRAGMENT, host, markup, pasted,
// inputType, flags]`; `[MARKUP_TEXT, markup]`.
const CLIPBOARD_EVENT: u32 = 0;
const WRITE_SELECTION: u32 = 1;
const SELECT_ALL: u32 = 2;
const BEFORE_INPUT: u32 = 3;
const EDITED: u32 = 4;
const HOST_EDIT: u32 = 5;
const HOST_FRAGMENT: u32 = 6;
const MARKUP_TEXT: u32 = 7;
fn command_step_value<'s>(scope: &mut v8::PinScope<'s, '_>, cmd: &Command, step: CommandStep) -> v8::Local<'s, v8::Value> {
    let int = |scope: &mut v8::PinScope<'s, '_>, n: u32| -> v8::Local<'s, v8::Value> { v8::Integer::new_from_unsigned(scope, n).into() };
    let items: Vec<v8::Local<v8::Value>> = match step {
        CommandStep::ClipboardEvent(target) => vec![int(scope, CLIPBOARD_EVENT), str_value(scope, cmd.name), crate::dom::node_value(scope, target)],
        CommandStep::WriteSelection => vec![int(scope, WRITE_SELECTION)],
        CommandStep::SelectAll(node) => vec![int(scope, SELECT_ALL), crate::dom::node_value(scope, node)],
        CommandStep::BeforeInput(target, data, flags) => {
            vec![int(scope, BEFORE_INPUT), crate::dom::node_value(scope, Some(target)), str_value(scope, cmd.input_type), data_value(scope, data.as_deref()), int(scope, flags)]
        }
        CommandStep::Edited(control, edited) => vec![
            int(scope, EDITED),
            crate::dom::node_value(scope, Some(control)),
            int(scope, edited.changed),
            v8::Boolean::new(scope, edited.fire).into(),
            data_value(scope, edited.data.as_deref()),
            str_value(scope, edited.input_type),
        ],
        CommandStep::HostEdit(host, text, flags) => vec![
            int(scope, HOST_EDIT),
            crate::dom::node_value(scope, Some(host)),
            str_value(scope, cmd.name),
            crate::dom::utf16_value(scope, &text),
            str_value(scope, cmd.input_type),
            int(scope, flags),
        ],
        CommandStep::HostFragment(host, markup, pasted, flags) => vec![
            int(scope, HOST_FRAGMENT),
            crate::dom::node_value(scope, Some(host)),
            crate::dom::utf16_value(scope, &markup),
            v8::Boolean::new(scope, pasted).into(),
            str_value(scope, cmd.input_type),
            int(scope, flags),
        ],
        CommandStep::MarkupText(markup) => vec![int(scope, MARKUP_TEXT), crate::dom::utf16_value(scope, &markup)],
    };
    v8::Array::new_with_elements(scope, &items).into()
}

// The command's next step to the bindings, the command kept for its answer; or, its steps taken, what it answers — the
// command over, its document free for the next.
fn answer_command(scope: &mut v8::PinScope<'_, '_>, mut cmd: Command, mut rv: v8::ReturnValue<'_, v8::Value>) {
    match cmd.steps.pop_front() {
        Some(step) => {
            let value = command_step_value(scope, &cmd, step);
            crate::dom::dom(scope).commands.push(cmd);
            rv.set(value);
        }
        None => {
            end_command(scope, &cmd);
            rv.set_bool(cmd.answer == Some(true));
        }
    }
}
fn end_command(scope: &mut v8::PinScope<'_, '_>, cmd: &Command) {
    if let Some(doc) = cmd.guarded {
        crate::dom::dom(scope).arena.document_states.command_end(doc);
    }
}

// Who asks a command: a script's `execCommand`, or the user's keys.
const BY_SCRIPT: u32 = 0;
#[allow(dead_code)]
const BY_USER: u32 = 1;
// __dom.commandGesture(docNid, command, value, who, partition, activeNid | -1, selection | null, hasView) -> the first
// step of `command` carried out in the document — by a script (`BY_SCRIPT`) or by the user's keys — its focused
// element, its selection's state and whether it has a browsing context given; or what it answers: false for no such
// command, for one with nothing to act on, and for a script's — or a formatting key's — while one of the document's is
// running (Chrome and Firefox answer false to an `execCommand` a running one's event listeners ask).
fn command_gesture_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(false);
    let name = args.get(1).to_rust_string_lossy(scope);
    let Some(&(canonical, _, input_type, action)) = command(&name) else { return };
    let by_script = args.get(3).uint32_value(scope) == Some(BY_SCRIPT);
    let clipboard = matches!(action, Action::Cut | Action::Copy | Action::Paste);
    let guarded = crate::dom::nid_arg(scope, &args, 0).filter(|_| by_script || !clipboard);
    if guarded.is_some_and(|doc| !crate::dom::dom(scope).arena.document_states.command_begin(doc)) {
        return;
    }
    let value = args.get(2);
    let mut cmd = Command {
        cid: crate::dom::realm_id(scope, &args),
        guarded,
        name: canonical,
        action,
        input_type,
        value: if value.is_null_or_undefined() { Vec::new() } else { crate::dom::utf16_arg(scope, value) },
        asked: if by_script { ASKED_BY_SCRIPT } else { GESTURE_AFTER_EVENT },
        partition: args.get(4).integer_value(scope).unwrap_or(0) as u64,
        steps: std::collections::VecDeque::new(),
        last: None,
        answer: None,
    };
    let now = Now::of(scope, &args, 5);
    // (…a user's clipboard action begins at its event, whatever there is to act on: Clipboard API §8)
    if clipboard && !by_script {
        clipboard_event(scope, &mut cmd, &now);
    } else {
        carry_out(scope, &mut cmd, &now);
    }
    answer_command(scope, cmd, rv);
}
// __dom.commandNext(answer, store, activeNid | -1, selection | null, hasView) -> the next step of the command being
// carried out, the step last handed out answered — a clipboard event's or a `beforeinput`'s whether it was canceled
// (and the clipboard event's data's `store`), a MARKUP_TEXT's the fragment, a host's edit whether it did anything — and
// the document's state given as it is now; what the command answers at its end.
fn command_next_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(mut cmd) = crate::dom::dom(scope).commands.pop() else { return rv.set_bool(false) };
    let now = Now::of(scope, &args, 2);
    if cmd.steps.is_empty() {
        match cmd.last.take() {
            // A clipboard event canceled ends its action (§8): a paste with nothing done; a copy or a cut with what its
            // page left in the event's store written to the session's clipboard in the selection's stead.
            Some(Asks::Canceled(Canceled::ClipboardEvent)) if args.get(0).is_true() => {
                let wrote = cmd.action != Action::Paste;
                if wrote {
                    crate::drag_data_store::write_to_clipboard(scope, args.get(1), cmd.partition);
                }
                cmd.answer = Some(wrote);
            }
            // (…a `beforeinput` canceled ends the command, what a cut wrote kept: Chrome)
            Some(Asks::Canceled(Canceled::BeforeInput)) if args.get(0).is_true() => cmd.answer = Some(true),
            Some(Asks::Canceled(event)) => {
                cmd.asked = match (event, cmd.asked) {
                    (Canceled::BeforeInput, _) => GESTURE_EDIT,
                    (_, ASKED_BY_SCRIPT) => SCRIPT_AFTER_EVENT,
                    (_, asked) => asked,
                };
                carry_out(scope, &mut cmd, &now);
            }
            Some(Asks::Fragment(step, node)) => {
                let text = crate::dom::nid_arg(scope, &args, 0).map_or_else(Vec::new, |fragment| markup_plain_text(realm(scope, cmd.cid), fragment));
                edit(scope, &mut cmd, step, node, text, 0);
            }
            Some(Asks::Did) => cmd.answer = Some(args.get(0).is_true()),
            None => {}
        }
    }
    answer_command(scope, cmd, rv);
}
// __dom.commandAbort(): the command being carried out is over — a step of it threw.
fn command_abort_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(cmd) = crate::dom::dom(scope).commands.pop() {
        end_command(scope, &cmd);
    }
}

// The text a plain editor makes of markup (a `plaintext-only` host's or a text control's `insertHTML`): as it would show —
// white space collapsed but in a `<pre>`, whose line feeds and runs stand; a line break for a `<br>` and between blocks,
// none at the edges; nothing of what shows none (a script, a style, a `noscript`, a `noframes`, a document's metadata).
// (editing/plaintext-only/insertHTML.html, Chrome, Firefox.)
const PLAIN_TEXT_SKIPS: [&str; 10] = ["script", "style", "noscript", "noframes", "title", "meta", "link", "base", "head", "template"];
struct PlainText {
    out: Vec<u16>,
    // A break owed before what comes next, and a space a run left, none written yet.
    owed_break: bool,
    owed_space: bool,
}
impl PlainText {
    fn line_start(&self) -> bool {
        self.out.is_empty() || self.out.last() == Some(&0x0A)
    }
    fn flush(&mut self) {
        if self.owed_break && !self.line_start() {
            self.out.push(0x0A);
        }
        self.owed_break = false;
        if std::mem::take(&mut self.owed_space) && !self.line_start() {
            self.out.push(0x20);
        }
    }
    fn walk(&mut self, arena: &RealmArena, id: NodeId, pre: bool) {
        let Some(n) = arena.get(id) else { return };
        match n.kind {
            NodeKind::Text if pre => {
                self.flush();
                self.out.extend_from_slice(&n.data);
            }
            NodeKind::Text => {
                for &u in n.data.iter() {
                    if matches!(u, 0x20 | 0x09 | 0x0A | 0x0C | 0x0D) {
                        self.owed_space = true;
                    } else {
                        self.flush();
                        self.out.push(u);
                    }
                }
            }
            NodeKind::Element if PLAIN_TEXT_SKIPS.iter().any(|t| (*n.local_name).eq_ignore_ascii_case(t)) => {}
            NodeKind::Element if n.is_html_named("br") => {
                self.owed_space = false;
                self.owed_break = false;
                self.out.push(0x0A);
            }
            NodeKind::Element => {
                let block = crate::rendered::is_block_tag(&n.local_name);
                if block {
                    self.owed_break = true;
                    self.owed_space = false;
                }
                let pre = pre || n.is_html_named("pre") || n.is_html_named("listing");
                for &c in &n.children {
                    self.walk(arena, c, pre);
                }
                if block {
                    self.owed_break = true;
                    self.owed_space = false;
                }
            }
            _ => {}
        }
    }
}
fn markup_plain_text(arena: &RealmArena, fragment: NodeId) -> Vec<u16> {
    let mut text = PlainText { out: Vec::new(), owed_break: false, owed_space: false };
    for &c in arena.get(fragment).map_or(&[][..], |n| &n.children[..]) {
        text.walk(arena, c, false);
    }
    text.out
}
// The element a clipboard event is fired at (Clipboard API "fire a clipboard event" — whose "focused node" is
// w3c/clipboard-apis#70, open — as Chrome and Firefox both have it, editable context or not): a focused text control;
// else the element holding the start of the selection's range; else the body, a focused button's selection-less page
// too.
fn clipboard_event_target(scope: &mut v8::PinScope<'_, '_>, cid: i32, active: Option<NodeId>, selection: v8::Local<'_, v8::Value>) -> Option<NodeId> {
    if let Some(control) = typed_control(realm(scope, cid), active) {
        return Some(control);
    }
    let start = crate::selection::document_start(scope, cid, selection);
    let doc = crate::selection::document_of(scope, selection)?;
    let arena = realm(scope, cid);
    let mut at = start;
    while let Some(n) = at {
        if arena.is_element(n) {
            return Some(n);
        }
        at = arena.parent_of(n);
    }
    arena.relative(doc, crate::dom::RELATIVE_BODY)
}
// __dom.clipboardMarkup(fragmentNid, startNid, endNid, documentNid) -> what a copy holds of a Range's contents as markup: the
// clone of them `fragment`, in the inline elements that hold the whole of it (`<b>f[o]o</b>` is `<b>o</b>`, its ancestors' up
// to the block or the editing host holding it), its `href`s and `src`s absolute against the document: Chrome, Firefox.
fn clipboard_markup_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    let (Some(fragment), Some(start), Some(end)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 1), crate::dom::nid_arg(scope, &args, 2)) else { return };
    let arena = realm(scope, cid);
    let mut holders = Vec::new();
    let mut at = Some(crate::ranges::common_ancestor(arena, start, end));
    while let Some(n) = at {
        if arena.is_element(n) {
            if arena.editing_host(n) == Some(n) || crate::editing::inline_level(arena, n) != Some(true) {
                break;
            }
            holders.push(n);
        }
        at = arena.parent_of(n);
    }
    let base = crate::dom::nid_arg(scope, &args, 3).and_then(|doc| {
        let url = realm(scope, cid).document_base_url(doc);
        ada_url::Url::parse(url.as_str(), None).ok()
    });
    let out = crate::serialize::html_in(realm(scope, cid), fragment, &holders, base);
    rv.set(crate::dom::utf16_value(scope, &out));
}
// What a command's edit of a text control comes to: what it changed (text_selection.rs `TYPED_*`), whether `input` fires
// for it, its `data` and `inputType`.
#[derive(Debug, PartialEq)]
struct ControlEdited {
    changed: u32,
    fire: bool,
    data: Option<Vec<u16>>,
    input_type: &'static str,
}
// A command's edit of the text control `id`, its `value` what goes in — where `at` says (`TYPE_*`: the selection a script
// reads, or the one a user made) — as Chrome takes it; a user edit, so a `change` is owed on blur. Text and markup's text
// fire `input` where something went in or the selection was replaced (`maxlength` may leave no room, a number field refuse
// it: none there, and one for text the same as what it replaced), its `data` what went in — markup's in an input
// `insertText`, a textarea's with neither `inputType` nor `data` and whatever went in (Chrome; Firefox inserts nothing and
// no spec says); a cut and a paste always, a paste's `data` what went in (a text control's: Input Events §4); a deletion
// Backspace's or Delete's at the selection a script reads — its start where none was ever set, Chrome's caret after
// focus() — where the value changed; a line break where it went in, into a textarea: an input takes none and stays as it
// was (Chrome).
fn control_command(arena: &mut RealmArena, id: NodeId, action: Action, input_type: &'static str, value: &[u16], at: u32) -> ControlEdited {
    use crate::text_selection::{EDIT_AT_SELECTION, EDIT_BACKSPACE, EDIT_DELETE, TYPED_VALUE};
    let selected = arena.text_selection(id).0;
    let selected = selected.start != selected.end;
    let textarea = arena.get(id).is_some_and(|n| n.is_html_named("textarea"));
    let mut edited = ControlEdited { changed: 0, fire: false, data: None, input_type };
    match action {
        Action::Delete | Action::ForwardDelete => {
            let key = if action == Action::ForwardDelete { EDIT_DELETE } else { EDIT_BACKSPACE };
            edited.changed = arena.edit_control(id, key | EDIT_AT_SELECTION);
            edited.fire = edited.changed & TYPED_VALUE != 0;
            if edited.fire {
                arena.mark_change(id, true);
            }
        }
        Action::LineBreak | Action::Paragraph if !textarea => {}
        Action::LineBreak | Action::Paragraph => {
            let (changed, typed) = arena.type_text(id, &[0x0A], at);
            arena.mark_change(id, true);
            edited.changed = changed;
            edited.fire = !typed.is_empty();
        }
        Action::Cut => {
            edited.changed = arena.type_text(id, &[], at).0;
            arena.mark_change(id, true);
            edited.fire = true;
        }
        _ => {
            // (…a line break a single-line control takes a space, a user's paste's as a script's: Chrome, Firefox)
            let lines = if textarea { std::borrow::Cow::Borrowed(value) } else { crate::text_selection::single_line_text(value) };
            let (changed, typed) = arena.type_text(id, &lines, at);
            arena.mark_change(id, true);
            edited.changed = changed;
            match action {
                Action::Paste => edited.fire = true,
                Action::Html if textarea => edited.fire = true,
                Action::Html => edited.input_type = "insertText",
                _ => {}
            }
            edited.fire |= !typed.is_empty() || selected;
            // (…a paste of a clipboard holding no text none: Chrome)
            let no_data = (action == Action::Html && textarea) || (action == Action::Paste && value.is_empty());
            if !no_data {
                edited.data = Some(typed);
            }
        }
    }
    edited
}
// The style attribute a styling command's span carries, and the `input` event's `data`: `property: value` as an inline
// style of the document serializes it, in its mode (a quirks one's hashless colour) — '' for a value that does not parse,
// which styles nothing; the data a colour as the value's CSS serialization — a legacy-syntax one's (a name, a hex, rgb()),
// lowercased where it is a bare word, `currentcolor` and the CSS-wide keywords so; the string itself where it does not
// parse — Chrome's report; a font name as given.
fn command_style(scope: &mut v8::PinScope<'_, '_>, cid: i32, quirks: bool, property: &str, value: &str) -> (String, String) {
    let key = crate::cssom_decl::Key::new("", crate::cssom_decl::Kind::Style, quirks, "about:blank");
    let text = crate::cssom_decl::set(&key, None, property, value, false).map(|w| w.text).unwrap_or_default();
    let data = if property.ends_with("color") {
        let trimmed = value.trim_matches(|c: char| c.is_ascii_whitespace());
        let d = crate::dom::dom(scope);
        let arena = d.arena.enter(cid);
        let parsed = crate::style::parse_color(d.styles.get(&cid), arena, trimmed, "").filter(|c| c.is_legacy_syntax());
        if trimmed.eq_ignore_ascii_case("currentcolor") {
            "currentcolor".to_owned()
        } else if let Some(color) = parsed {
            style_traits::ToCss::to_css_string(&color)
        } else if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_alphabetic()) {
            trimmed.to_ascii_lowercase()
        } else {
            trimmed.to_owned()
        }
    } else {
        value.to_owned()
    };
    (text, data)
}

// (…an element of the local name `tag`, ASCII case-insensitively, in any namespace: the tags the commands compare)
fn tag_is(arena: &RealmArena, id: NodeId, tag: &str) -> bool {
    arena.get(id).is_some_and(|n| n.kind == NodeKind::Element && (*n.local_name).eq_ignore_ascii_case(tag))
}

// Where the selection goes after a command: left where it is, collapsed at a place, around a node; or collapsed at a
// place after an edit that moved its range already, so the change is one to announce however the collapse finds it.
enum Caret {
    Keep,
    At(NodeId, u32),
    Around(NodeId, u32, NodeId, u32),
    Moved(NodeId, u32),
}
// …by the code `editCommand` answers it with.
const CARET_KEEP: i32 = 0;
const CARET_AT: i32 = 1;
const CARET_AROUND: i32 = 2;
const CARET_MOVED: i32 = 3;

// __dom.editCommand(hostNid, anchorNid, anchorOffset, focusNid, focusOffset, command, value, documentNid, steps) -> [fire,
// data, alignment, caret, place…, styled, nodes…, copies, changes…], or undefined for a command it does not know or a
// selection out of the host: the edit of `command` (`value` its argument) in the editing host `host` over the selection —
// whether the bindings fire `input` for it, with what `data`; the `text-align` they give the elements it answers ('' to
// clear their style); where the selection goes (`Caret`: 0 left, 1 collapsed: node, offset, 2 around: node, offset, node,
// offset, 3 collapsed, a change to announce: node, offset); the elements whose CSS the bindings set; then, as `editInsert`
// answers them, the elements it copied and the changes of children it made.
//
// The commands of the plain text kinds — text, markup's text, a deletion, a break, a cut and a paste — say whether anything went in or
// came out, and answer the same for a selection nowhere they can edit: `input` is fired where it did and none where it
// did not, true all the same (Chrome): text the selection's deletion for none, a cut's and a paste's `input` only where
// it deleted or inserted (Chrome, Firefox). Every other is the edit of the selection's range, in the editing host it is in.
fn edit_command(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(host), Some(anchor), Some(focus)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 1), crate::dom::nid_arg(scope, &args, 3)) else { return };
    let (ao, fo) = (args.get(2).uint32_value(scope).unwrap_or(0), args.get(4).uint32_value(scope).unwrap_or(0));
    let Some(&(canonical, _, _, action)) = command(&args.get(5).to_rust_string_lossy(scope)) else { return };
    let value = crate::dom::utf16_arg(scope, args.get(6));
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(8)) else { return };
    let caller = crate::dom::realm_id(scope, &args);
    let Some(cid) = crate::dom::dom(scope).arena.get(host).map(|n| n.realm) else { return };
    crate::cloning::begin_clone(scope);
    let steps = v8::Local::new(scope, steps);
    let (a, f) = ((anchor, ao), (focus, fo));
    let (mut fire, mut data, mut align, mut caret, mut styled) = (false, None, "", Caret::Keep, Vec::new());
    let (mut changes, mut copies, mut held) = (Vec::new(), Vec::new(), Vec::new());
    match action {
        Action::Text | Action::Html | Action::Paste | Action::LineBreak | Action::Paragraph if !(matches!(action, Action::Text | Action::Html) && value.is_empty()) => {
            let kind = match action {
                Action::LineBreak => crate::editing_insert::LINE_BREAK,
                Action::Paragraph => crate::editing_insert::PARAGRAPH,
                Action::Paste | Action::Html => crate::editing_insert::PASTED_TEXT,
                _ => crate::editing_insert::TEXT,
            };
            if let Some(made) = crate::editing_insert::insertion(scope, caller, steps, a, f, kind, &value) {
                fire = true;
                caret = made.caret.map_or(Caret::Keep, |(node, offset)| Caret::Moved(node, offset));
                (changes, copies, held) = (made.changes, made.copies, made.held);
            }
            if action == Action::Text {
                data = Some(value);
            }
        }
        Action::Delete | Action::ForwardDelete | Action::Text | Action::Html | Action::Cut => {
            // (…of a selection, where these ask one: `execCommand('insertText', false, '')` at a caret, none)
            let selection_only = matches!(action, Action::Text | Action::Html | Action::Cut);
            if !(selection_only && a == f) {
                if let Some((_, place, made)) = crate::editing_delete::deletion(scope, &args, steps, a, f, action == Action::ForwardDelete, false) {
                    fire = true;
                    caret = Caret::Moved(place.0, place.1);
                    changes = made;
                }
            }
            if action == Action::Text {
                data = Some(value);
            }
        }
        _ => {
            // (…its range as the selection's in the editing host it is in — its anchor's, the focus clamped to it, nothing
            // selected in a comment: editing.rs `selection_host` — where `host` is the anchor's root editable element (a
            // `contenteditable=true` nested in an editable one edits in its own, the outer root firing `input`); a selection
            // of another host's, or none, edits nothing: Chrome)
            let arena = realm(scope, cid);
            let Some((host, range)) = crate::editing::selection_host(arena, a, f).filter(|_| arena.editing_root(anchor) == Some(host)) else { return };
            let mut edit = Edit { cid, caller, steps, host, changes: &mut changes, copies: &mut copies, held: &mut held };
            let value_text = String::from_utf16_lossy(&value);
            let done = match action {
                Action::Style(property) => {
                    let quirks = crate::dom::quirks_arg(scope, &args, 7);
                    let (style, reported) = command_style(scope, cid, quirks, property, &value_text);
                    data = Some(reported.encode_utf16().collect());
                    // (…a value that styles nothing makes no span: the `input` alone where it would have styled the
                    // selection — none for a caret, as a value that styles fires none there: Chrome)
                    if style.is_empty() {
                        Some((range.0 != range.1, Caret::Keep, Vec::new()))
                    } else {
                        let units: Vec<u16> = style.encode_utf16().collect();
                        wrap(scope, &mut edit, range, "span", None, Some(("style", &units[..])), false)
                    }
                }
                Action::FontSize => {
                    let Some(size) = legacy_font_size(&value_text).map(|s| s.to_string()) else { return };
                    // (…nothing to wrap where everything selected is that size already — `3` over plain text, `4` in a
                    // `<font size=4>` — and the command is carried out all the same)
                    if crate::command_state::font_size_of(scope, cid, range).as_deref() == Some(&size) {
                        Some((false, Caret::Keep, Vec::new()))
                    } else {
                        let units: Vec<u16> = size.encode_utf16().collect();
                        wrap(scope, &mut edit, range, "font", None, Some(("size", &units[..])), true)
                    }
                }
                Action::Align(alignment) => {
                    align = alignment;
                    justify(scope, &mut edit, range.0)
                }
                Action::RemoveFormat => {
                    let block = selection_block(realm(scope, cid), host, range.0, true);
                    Some((true, Caret::Keep, block.filter(|&b| b != host).into_iter().collect()))
                }
                Action::Link => {
                    data = Some(value.clone());
                    wrap(scope, &mut edit, range, "a", None, Some(("href", &value[..])), false)
                }
                Action::Edit => match canonical {
                    "insertorderedlist" => list(scope, &mut edit, range, "ol"),
                    "insertunorderedlist" => list(scope, &mut edit, range, "ul"),
                    "bold" => wrap(scope, &mut edit, range, "b", None, None, false),
                    "italic" => wrap(scope, &mut edit, range, "i", None, None, false),
                    "underline" => wrap(scope, &mut edit, range, "u", None, None, false),
                    "strikethrough" => wrap(scope, &mut edit, range, "strike", None, None, false),
                    "superscript" => wrap(scope, &mut edit, range, "sup", Some("sub"), None, false),
                    "subscript" => wrap(scope, &mut edit, range, "sub", Some("sup"), None, false),
                    "indent" => indent(scope, &mut edit, range.0),
                    "outdent" => outdent(scope, &mut edit, range.0),
                    "unlink" => unlink(scope, &mut edit, range),
                    "inserthorizontalrule" => horizontal_rule(scope, &mut edit, range),
                    _ => return,
                },
                _ => return,
            };
            // (…where a copy's shadow root threw, what it changed answered all the same, the selection kept, for the
            // bindings to finish before they throw it: `takeCloneException`)
            (fire, caret, styled) = match done {
                Some(done) => done,
                None if crate::dom::dom(scope).clone_exception.is_some() => (false, Caret::Keep, Vec::new()),
                None => return,
            };
        }
    }
    answer_edit(scope, &mut rv, cid, fire, data.as_deref(), align, caret, &styled, &copies, &changes, held);
}

// __dom.editInsertFragment(hostNid, anchorNid, anchorOffset, focusNid, focusOffset, fragmentNid, steps, pasted) -> as
// `editCommand` answers (`input` fired; its `data` none), or undefined where nothing goes in: the children of `fragment`, a
// document fragment of the document's, at the start of the selection in the editing host `host` (the Editing draft's
// insertHTML: the selection deleted before the fragment is made, in the place that left), the caret after the last of
// them (`Edit::fragment`) — where the draft says; `pasted`, which it does not, at the end of what the last holds: Chrome,
// Firefox.
fn edit_insert_fragment(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(host), Some(anchor), Some(focus), Some(fragment)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 1), crate::dom::nid_arg(scope, &args, 3), crate::dom::nid_arg(scope, &args, 5)) else { return };
    let (ao, fo) = (args.get(2).uint32_value(scope).unwrap_or(0), args.get(4).uint32_value(scope).unwrap_or(0));
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(6)) else { return };
    let caller = crate::dom::realm_id(scope, &args);
    let Some(cid) = crate::dom::dom(scope).arena.get(host).map(|n| n.realm) else { return };
    crate::cloning::begin_clone(scope);
    let steps = v8::Local::new(scope, steps);
    let arena = realm(scope, cid);
    let Some((host, range)) = crate::editing::selection_host(arena, (anchor, ao), (focus, fo)).filter(|_| arena.editing_root(anchor) == Some(host)) else { return };
    let kids = arena.get(fragment).map_or_else(Vec::new, |n| n.children.to_vec());
    if kids.is_empty() {
        return;
    }
    let pasted = args.get(7).is_true();
    let mut descendants = Vec::new();
    let mut stack: Vec<NodeId> = kids.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        descendants.push(id);
        stack.extend(arena.get(id).map_or(&[][..], |n| &n.children[..]).iter().rev());
    }
    let (mut changes, mut copies, mut held) = (Vec::new(), Vec::new(), Vec::new());
    let mut edit = Edit { cid, caller, steps, host, changes: &mut changes, copies: &mut copies, held: &mut held };
    let caret = match edit.fragment(scope, range.0, &kids, &descendants) {
        Some((node, offset)) if pasted => {
            // (…what shows nothing told by the styles the pasted nodes have: they are styled first — a paste, no keystroke)
            let place = crate::rendered::with_engine(scope, &args, |engine, arena, now| {
                engine.flush(arena, now);
                let before = arena.get(node).map_or(&[][..], |n| &n.children[..(offset as usize).min(n.children.len())]);
                crate::editing_insert::shown_end(arena, before)
            });
            let (node, offset) = place.flatten().unwrap_or((node, offset));
            Caret::At(node, offset)
        }
        Some((node, offset)) => Caret::At(node, offset),
        None if crate::dom::dom(scope).clone_exception.is_some() => Caret::Keep,
        None => return,
    };
    answer_edit(scope, &mut rv, cid, true, None, "", caret, &[], &copies, &changes, held);
}

// (…what `editCommand` answers)
#[allow(clippy::too_many_arguments)]
fn answer_edit(
    scope: &mut v8::PinScope<'_, '_>,
    rv: &mut v8::ReturnValue<'_, v8::Value>,
    cid: i32,
    fire: bool,
    data: Option<&[u16]>,
    align: &str,
    caret: Caret,
    styled: &[NodeId],
    copies: &crate::cloning::BindingsSteps,
    changes: &[crate::mutation::Change],
    held: Vec<v8::cppgc::Persistent<crate::node_handle::NodeHandle>>,
) {
    let mut out: Vec<v8::Local<'_, v8::Value>> = vec![
        v8::Boolean::new(scope, fire).into(),
        data_value(scope, data),
        str_value(scope, align),
    ];
    let places: Vec<(NodeId, u32)> = match caret {
        Caret::Keep => {
            out.push(v8::Integer::new(scope, CARET_KEEP).into());
            Vec::new()
        }
        Caret::At(node, offset) => {
            out.push(v8::Integer::new(scope, CARET_AT).into());
            vec![(node, offset)]
        }
        Caret::Around(a, ao, b, bo) => {
            out.push(v8::Integer::new(scope, CARET_AROUND).into());
            vec![(a, ao), (b, bo)]
        }
        Caret::Moved(node, offset) => {
            out.push(v8::Integer::new(scope, CARET_MOVED).into());
            vec![(node, offset)]
        }
    };
    for (node, offset) in places {
        out.push(crate::dom::node_value(scope, Some(node)));
        if crate::dom::factory_threw(scope) {
            return;
        }
        out.push(v8::Integer::new_from_unsigned(scope, offset).into());
    }
    out.push(v8::Integer::new_from_unsigned(scope, styled.len() as u32).into());
    let styled = crate::dom::nodes_value(scope, cid, styled);
    let Ok(styled) = v8::Local::<v8::Array>::try_from(styled) else { return };
    for k in 0..styled.length() {
        out.push(styled.get_index(scope, k).unwrap_or_else(|| v8::null(scope).into()));
    }
    out.push(v8::Integer::new_from_unsigned(scope, copies.len() as u32).into());
    out.extend(crate::cloning::bindings_value(scope, cid, copies));
    out.extend(crate::mutation::changes_value(scope, cid, changes));
    if crate::dom::factory_threw(scope) {
        return;
    }
    drop(held);
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}

// What a paste makes no part of the page of the markup it is given, as Chrome and Firefox both take it (the Clipboard API
// says "the most suitable content", and "if the implementation supports pasting HTML" leaves the rest to it): the elements
// that run, load or say something of a document — a script; a frame, an object, an embed (Firefox; Chrome falls back to
// the text for those, and keeps a frame); a document's own metadata; a `<style>` that imports (Chrome drops the style,
// Firefox the rule); an animation that would make a link a script's — and comments; of the rest, `on*` handlers and the URL
// attributes that would run a script (`<a href="javascript:…">`). A template's contents, inert as they are, likewise.
const PASTE_DROPS: [&str; 11] = ["script", "iframe", "frame", "frameset", "object", "embed", "applet", "meta", "title", "base", "link"];
const PASTE_URLS: [&str; 8] = ["href", "src", "action", "formaction", "data", "xlink:href", "background", "poster"];
const ANIMATIONS: [&str; 3] = ["animate", "set", "animatetransform"];
const ANIMATED_VALUES: [&str; 4] = ["values", "to", "from", "by"];
fn paste_removals(arena: &RealmArena, fragment: NodeId) -> (Vec<NodeId>, Vec<(NodeId, String)>) {
    let (mut nodes, mut attributes) = (Vec::new(), Vec::new());
    let mut stack: Vec<NodeId> = arena.get(fragment).map_or_else(Vec::new, |n| n.children.to_vec());
    let attr = |n: &crate::dom::NodeData, wanted: &str| n.attributes.iter().find(|(k, _)| k.eq_ignore_ascii_case(wanted)).map(|(_, v)| v.clone());
    while let Some(id) = stack.pop() {
        let Some(n) = arena.get(id) else { continue };
        let named = |names: &[&str]| names.iter().any(|d| (*n.local_name).eq_ignore_ascii_case(d));
        match n.kind {
            NodeKind::Comment | NodeKind::ProcessingInstruction => nodes.push(id),
            NodeKind::Element if named(&PASTE_DROPS) => nodes.push(id),
            NodeKind::Element if named(&["style"]) && arena.text_content(id).iter().copied().collect::<Vec<u16>>().windows(7).any(|w| String::from_utf16_lossy(w).eq_ignore_ascii_case("@import")) => nodes.push(id),
            NodeKind::Element if named(&ANIMATIONS) && attr(n, "attributeName").is_some_and(|a| a.eq_ignore_ascii_case("href") || a.eq_ignore_ascii_case("xlink:href")) && ANIMATED_VALUES.iter().any(|v| attr(n, v).is_some_and(|value| value.split(';').any(runs_script))) => nodes.push(id),
            NodeKind::Element => {
                for (name, value) in &n.attributes {
                    let handler = name.len() > 2 && name.as_bytes()[..2].eq_ignore_ascii_case(b"on");
                    let scripted = PASTE_URLS.iter().any(|u| name.eq_ignore_ascii_case(u)) && runs_script(value);
                    if handler || scripted {
                        attributes.push((id, name.to_string()));
                    }
                }
                stack.extend(n.children.iter().copied());
                stack.extend(n.template_content.and_then(|t| arena.get(t)).map_or(&[][..], |t| &t.children[..]).iter().copied());
            }
            _ => {}
        }
    }
    (nodes, attributes)
}
// Whether a URL attribute's value is a `javascript:` one, as a URL parser reads it: past C0 controls and spaces, tabs and
// newlines anywhere in it dropped.
fn runs_script(value: &str) -> bool {
    let scheme = value.trim_start_matches(|c: char| c <= ' ').chars().filter(|c| !matches!(c, '\t' | '\n' | '\r'));
    let lower: String = scheme.take(11).map(|c| c.to_ascii_lowercase()).collect();
    lower == "javascript:"
}
// __dom.pasteRemovals(fragmentNid) -> [nodes, element, attribute, …]: what the bindings take out of a paste's fragment
// before it goes in (`paste_removals`).
fn paste_removals_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope, &args);
    let Some(fragment) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let (nodes, attributes) = paste_removals(realm(scope, cid), fragment);
    let mut out = vec![crate::dom::nodes_value(scope, cid, &nodes)];
    for (element, name) in attributes {
        out.push(crate::dom::node_value(scope, Some(element)));
        out.push(str_value(scope, &name));
    }
    if crate::dom::factory_threw(scope) {
        return;
    }
    rv.set(v8::Array::new_with_elements(scope, &out).into());
}

// A command's result: whether `input` fires for it, where the selection goes, and the elements whose CSS the bindings
// set. None where a change could not be made (a node factory's exception, the page's).
type Done = Option<(bool, Caret, Vec<NodeId>)>;

// The block container holding the selection's start (editing.rs `edit_ancestor`), entering an element start's child at
// its offset with `descend`.
fn selection_block(arena: &RealmArena, host: NodeId, (node, offset): (NodeId, u32), descend: bool) -> Option<NodeId> {
    crate::editing::block_container_of(arena, host, node, offset, descend)
}

// insertOrderedList / insertUnorderedList: in a list item of a list of `tag`, the list toggled off — each item's
// children lifted out in its place; of the other kind, the list retagged; in none, the block holding the caret (the
// host's inline content where it has none) wrapped in a list of one item, the caret at its end.
// The selection a block command leaves: the range it was asked with, kept — the nodes of its boundary points were moved,
// not made again — a point in an element the command replaced (`from`) in the one that took its children (`to`). (The
// execCommand draft's "record the values" / "restore the values" around a block's children; Chrome and Firefox keep
// `[foo]` selected through `insertOrderedList`.)
fn kept((start, end): ((NodeId, u32), (NodeId, u32)), from: NodeId, to: NodeId) -> Caret {
    let at = |n: NodeId| if n == from { to } else { n };
    Caret::Around(at(start.0), start.1, at(end.0), end.1)
}
fn list(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, range: ((NodeId, u32), (NodeId, u32)), tag: &str) -> Done {
    let (node, offset) = range.0;
    let arena = realm(scope, edit.cid);
    let item = crate::editing::list_item_of(arena, edit.host, node, offset);
    if let Some(item) = item {
        let list = arena.parent_of(item)?;
        let parent = arena.parent_of(list)?;
        if tag_is(arena, list, tag) {
            let items = arena.get(list)?.children.to_vec();
            // (…a point in an item or in the list itself has nowhere of its own to be kept)
            let inside = |n: NodeId| n == list || items.contains(&n);
            let caret = if inside(range.0 .0) || inside(range.1 .0) { Caret::Keep } else { kept(range, list, list) };
            for i in items {
                let kids = realm(scope, edit.cid).get(i).map_or_else(Vec::new, |n| n.children.to_vec());
                edit.move_before(scope, parent, &kids, Some(list))?;
            }
            edit.remove(scope, list)?;
            return Some((true, caret, Vec::new()));
        }
        let kids = arena.get(list)?.children.to_vec();
        let retagged = edit.element(scope, list, tag);
        edit.move_into(scope, retagged, &kids)?;
        edit.replace(scope, list, retagged)?;
        return Some((true, kept(range, list, retagged), Vec::new()));
    }
    let block = selection_block(arena, edit.host, (node, offset), false).unwrap_or(edit.host);
    let (item, list) = (edit.element(scope, block, "li"), edit.element(scope, block, tag));
    edit.insert(scope, list, &[item], None)?;
    let kids = realm(scope, edit.cid).get(block)?.children.to_vec();
    edit.move_into(scope, item, &kids)?;
    if block == edit.host {
        edit.insert(scope, block, &[list], None)?;
    } else {
        edit.replace(scope, block, list)?;
    }
    Some((true, kept(range, block, item), Vec::new()))
}
// The `fontSize` command's value as the legacy font size it sets (execCommand draft, "The fontSize command"): "If value
// is not a valid floating point number, and would not be a valid floating point number if a single leading "+"
// character were stripped, return false." — then its sign taken off as the mode, "the rules for parsing non-negative
// integers" applied to the rest (none for ".5", which begins with no digit: Chrome and Firefox do nothing either),
// relative to 3 where it was signed, held to 1–7.
pub(crate) fn legacy_font_size(value: &str) -> Option<i64> {
    let value = value.trim_matches(|c: char| c.is_ascii_whitespace());
    if !valid_float(value) && !value.strip_prefix('+').is_some_and(valid_float) {
        return None;
    }
    let (relative, rest) = match value.as_bytes()[0] {
        b'+' => (1, &value[1..]),
        b'-' => (-1, &value[1..]),
        _ => (0, value),
    };
    let digits = &rest[..rest.bytes().take_while(u8::is_ascii_digit).count()];
    let number = if digits.is_empty() { return None } else { digits.parse::<i64>().unwrap_or(i64::from(i32::MAX)) };
    Some(if relative == 0 { number } else { 3 + relative * number }.clamp(1, 7))
}
// HTML's "valid floating-point number": an optional "-", digits with an optional fraction or a fraction alone, an
// optional exponent.
fn valid_float(s: &str) -> bool {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let s = s.strip_prefix('-').unwrap_or(s);
    let whole = digits(s);
    let mut rest = &s[whole..];
    if let Some(fraction) = rest.strip_prefix('.') {
        let n = digits(fraction);
        if n == 0 {
            return false;
        }
        rest = &fraction[n..];
    } else if whole == 0 {
        return false;
    }
    match rest.strip_prefix(['e', 'E']) {
        Some(exponent) => {
            let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
            !exponent.is_empty() && digits(exponent) == exponent.len()
        }
        None => rest.is_empty(),
    }
}

// The selected text wrapped innermost — each text node the range covers split at the slice's edges, the slice moved
// into a new `tag` element (with `attribute` set: a link's `href`, a span's `style`) where it was, so chained commands nest — `exclusive` (superscript and
// subscript) first unwrapping a conflicting element that wraps the selected text alone; the selection around a single
// wrapped run. `input` only where it wrapped any, as Chrome.
fn wrap(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, (start, end): ((NodeId, u32), (NodeId, u32)), tag: &str, exclusive: Option<&str>, attribute: Option<(&str, &[u16])>, in_text: bool) -> Done {
    if start == end {
        return Some((false, Caret::Keep, Vec::new()));
    }
    let runs = realm(scope, edit.cid).covered_text(start, end);
    let mut targets = Vec::with_capacity(runs.len());
    for (node, from, to) in runs {
        let len = realm(scope, edit.cid).get(node).map_or(0, |n| n.data.len() as u32);
        if to < len {
            edit.split_at(scope, (node, to))?;
        }
        let target = if from > 0 { edit.split_at(scope, (node, from))?.1? } else { node };
        targets.push(target);
    }
    let selected: std::collections::HashSet<NodeId> = if exclusive.is_some() { targets.iter().copied().collect() } else { Default::default() };
    let mut wrappers = Vec::with_capacity(targets.len());
    for &t in &targets {
        if let Some(other) = exclusive {
            unwrap_exclusive(scope, edit, t, other, &selected)?;
        }
        let parent = realm(scope, edit.cid).parent_of(t)?;
        let wrapper = edit.element(scope, parent, tag);
        if let Some((name, units)) = attribute {
            let lossy = String::from_utf16_lossy(units);
            let exact = if lossy.encode_utf16().eq(units.iter().copied()) { Vec::new() } else { vec![(name.to_owned(), units.to_vec())] };
            crate::dom::replace_attributes(scope, edit.cid, wrapper, vec![(name.to_owned(), lossy)], exact, None);
        }
        edit.insert(scope, parent, &[wrapper], Some(t))?;
        edit.move_into(scope, wrapper, &[t])?;
        wrappers.push(wrapper);
    }
    let caret = match wrappers.as_slice() {
        // (…the selection in the text it wrapped, where the command leaves it there: `fontSize`, Chrome and Firefox)
        [..] if in_text && !targets.is_empty() => {
            let (first, last) = (targets[0], targets[targets.len() - 1]);
            let end = realm(scope, edit.cid).get(last).map_or(0, |n| n.data.len() as u32);
            Caret::Around(first, 0, last, end)
        }
        [only] => {
            let arena = realm(scope, edit.cid);
            let parent = arena.parent_of(*only)?;
            let at = arena.child_index(*only) as u32;
            Caret::Around(parent, at, parent, at + 1)
        }
        _ => Caret::Keep,
    };
    Some((!wrappers.is_empty(), caret, Vec::new()))
}
// …the element of `other` immediately around `text` — not the host — unwrapped where every text it holds that shows any
// is selected (`targets`); one that also formats unselected text is left (a slice-scoped unwrap is editing backlog).
fn unwrap_exclusive(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, text: NodeId, other: &str, targets: &std::collections::HashSet<NodeId>) -> Option<()> {
    let arena = realm(scope, edit.cid);
    let Some(conflict) = arena.parent_of(text).filter(|&p| p != edit.host && tag_is(arena, p, other)) else { return Some(()) };
    let mut stack = vec![conflict];
    while let Some(n) = stack.pop() {
        let d = arena.get(n)?;
        if d.kind == NodeKind::Text && !d.data.is_empty() && !targets.contains(&n) {
            return Some(());
        }
        stack.extend(d.children.iter());
    }
    let (parent, kids) = (arena.parent_of(conflict)?, arena.get(conflict)?.children.to_vec());
    edit.move_before(scope, parent, &kids, Some(conflict))?;
    edit.remove(scope, conflict)
}

// The justify commands' block — the block holding the selection, or, the host's inline content where it has none, a
// `<div>` wrapped around that, the caret at its start — answered for its `text-align`.
fn justify(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, start: (NodeId, u32)) -> Done {
    let arena = realm(scope, edit.cid);
    if let Some(block) = selection_block(arena, edit.host, start, true).filter(|&b| b != edit.host) {
        return Some((true, Caret::Keep, vec![block]));
    }
    let kids = arena.get(edit.host)?.children.to_vec();
    let div = edit.element(scope, edit.host, "div");
    edit.move_into(scope, div, &kids)?;
    edit.insert(scope, edit.host, &[div], None)?;
    Some((true, Caret::At(div, 0), vec![div]))
}

// indent: the block holding the selection wrapped in a `<blockquote>` — the host's content where it is the host.
fn indent(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, start: (NodeId, u32)) -> Done {
    let arena = realm(scope, edit.cid);
    let block = selection_block(arena, edit.host, start, true).filter(|&b| b != edit.host);
    let quote = edit.element(scope, edit.host, "blockquote");
    match block {
        Some(block) => {
            let parent = realm(scope, edit.cid).parent_of(block)?;
            edit.insert(scope, parent, &[quote], Some(block))?;
            edit.move_into(scope, quote, &[block])?;
        }
        None => {
            let kids = realm(scope, edit.cid).get(edit.host)?.children.to_vec();
            edit.move_into(scope, quote, &kids)?;
            edit.insert(scope, edit.host, &[quote], None)?;
        }
    }
    Some((true, Caret::Keep, Vec::new()))
}
// outdent: the nearest `<blockquote>` at or above the block holding the selection unwrapped — its children lifted out
// in its place — so an indent and an outdent give the tree back.
fn outdent(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, start: (NodeId, u32)) -> Done {
    let arena = realm(scope, edit.cid);
    let quote = selection_block(arena, edit.host, start, true).and_then(|b| crate::editing::blockquote_of(arena, edit.host, b));
    if let Some(quote) = quote {
        let (parent, kids) = (arena.parent_of(quote)?, arena.get(quote)?.children.to_vec());
        edit.move_before(scope, parent, &kids, Some(quote))?;
        edit.remove(scope, quote)?;
    }
    Some((true, Caret::Keep, Vec::new()))
}

// unlink: every `<a>` the selection touches — those in the range, and those it starts in, short of the host — unwrapped,
// its children lifted out in its place.
fn unlink(scope: &mut v8::PinScope<'_, '_>, edit: &mut Edit<'_, '_>, (start, end): ((NodeId, u32), (NodeId, u32))) -> Done {
    let arena = realm(scope, edit.cid);
    let common = crate::ranges::common_ancestor(arena, start.0, end.0);
    let root = if arena.is_element(common) { common } else { arena.parent_of(common).unwrap_or(common) };
    let intersects = |n: NodeId| {
        let Some(parent) = arena.parent_of(n) else { return true };
        let at = arena.child_index(n) as u32;
        crate::ranges::compare_points(arena, start, (parent, at + 1)) == Some(std::cmp::Ordering::Less)
            && crate::ranges::compare_points(arena, end, (parent, at)) == Some(std::cmp::Ordering::Greater)
    };
    let mut anchors = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        let Some(d) = arena.get(n) else { continue };
        if tag_is(arena, n, "a") && intersects(n) {
            anchors.push(n);
        }
        stack.extend(d.children.iter().rev());
    }
    let mut at = Some(start.0);
    while let Some(n) = at.filter(|&n| n != edit.host) {
        if tag_is(arena, n, "a") && !anchors.contains(&n) {
            anchors.push(n);
        }
        at = arena.parent_of(n);
    }
    for a in anchors {
        let arena = realm(scope, edit.cid);
        let (Some(parent), Some(kids)) = (arena.parent_of(a), arena.get(a).map(|n| n.children.to_vec())) else { continue };
        edit.move_before(scope, parent, &kids, Some(a))?;
        edit.remove(scope, a)?;
    }
    Some((true, Caret::Keep, Vec::new()))
}

// insertHorizontalRule: the selection's contents deleted, an `<hr>` where that left the range — inside a text there, the
// text split at it — and the caret after it.
fn horizontal_rule<'s>(scope: &mut v8::PinScope<'s, '_>, edit: &mut Edit<'s, '_>, (start, end): ((NodeId, u32), (NodeId, u32))) -> Done {
    let arena = realm(scope, edit.cid);
    let place = if start != end {
        // (…where DOM "delete the contents" leaves the range: after the start's highest ancestor the end is not in)
        let mut reference = None;
        if !crate::editing::within(arena, start.0, end.0) {
            let mut at = start.0;
            while let Some(p) = arena.parent_of(at).filter(|&p| !crate::editing::within(arena, p, end.0)) {
                at = p;
            }
            reference = Some(at);
        }
        let (made, _) = crate::range_contents::delete(scope, edit.cid, edit.caller, edit.steps, start.0, start.1, end.0, end.1)?;
        edit.changes.extend(made);
        match reference {
            Some(r) => {
                let arena = realm(scope, edit.cid);
                (arena.parent_of(r)?, arena.child_index(r) as u32 + 1)
            }
            None => start,
        }
    } else {
        start
    };
    let (parent, before) = edit.split_at(scope, place)?;
    let rule = edit.element(scope, parent, "hr");
    edit.insert(scope, parent, &[rule], before)?;
    let at = realm(scope, edit.cid).child_index(rule) as u32 + 1;
    Some((true, Caret::At(parent, at), Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::NodeData;
    use crate::text_selection::{Direction, TYPE_AT_SELECTION, TYPED_VALUE};
    use web_atoms::ns;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn a_plan_says_what_goes_round_the_edit() {
        // (…a script's edit fires `input` alone, a user's cut and paste a cancelable beforeinput too)
        let plan = |step, action, asked| plan_flags(step, action, asked, false, false);
        assert_eq!(plan(STEP_CONTROL, Action::Text, ASKED_BY_SCRIPT), 0);
        assert_eq!(plan(STEP_HOST, Action::Cut, SCRIPT_AFTER_EVENT), PLAN_WRITE_SELECTION);
        assert_eq!(plan(STEP_HOST, Action::Cut, GESTURE_AFTER_EVENT), PLAN_WRITE_SELECTION | PLAN_BEFORE_INPUT | PLAN_TARGET_RANGES);
        assert_eq!(plan(STEP_CONTROL, Action::Paste, GESTURE_AFTER_EVENT), PLAN_BEFORE_INPUT);
        assert_eq!(plan(STEP_HOST, Action::Paste, GESTURE_AFTER_EVENT), PLAN_BEFORE_INPUT | PLAN_PASTE_TRANSFER | PLAN_TARGET_RANGES);
        // (…the edit its beforeinput left, nothing written twice)
        assert_eq!(plan(STEP_HOST, Action::Cut, GESTURE_EDIT), 0);
        assert_eq!(plan(STEP_HOST, Action::Paste, SCRIPT_AFTER_EVENT), PLAN_PASTE_TRANSFER);
        assert_eq!(plan(STEP_CONTROL, Action::Html, ASKED_BY_SCRIPT), PLAN_MARKUP_TEXT);
        assert_eq!(plan(STEP_HOST, Action::Html, ASKED_BY_SCRIPT), PLAN_MARKUP_FRAGMENT);
        // (…markup a `plaintext-only` host takes as text; a paste's fragment only where the clipboard holds markup, and a
        // host that takes it)
        assert_eq!(plan_flags(STEP_HOST, Action::Html, ASKED_BY_SCRIPT, true, false), PLAN_MARKUP_TEXT);
        assert_eq!(plan_flags(STEP_HOST, Action::Paste, SCRIPT_AFTER_EVENT, false, true), PLAN_PASTE_TRANSFER | PLAN_PASTED_FRAGMENT);
        assert_eq!(plan_flags(STEP_HOST, Action::Paste, SCRIPT_AFTER_EVENT, true, true), PLAN_PASTE_TRANSFER);
        assert_eq!(plan_flags(STEP_CONTROL, Action::Paste, SCRIPT_AFTER_EVENT, false, true), 0);
    }

    fn control(arena: &mut RealmArena, tag: &str, value: &str) -> NodeId {
        let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
        n.local_name = tag.into();
        n.ns = ns!(html);
        let id = arena.create(n, None);
        arena.write_live_value(id, Some(u(value).into_boxed_slice()));
        id
    }

    #[test]
    fn a_control_edit_says_whether_input_fires() {
        let mut arena = RealmArena::default();
        let arena = &mut arena;
        let ta = control(arena, "textarea", "hello");
        let at = TYPE_AT_SELECTION;
        arena.set_text_selection(ta, 1, 1, Direction::None);
        // (…text: what went in, nothing at a caret firing none)
        let e = control_command(arena, ta, Action::Text, "insertText", &u("x"), at);
        assert_eq!((e.fire, e.data, e.changed & TYPED_VALUE != 0), (true, Some(u("x")), true));
        let e = control_command(arena, ta, Action::Text, "insertText", &[], at);
        assert_eq!((e.fire, e.data), (false, Some(Vec::new())));
        // (…and nothing over a selection firing all the same)
        arena.set_text_selection(ta, 0, 2, Direction::None);
        let e = control_command(arena, ta, Action::Text, "insertText", &[], at);
        assert_eq!((e.fire, e.data), (true, Some(Vec::new())));
        // (…a cut no data, a paste what went in; markup's text as a textarea takes it)
        arena.set_text_selection(ta, 0, 1, Direction::None);
        let e = control_command(arena, ta, Action::Cut, "deleteByCut", &[], at);
        assert_eq!((e.fire, e.data), (true, None));
        let e = control_command(arena, ta, Action::Paste, "insertFromPaste", &u("p"), at);
        assert_eq!((e.fire, e.data), (true, Some(u("p"))));
        let e = control_command(arena, ta, Action::Paste, "insertFromPaste", &[], at);
        assert_eq!((e.fire, e.data), (true, None));
        let e = control_command(arena, ta, Action::Html, "", &u("m"), at);
        assert_eq!((e.fire, e.data, e.input_type), (true, None, ""));
        // (…a line break: `data` none, into a textarea)
        let e = control_command(arena, ta, Action::LineBreak, "insertLineBreak", &[], at);
        assert_eq!((e.fire, e.data), (true, None));
        let line = control(arena, "input", "ab");
        let e = control_command(arena, line, Action::LineBreak, "insertLineBreak", &[], at);
        assert_eq!((e.fire, e.changed), (false, 0));
        // (…markup's text as an input takes it: `insertText`, none for nothing at a caret)
        let e = control_command(arena, line, Action::Html, "", &[], at);
        assert_eq!((e.fire, e.input_type), (false, "insertText"));
        let e = control_command(arena, line, Action::Html, "", &u("q"), at);
        assert_eq!((e.fire, e.data, e.input_type), (true, Some(u("q")), "insertText"));
        // (…a deletion fires only where the value changed)
        arena.set_text_selection(line, 0, 0, Direction::None);
        let e = control_command(arena, line, Action::Delete, "deleteContentBackward", &[], at);
        assert_eq!((e.fire, e.data), (false, None));
    }

    #[test]
    fn markup_is_text_as_it_shows() {
        let mut arena = RealmArena::default();
        let arena = &mut arena;
        let element = |arena: &mut RealmArena, parent, tag: &str| {
            let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
            n.local_name = tag.into();
            n.ns = ns!(html);
            arena.create(n, Some(parent))
        };
        let text = |arena: &mut RealmArena, parent, data: &str| arena.create(NodeData::of_kind(NodeKind::Text, u(data)), Some(parent));
        let fragment = arena.create(NodeData::of_kind(NodeKind::Fragment, Vec::new()), None);
        let script = element(arena, fragment, "script");
        text(arena, script, "sc");
        text(arena, fragment, "plain  \n text");
        let a = element(arena, fragment, "div");
        text(arena, a, "abc");
        element(arena, a, "br");
        text(arena, a, "def");
        let b = element(arena, fragment, "div");
        text(arena, b, " ghi ");
        let pre = element(arena, fragment, "pre");
        text(arena, pre, "a  b\nc");
        let noscript = element(arena, fragment, "noscript");
        text(arena, noscript, "no");
        assert_eq!(String::from_utf16_lossy(&markup_plain_text(arena, fragment)), "plain text\nabc\ndef\nghi\na  b\nc");
    }

    #[test]
    fn a_paste_takes_what_runs_out() {
        let mut arena = RealmArena::default();
        let arena = &mut arena;
        let fragment = arena.create(NodeData::of_kind(NodeKind::Fragment, Vec::new()), None);
        let element = |arena: &mut RealmArena, parent, tag: &str, attributes: &[(&str, &str)]| {
            let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
            n.local_name = tag.into();
            n.ns = ns!(html);
            n.attributes = attributes.iter().map(|&(name, value)| (name.to_owned(), value.to_owned())).collect();
            arena.create(n, Some(parent))
        };
        let script = element(arena, fragment, "script", &[]);
        let link = element(arena, fragment, "a", &[("href", "  java\tscript:alert(1)"), ("onclick", "x"), ("title", "keep"), ("on", "keep")]);
        let safe = element(arena, link, "b", &[]);
        let comment = arena.create(NodeData::of_kind(NodeKind::Comment, Vec::new()), Some(safe));
        let (nodes, attributes) = paste_removals(arena, fragment);
        assert_eq!(nodes.len(), 2);
        assert!(nodes.contains(&script) && nodes.contains(&comment));
        let mut names: Vec<&str> = attributes.iter().map(|(_, n)| n.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, vec!["href", "onclick"]);
        assert!(!runs_script("https://x/"));
        assert!(runs_script("JAVASCRIPT:1"));
    }

    #[test]
    fn a_password_gives_a_clipboard_nothing() {
        let mut arena = RealmArena::default();
        let arena = &mut arena;
        let plain = control(arena, "input", "secret");
        arena.set_text_selection(plain, 0, 3, Direction::None);
        assert_eq!(arena.selected_text(plain).as_deref(), Some("sec"));
        arena.set_text_selection(plain, 2, 2, Direction::None);
        assert_eq!(arena.selected_text(plain), None);
    }
}
