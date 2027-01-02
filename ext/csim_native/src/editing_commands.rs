// `document.execCommand`'s editing commands: which there are, what each acts on, and how one is carried out
// (`commandGesture`) — the clipboard's actions too, whichever of a script and the user asks: what is decided here, and
// what the bindings walk, firing the events it names — page code runs between them, so each part of the plan is asked after
// the last's has. The edit of an editing host itself (`editCommand`) is, of the formatting commands, the execCommand
// draft's (editing_style.rs, editing_blocks.rs), of the ones that type and delete the engine's own (editing_insert.rs,
// editing_delete.rs); the bindings finish the changes it made, put the selection where it says, and fire `input`.

use crate::deep_stack::on_deep_stack;
use crate::dom::{realm, NodeId, NodeKind, RealmArena};
use crate::edit_history::Part;
use crate::editing_draft::Draft;
use crate::editing_insert::Edit;
use crate::editing_terms::{Point, Range, Style, FONT_SIZES};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "editCommand", edit_command);
    crate::dom::register(scope, ns, "commandSupport", command_support_op);
    crate::dom::register(scope, ns, "commandTarget", command_target_op);
    crate::dom::register(scope, ns, "commandGesture", command_gesture_op);
    crate::dom::register(scope, ns, "commandNext", command_next_op);
    crate::dom::register(scope, ns, "commandAbort", command_abort_op);
    crate::dom::register(scope, ns, "selectAllTarget", select_all_target_op);
    crate::dom::register(scope, ns, "selectAllWhat", select_all_what_op);
    crate::dom::register(scope, ns, "clipboardMarkup", clipboard_markup_op);
    crate::dom::register(scope, ns, "editInsertFragment", edit_insert_fragment);
    crate::dom::register(scope, ns, "pasteRemovals", paste_removals_op);
}

// What carrying a command out comes to, beyond `inputType`'s `input`: an edit of the draft's; text inserted (the
// selection deleted, for none); the selection's deletion, backward or forward; a line break, a paragraph; the clipboard's
// cut, copy and paste; markup — in a text control, its text; in an editing host, the edit; everything selected; a setting
// of the document's, whatever is selected.
#[derive(Clone, Copy, PartialEq)]
enum Action {
    Edit(Format),
    Text,
    Delete,
    ForwardDelete,
    LineBreak,
    Paragraph,
    Cut,
    Copy,
    Paste,
    // (…a user's drag of a selection: `DRAG_COMMANDS`)
    DragOut,
    Drop,
    Html,
    SelectAll,
    // (…a step of the history undone; done again)
    History { redo: bool },
    Setting(Setting),
}
// …an edit: a style toggled, or set to the command's value; the selection's blocks aligned, made a list, indented; ….
#[derive(Clone, Copy, PartialEq)]
enum Format {
    Toggle(Style),
    Set(Style),
    RemoveFormat,
    Link,
    Unlink,
    Align(&'static str),
    List(&'static str),
    Indent,
    Outdent,
    Block,
    Rule,
    Image,
}
#[derive(Clone, Copy, PartialEq)]
enum Setting {
    StyleWithCss,
    // (…its old name, which says the opposite)
    UseCss,
    Separator,
}

// The commands `execCommand` carries out, by name (matched ASCII case-insensitively), each with whether it is one a
// focused text control takes as well as an editing host (Chrome's `queryCommandEnabled` with a selection in one), and
// the `inputType` of the `input` event it fires (Input Events §5.1, as Chrome names each; '' for none: `unlink`'s
// `input` carries none, `copy` fires no `input`), and what the bindings do for it (`Action`). (…`paste` among them, which a
// script is allowed only with the permission granted: `clipboard_allowed`.)
const COMMANDS: [(&str, bool, &str, Action); 40] = [
    ("bold", false, "formatBold", Action::Edit(Format::Toggle(Style::Bold))),
    ("italic", false, "formatItalic", Action::Edit(Format::Toggle(Style::Italic))),
    ("underline", false, "formatUnderline", Action::Edit(Format::Toggle(Style::Underline))),
    ("strikethrough", false, "formatStrikeThrough", Action::Edit(Format::Toggle(Style::Strike))),
    ("superscript", false, "formatSuperscript", Action::Edit(Format::Toggle(Style::Super))),
    ("subscript", false, "formatSubscript", Action::Edit(Format::Toggle(Style::Sub))),
    ("forecolor", false, "formatFontColor", Action::Edit(Format::Set(Style::Color))),
    ("backcolor", false, "formatBackColor", Action::Edit(Format::Set(Style::Background))),
    ("hilitecolor", false, "formatBackColor", Action::Edit(Format::Set(Style::Background))),
    ("fontname", false, "formatFontName", Action::Edit(Format::Set(Style::Font))),
    ("fontsize", false, "", Action::Edit(Format::Set(Style::Size))),
    ("justifycenter", false, "formatJustifyCenter", Action::Edit(Format::Align("center"))),
    ("justifyfull", false, "formatJustifyFull", Action::Edit(Format::Align("justify"))),
    ("justifyright", false, "formatJustifyRight", Action::Edit(Format::Align("right"))),
    ("justifyleft", false, "formatJustifyLeft", Action::Edit(Format::Align("left"))),
    ("removeformat", false, "formatRemove", Action::Edit(Format::RemoveFormat)),
    ("formatblock", false, "", Action::Edit(Format::Block)),
    ("indent", false, "formatIndent", Action::Edit(Format::Indent)),
    ("outdent", false, "formatOutdent", Action::Edit(Format::Outdent)),
    ("createlink", false, "insertLink", Action::Edit(Format::Link)),
    ("unlink", false, "", Action::Edit(Format::Unlink)),
    ("inserthorizontalrule", false, "insertHorizontalRule", Action::Edit(Format::Rule)),
    ("insertimage", false, "", Action::Edit(Format::Image)),
    ("insertorderedlist", false, "insertOrderedList", Action::Edit(Format::List("ol"))),
    ("insertunorderedlist", false, "insertUnorderedList", Action::Edit(Format::List("ul"))),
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
    ("undo", true, "historyUndo", Action::History { redo: false }),
    ("redo", true, "historyRedo", Action::History { redo: true }),
    ("stylewithcss", false, "", Action::Setting(Setting::StyleWithCss)),
    ("usecss", false, "", Action::Setting(Setting::UseCss)),
    ("defaultparagraphseparator", false, "", Action::Setting(Setting::Separator)),
];
// …and the two a user's drag of a selection asks, which no script can: what was dragged deleted from where it was, and what the
// drag holds inserted where it is dropped (drag_and_drop.rs `drop_place`).
const DRAG_COMMANDS: [(&str, bool, &str, Action); 2] = [("deletebydrag", true, "deleteByDrag", Action::DragOut), ("insertfromdrop", true, "insertFromDrop", Action::Drop)];
fn command(name: &str) -> Option<&'static (&'static str, bool, &'static str, Action)> {
    COMMANDS.iter().chain(&DRAG_COMMANDS).find(|(c, _, _, _)| c.eq_ignore_ascii_case(name))
}
fn scripted(name: &str) -> bool {
    !DRAG_COMMANDS.iter().any(|(c, _, _, _)| c.eq_ignore_ascii_case(name))
}
// What `queryCommandSupported` / `queryCommandEnabled` answer of `command`: None for one not carried out — 1 where a
// text control's selection takes it as well as an editing host's, 0 where only an editing host's.
pub(crate) fn command_support(name: &str) -> Option<u32> {
    command(name).filter(|_| scripted(name)).map(|&(_, text, _, _)| u32::from(text))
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
// for no range at all, and for `cut` with one that selects nothing (Chrome has `unlink` so too, the Editing draft and
// Firefox not); nor is a script's of a selection with an end in a non-editable island of the host (the draft: both its ends
// are "either editable or an editing host"; Firefox, and Chrome of one its anchor is in), where a user's keys edit up to the
// island (Chrome). `selectAll` selects in any focused text control, a readonly or disabled one's too (Chrome), with no range
// in the host that has the focus (Chrome, Firefox), and in no host the document's body — its document element where it has
// none, and none at all (`TARGET_HOST` with no node: the selection emptied) where it has no document element either (the
// Editing draft's selectAll; Chrome). A command that sets how the others work (`Action::Setting`) is enabled whatever has
// the focus, and acts on nothing (the Editing draft's "always enabled"; Chrome, and Firefox in a page that has an editing
// host).
const TARGET_NONE: u32 = 0;
const TARGET_CONTROL: u32 = 1;
const TARGET_HOST: u32 = 2;
fn command_target(scope: &mut v8::PinScope<'_, '_>, cid: i32, name: &str, active: Option<NodeId>, selection: v8::Local<'_, v8::Value>, script: bool) -> (u32, Option<NodeId>) {
    let Some(&(_, text, _, action)) = command(name) else { return (TARGET_NONE, None) };
    let support = u32::from(text);
    let select_all = name.eq_ignore_ascii_case("selectall");
    let cut = matches!(action, Action::Cut | Action::DragOut);
    let history = ["undo", "redo"].iter().position(|c| name.eq_ignore_ascii_case(c)).map(|k| k == 1);
    let arena = realm(scope, cid);
    if matches!(action, Action::Setting(_)) {
        return (TARGET_HOST, None);
    }
    if let Some(control) = typed_control(arena, active) {
        let n = arena.get(control).expect("filtered above");
        let refused = support != 1 || (!select_all && (n.is_read_only() || arena.is_actually_disabled(control)));
        let nothing_cut = cut && arena.selected_text(control).is_none();
        let nothing_done = history.is_some_and(|redo| !arena.histories.of_control(control, redo));
        return if refused || nothing_cut || nothing_done { (TARGET_NONE, None) } else { (TARGET_CONTROL, Some(control)) };
    }
    if let Some(redo) = history {
        let Some(doc) = crate::selection::document_of(scope, selection) else { return (TARGET_NONE, None) };
        let arena = realm(scope, cid);
        let host = arena.histories.of_document(doc, redo).filter(|&host| arena.is_editable(host)).and_then(|host| arena.editing_root(host));
        return host.map_or((TARGET_NONE, None), |host| (TARGET_HOST, Some(host)));
    }
    let page = |scope: &mut v8::PinScope<'_, '_>| -> (u32, Option<NodeId>) {
        if !select_all {
            return (TARGET_NONE, None);
        }
        let Some(doc) = crate::selection::document_of(scope, selection) else { return (TARGET_NONE, None) };
        let arena = realm(scope, cid);
        (TARGET_HOST, arena.relative(doc, crate::dom::RELATIVE_BODY).or_else(|| arena.get(doc)?.children.iter().copied().find(|&c| arena.is_element(c))))
    };
    let Some((anchor, collapsed)) = crate::selection::document_anchor(scope, cid, selection) else {
        let host = active.filter(|_| select_all).and_then(|a| realm(scope, cid).editing_root(a));
        return if host.is_some() { (TARGET_HOST, host) } else { page(scope) };
    };
    if cut && collapsed {
        return (TARGET_NONE, None);
    }
    let ends = crate::selection::document_ends(scope, cid, selection).filter(|_| script && !select_all && !cut);
    // (…the arena again: reading the selection needed the scope it was borrowed from)
    let arena = realm(scope, cid);
    let Some(host) = arena.editing_root(anchor) else { return page(scope) };
    let island = |&n: &NodeId| arena.is_inclusive_ancestor(host, n) && arena.editing_root(n) != Some(host);
    if ends.is_some_and(|ends| ends.iter().any(island)) {
        return (TARGET_NONE, None);
    }
    if support != 1 && arena.get(host).is_some_and(plaintext_only) { (TARGET_NONE, None) } else { (TARGET_HOST, Some(host)) }
}
pub(crate) fn plaintext_only(n: &crate::dom::NodeData) -> bool {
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
    let cid = crate::dom::realm_id(scope);
    let partition = args.get(3).integer_value(scope).unwrap_or(0) as u64;
    let allowed = scripted(&name) && command(&name).is_some_and(|&(_, _, _, action)| clipboard_allowed(scope, cid, action, partition));
    let (kind, node) = if allowed { command_target(scope, cid, &name, active, args.get(2), true) } else { (TARGET_NONE, None) };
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
    let user_edit = asked == GESTURE_AFTER_EVENT && matches!(action, Action::Cut | Action::Paste | Action::DragOut | Action::Drop | Action::Edit(_) | Action::History { .. });
    let html = action == Action::Html;
    (if action == Action::Cut && asked != GESTURE_EDIT { PLAN_WRITE_SELECTION } else { 0 })
        | (if user_edit && step == STEP_HOST && !matches!(action, Action::History { .. }) { PLAN_TARGET_RANGES } else { 0 })
        | (if user_edit { PLAN_BEFORE_INPUT } else { 0 })
        | (if step == STEP_HOST && matches!(action, Action::Paste | Action::Drop) { PLAN_PASTE_TRANSFER } else { 0 })
        | (if html && (step == STEP_CONTROL || (step == STEP_HOST && plaintext)) { PLAN_MARKUP_TEXT } else { 0 })
        | (if html && step == STEP_HOST && !plaintext { PLAN_MARKUP_FRAGMENT } else { 0 })
        | (if pasted_markup && step == STEP_HOST && matches!(action, Action::Paste | Action::Drop) && !plaintext { PLAN_PASTED_FRAGMENT } else { 0 })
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
    match command_target(scope, cid, name, active, selection, asked == ASKED_BY_SCRIPT) {
        (TARGET_NONE, _) => (STEP_NONE, None),
        (_, node) if action == Action::SelectAll => (STEP_SELECT_ALL, node),
        (TARGET_HOST, host) => (STEP_HOST, host),
        (TARGET_CONTROL, Some(control)) => {
            let arena = realm(scope, cid);
            let n = arena.get(control).expect("a target is a node");
            let takes = match action {
                Action::Text | Action::Delete | Action::ForwardDelete | Action::LineBreak | Action::Paragraph => true,
                Action::Cut | Action::DragOut | Action::Drop | Action::History { .. } => true,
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
    // Of a drag's command: the editor it is for, and what the drag holds, its markup and its text.
    drag: Option<(NodeId, [Vec<u16>; 2])>,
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
    // …the document's last step undone, or its last undone one done again (`editHistory`), in the host.
    HostHistory(NodeId, bool),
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
    // (…a listener having moved the focus or the selection out of the editor of a drag's command, nothing is left it to do there)
    let step = if cmd.drag.as_ref().is_some_and(|&(editor, _)| node != Some(editor)) { STEP_NONE } else { step };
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
            // takes it (an image's, `pasted_image`, where it holds that alone), else its text — and a drop, that the drag does.
            let pasting = (action == Action::Paste && asked != ASKED_BY_SCRIPT) || action == Action::Drop;
            let [mut markup, text] = match &cmd.drag {
                Some((_, held)) => held.clone(),
                None if pasting => ["text/html", "text/plain"].map(|ty| crate::system_clipboard::text_of(cmd.partition, ty)),
                None => Default::default(),
            };
            if step != STEP_HOST || plaintext {
                markup.clear();
            } else if markup.is_empty() && action == Action::Paste && pasting {
                markup = crate::system_clipboard::pasted_image(cmd.partition).map_or_else(Vec::new, |m| m.encode_utf16().collect());
            }
            let flags = plan_flags(step, action, asked, plaintext, !markup.is_empty());
            let pasted = if !markup.is_empty() {
                Some(markup)
            } else {
                Some(text).filter(|t| pasting && !t.is_empty())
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
        // (…a script's cut at a caret where there is text to edit, done all the same: Chrome, Firefox, which takes none of a
        // password's)
        _ => {
            let arena = realm(scope, cmd.cid);
            let password = typed_control(arena, now.active).and_then(|c| arena.get(c)).is_some_and(|n| arena.is_password(n));
            let empty = action == Action::Cut && asked == SCRIPT_AFTER_EVENT && !password;
            cmd.answer = Some(empty && command_target(scope, cmd.cid, "delete", now.active, now.selection, true).0 != TARGET_NONE);
        }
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
        cmd.steps.push_back(match cmd.action {
            Action::History { redo } => CommandStep::HostHistory(node, redo),
            _ => CommandStep::HostEdit(node, text, transfer),
        });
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
    let cid = crate::dom::realm_id(scope);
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
    let cid = crate::dom::realm_id(scope);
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
// inputType, flags]`; `[MARKUP_TEXT, markup]`; `[HOST_HISTORY, host, redo, inputType]`.
const CLIPBOARD_EVENT: u32 = 0;
const WRITE_SELECTION: u32 = 1;
const SELECT_ALL: u32 = 2;
const BEFORE_INPUT: u32 = 3;
const EDITED: u32 = 4;
const HOST_EDIT: u32 = 5;
const HOST_FRAGMENT: u32 = 6;
const MARKUP_TEXT: u32 = 7;
const HOST_HISTORY: u32 = 8;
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
        CommandStep::HostHistory(host, redo) => vec![
            int(scope, HOST_HISTORY),
            crate::dom::node_value(scope, Some(host)),
            v8::Boolean::new(scope, redo).into(),
            str_value(scope, cmd.input_type),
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
// A setting's command: what the document's commands go by from then on ("If value is an ASCII case-insensitive match for the
// string "false", set the CSS styling flag to false. Otherwise, set the CSS styling flag to true." — `useCSS` the other way
// round) — whether there is such a value.
fn set(settings: &mut crate::editing_terms::Settings, setting: Setting, value: &str) -> bool {
    match setting {
        Setting::StyleWithCss => settings.css = !value.eq_ignore_ascii_case("false"),
        Setting::UseCss => settings.css = value.eq_ignore_ascii_case("false"),
        Setting::Separator => {
            let Some(name) = ["div", "p"].into_iter().find(|name| value.eq_ignore_ascii_case(name)) else { return false };
            settings.paragraphs = name == "p";
        }
    }
    true
}
// __dom.commandGesture(docNid, command, value, who, partition, activeNid | -1, selection | null, hasView, editor, store) -> the first
// step of `command` carried out in the document — by a script (`BY_SCRIPT`) or by the user's keys — its focused
// element, its selection's state and whether it has a browsing context given — a drag's command with `editor`, the one it is
// for, and `store`, the drag's data (`DRAG_COMMANDS`); or what it answers: false for no such
// command, for one with nothing to act on, and for a script's — or a formatting key's — while one of the document's is
// running (Chrome and Firefox answer false to an `execCommand` a running one's event listeners ask).
fn command_gesture_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(false);
    let name = args.get(1).to_rust_string_lossy(scope);
    let Some(&(canonical, _, input_type, action)) = command(&name) else { return };
    let by_script = args.get(3).uint32_value(scope) == Some(BY_SCRIPT);
    if by_script && !scripted(canonical) {
        return;
    }
    let clipboard = matches!(action, Action::Cut | Action::Copy | Action::Paste);
    let dragged = !scripted(canonical);
    if action != Action::Drop {
        crate::dom::dom(scope).arena.histories.end_drag();
    }
    if let Action::Setting(setting) = action {
        let value = args.get(2).to_rust_string_lossy(scope);
        let doc = crate::dom::nid_arg(scope, &args, 0);
        return rv.set_bool(doc.is_some_and(|doc| set(crate::dom::dom(scope).arena.document_states.editing_entry(doc), setting, &value)));
    }
    let guarded = crate::dom::nid_arg(scope, &args, 0).filter(|_| by_script || !(clipboard || dragged));
    if guarded.is_some_and(|doc| !crate::dom::dom(scope).arena.document_states.command_begin(doc)) {
        return;
    }
    let value = args.get(2);
    let held = |scope: &mut v8::PinScope<'_, '_>, format: &str| crate::drag_data_store::held_text(scope, args.get(9), format);
    let drag = crate::dom::nid_arg(scope, &args, 8).filter(|_| dragged).map(|editor| (editor, [held(scope, "text/html"), held(scope, "text/plain")]));
    let mut cmd = Command {
        cid: crate::dom::realm_id(scope),
        guarded,
        name: canonical,
        action,
        input_type,
        value: if value.is_null_or_undefined() { Vec::new() } else { crate::dom::utf16_arg(scope, value) },
        asked: if by_script { ASKED_BY_SCRIPT } else { GESTURE_AFTER_EVENT },
        partition: args.get(4).integer_value(scope).unwrap_or(0) as u64,
        drag,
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
                    on_deep_stack(|| self.walk(arena, c, pre));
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
    let cid = crate::dom::realm_id(scope);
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
    let doc = crate::dom::nid_arg(scope, &args, 3);
    let arena = realm(scope, cid);
    let base = doc.and_then(|doc| ada_url::Url::parse(arena.document_base_url(doc).as_str(), None).ok());
    let scripting = doc.is_some_and(|doc| arena.scripting_enabled(doc));
    let out = crate::serialize::html_in(arena, fragment, &holders, scripting, base);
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
            let (changed, typed) = arena.type_text(id, &[0x0A], at, Part::Command);
            arena.mark_change(id, true);
            edited.changed = changed;
            edited.fire = !typed.is_empty();
        }
        Action::Cut | Action::DragOut => {
            edited.changed = arena.type_text(id, &[], at, if action == Action::Cut { Part::Command } else { Part::DragOut }).0;
            arena.mark_change(id, true);
            edited.fire = true;
        }
        Action::History { redo } => {
            if let Some(changed) = arena.step_control(id, redo) {
                arena.mark_change(id, true);
                edited.changed = changed;
                edited.fire = true;
            }
        }
        _ => {
            // (…a line break a single-line control takes a space, a user's paste's as a script's: Chrome, Firefox)
            let lines = if textarea { std::borrow::Cow::Borrowed(value) } else { crate::text_selection::single_line_text(value) };
            let (changed, typed) = arena.type_text(id, &lines, at, if action == Action::Drop { Part::Drop } else { Part::Command });
            arena.mark_change(id, true);
            edited.changed = changed;
            match action {
                Action::Paste | Action::Drop => edited.fire = true,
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
// Whether a styling command's value is one of its property — one that is not styles nothing — and the `input` event's
// `data`: a colour as the value's CSS serialization — a legacy-syntax one's (a name, a hex, rgb()), lowercased where it is
// a bare word, `currentcolor` and the CSS-wide keywords so; the string itself where it does not parse — Chrome's report; a
// font name as given.
fn command_style(scope: &mut v8::PinScope<'_, '_>, cid: i32, property: &str, value: &str) -> (bool, String) {
    let key = crate::cssom_decl::Key::new("", crate::cssom_decl::Kind::Style, false, "about:blank");
    let valid = crate::cssom_decl::set(&key, None, property, value, false).is_some();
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
    (valid, data)
}

// Where the selection goes after a command: left where it is, collapsed at a place, around a node; or collapsed at a
// place after an edit that moved its range already, so the change is one to announce however the collapse finds it; or
// selected backwards, from the second of two places to the first.
pub(crate) enum Caret {
    Keep,
    At(NodeId, u32),
    Around(NodeId, u32, NodeId, u32),
    Moved(NodeId, u32),
    Backward(NodeId, u32, NodeId, u32),
}
impl Caret {
    // The selection from `anchor` to `focus` in the document `doc` — left where it is where one is in no tree of the
    // document's, or past its node's end now (Chrome, Firefox).
    pub(crate) fn selecting(arena: &RealmArena, doc: NodeId, anchor: Point, focus: Point) -> Caret {
        let there = |(node, offset): Point| arena.shadow_including_root(node) == doc && offset <= crate::range_contents::node_length(arena, node);
        if !there(anchor) || !there(focus) {
            return Caret::Keep;
        }
        match crate::ranges::compare_points(arena, anchor, focus) {
            Some(std::cmp::Ordering::Equal) => Caret::Moved(anchor.0, anchor.1),
            Some(std::cmp::Ordering::Greater) => Caret::Backward(focus.0, focus.1, anchor.0, anchor.1),
            Some(std::cmp::Ordering::Less) => Caret::Around(anchor.0, anchor.1, focus.0, focus.1),
            None => Caret::Keep,
        }
    }
    // …the selection it says, its anchor first: none for one left where it is.
    fn range(&self) -> Option<Range> {
        match *self {
            Caret::Keep => None,
            Caret::At(node, offset) | Caret::Moved(node, offset) => Some(((node, offset), (node, offset))),
            Caret::Around(a, ao, b, bo) => Some(((a, ao), (b, bo))),
            Caret::Backward(a, ao, b, bo) => Some(((b, bo), (a, ao))),
        }
    }
}
// …by the code `editCommand` answers it with.
const CARET_KEEP: i32 = 0;
const CARET_AT: i32 = 1;
const CARET_AROUND: i32 = 2;
const CARET_MOVED: i32 = 3;
const CARET_BACKWARD: i32 = 4;

// __dom.editCommand(hostNid, anchorNid, anchorOffset, focusNid, focusOffset, command, value, documentNid, steps) -> [fire,
// data, caret, place…, written, (element, change)…, copies, changes…], or undefined for a command it does not know or a
// selection out of the host: the edit of `command` (`value` its argument) in the editing host `host` over the selection —
// whether the bindings fire `input` for it, with what `data`; where the selection goes (`Caret`: 0 left, 1 collapsed: node,
// offset, 2 around: node, offset, node, offset, 3 collapsed, a change to announce: node, offset, 4 around, backwards); the attributes it wrote,
// each with its element (attributes.rs `changed_value`); then, as `editInsert` answers them, the elements it copied and the
// changes of children it made.
//
// The commands of the plain text kinds — text, markup's text, a deletion, a break, a cut and a paste — say whether anything went in or
// came out, and answer the same for a selection nowhere they can edit: `input` is fired where it did and none where it
// did not, true all the same (Chrome): text the selection's deletion for none, a cut's and a paste's `input` only where
// it deleted or inserted (Chrome, Firefox). Every other is the edit of the selection's range, in the editing host it is in.
fn edit_command(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(host), Some(selected)) = (crate::dom::nid_arg(scope, &args, 0), selection_arg(scope, &args)) else { return };
    let Some(&(_, _, _, action)) = command(&args.get(5).to_rust_string_lossy(scope)) else { return };
    let value = crate::dom::utf16_arg(scope, args.get(6));
    let part = match action {
        Action::Html if value.is_empty() => Part::MarkupDeletion,
        Action::DragOut => Part::DragOut,
        Action::Drop => Part::Drop,
        _ => Part::Command,
    };
    crate::edit_history::recorded(scope, selected, part, |scope| edit_of_command(scope, &args, &mut rv, host, selected, action, value));
}
// …the selection it is over, its anchor first.
fn selection_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> Option<Range> {
    let (anchor, focus) = (crate::dom::nid_arg(scope, args, 1)?, crate::dom::nid_arg(scope, args, 3)?);
    let (ao, fo) = (args.get(2).uint32_value(scope).unwrap_or(0), args.get(4).uint32_value(scope).unwrap_or(0));
    Some(((anchor, ao), (focus, fo)))
}
fn edit_of_command(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, rv: &mut v8::ReturnValue<'_, v8::Value>, host: NodeId, (a, f): Range, action: Action, value: Vec<u16>) {
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(8)) else { return };
    let caller = crate::dom::realm_id(scope);
    let Some(cid) = crate::dom::dom(scope).arena.get(host).map(|n| n.realm) else { return };
    crate::cloning::begin_clone(scope);
    let steps = v8::Local::new(scope, steps);
    let (mut fire, mut data, mut caret) = (false, None, Caret::Keep);
    let (mut changes, mut copies, mut written, mut held) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    match action {
        Action::Text | Action::Html | Action::Paste | Action::Drop | Action::LineBreak | Action::Paragraph if !(matches!(action, Action::Text | Action::Html) && value.is_empty()) => {
            let kind = match action {
                Action::LineBreak => crate::editing_insert::LINE_BREAK,
                Action::Paragraph => crate::editing_insert::PARAGRAPH,
                Action::Paste | Action::Drop | Action::Html => crate::editing_insert::PASTED_TEXT,
                _ => crate::editing_insert::TEXT,
            };
            if let Some(made) = crate::editing_insert::insertion(scope, caller, steps, a, f, kind, &value) {
                fire = true;
                caret = made.place();
                (written, changes, copies, held) = (made.written, made.changes, made.copies, made.held);
            }
            if action == Action::Text {
                data = Some(value);
            }
        }
        Action::Delete | Action::ForwardDelete | Action::Text | Action::Html | Action::Cut | Action::DragOut => {
            // (…of a selection, where these ask one: `execCommand('insertText', false, '')` at a caret, none)
            let selection_only = matches!(action, Action::Text | Action::Html | Action::Cut | Action::DragOut);
            if !(selection_only && a == f) {
                if let Some(made) = crate::editing_delete::deletion(scope, steps, a, f, action == Action::ForwardDelete, false) {
                    // (…none for a selection that held nothing, collapsed alone: Firefox)
                    fire = realm(scope, cid).histories.has_recorded();
                    // (…what markup goes in the place of stays selected, for `undo` to go back to: Firefox)
                    if fire || action != Action::Html {
                        caret = made.place();
                    }
                    (written, changes, copies, held) = (made.written, made.changes, made.copies, made.held);
                }
                // (…nothing inserted for the styles of what was there: Chrome, Firefox)
                if let Some(doc) = crate::dom::node_document(scope, host).filter(|_| matches!(action, Action::Text | Action::Html)) {
                    crate::dom::dom(scope).arena.document_states.set_overrides(doc, Default::default());
                }
            }
            if action == Action::Text {
                data = Some(value);
            }
        }
        Action::Edit(format) => {
            // (…its range as the selection's in the editing host it is in — its anchor's, the focus clamped to it, nothing
            // selected in a comment: editing.rs `selection_host` — where `host` is the anchor's root editable element (a
            // `contenteditable=true` nested in an editable one edits in its own, the outer root firing `input`); a selection
            // of another host's, or none, edits nothing: Chrome)
            let Some(doc) = crate::dom::nid_arg(scope, args, 7) else { return };
            let arena = realm(scope, cid);
            let Some((host, range)) = crate::editing::selection_host(arena, a, f).filter(|_| arena.editing_root(a.0) == Some(host)) else { return };
            let settings = arena.document_states.editing(doc).cloned().unwrap_or_default();
            let edit = Edit { cid, caller, steps, host, changes: &mut changes, copies: &mut copies, written: &mut written, held: &mut held };
            let mut draft = Draft::new(edit, range, &settings);
            let done = format_edit(scope, &mut draft, format, &value);
            // (…where a copy's shadow root threw, what it changed answered all the same for the bindings to finish before
            // they throw it: `takeCloneException`)
            match done {
                Some(Formatted::Refused) => return,
                // (…its `input` fired whether it changed anything or not, but for an inline style's at a caret: Chrome)
                Some(Formatted::Done(reported)) => {
                    data = reported;
                    fire = range.0 != range.1 || matches!(format, Format::Align(_) | Format::List(_) | Format::Indent | Format::Outdent | Format::Block);
                }
                None if crate::dom::dom(scope).clone_exception.is_some() => {}
                None => return,
            }
            let now = draft.range();
            let overrides = std::mem::take(draft.overrides());
            let changed = !(changes.is_empty() && written.is_empty());
            fire |= changed;
            // (…nor a caret moved by one that changed nothing)
            if changed || (range.0 != range.1 && now != range) {
                caret = Caret::Around(now.0 .0, now.0 .1, now.1 .0, now.1 .1);
            }
            crate::dom::dom(scope).arena.document_states.set_overrides(doc, overrides);
        }
        _ => return,
    }
    answer_edit(scope, rv, cid, fire, data.as_deref(), caret, &written, &copies, &changes, held);
}
// What a formatting command came to: not one for its value; or carried out — a value that styles nothing too — with its
// `input`'s `data`.
enum Formatted {
    Refused,
    Done(Option<Vec<u16>>),
}
fn format_edit(scope: &mut v8::PinScope<'_, '_>, draft: &mut Draft<'_, '_>, format: Format, value: &[u16]) -> Option<Formatted> {
    let mut text = String::from_utf16_lossy(value);
    // (…the overrides kept through a command that leaves a caret: "preserves overrides")
    let overrides = draft.overrides().clone();
    let mut data = None;
    // (…a list or a block nowhere the host may hold one, a `<span>` or a `<p>`: Chrome, Firefox and web-platform-tests)
    let host = draft.edit.host;
    match format {
        Format::Toggle(style) => draft.toggle(scope, style)?,
        Format::Set(Style::Size) => {
            let Some(size) = legacy_font_size(&text) else { return Some(Formatted::Refused) };
            draft.set_selection_value(scope, Style::Size, Some(FONT_SIZES[size as usize - 1].0))?;
        }
        Format::Set(style) => {
            let property = style.property()?;
            let (mut valid, mut reported) = command_style(scope, draft.edit.cid, property, &text);
            // "If value is not a valid CSS color, prepend "#" to it."
            if !valid && matches!(style, Style::Color | Style::Background) {
                let hashed = format!("#{text}");
                let (is_color, color) = command_style(scope, draft.edit.cid, property, &hashed);
                if is_color {
                    (valid, reported, text) = (true, color, hashed);
                }
            }
            data = Some(reported.encode_utf16().collect());
            if !valid {
                return Some(Formatted::Done(data));
            }
            draft.set_selection_value(scope, style, Some(&text))?;
        }
        Format::RemoveFormat => draft.remove_format(scope)?,
        Format::Link if value.is_empty() => return Some(Formatted::Refused),
        Format::Link => {
            data = Some(value.to_vec());
            draft.create_link(scope, value)?;
        }
        Format::Unlink => draft.unlink(scope)?,
        Format::Align(alignment) => {
            let (at, _) = draft.range().0;
            let made = draft.ask(scope, |t| t.alignment(at) != alignment).then_some("div");
            draft.onto_lines(scope, made)?;
            draft.justify(scope, alignment)?;
        }
        Format::List(tag) if !draft.ask(scope, |t| t.allows(host, tag)) => return Some(Formatted::Refused),
        Format::List(tag) => {
            draft.onto_lines(scope, Some(tag))?;
            draft.toggle_lists(scope, tag)?;
        }
        Format::Indent => {
            draft.onto_lines(scope, Some("blockquote"))?;
            draft.indent(scope)?;
        }
        Format::Outdent => {
            draft.onto_lines(scope, None)?;
            draft.outdent(scope)?;
        }
        Format::Block => {
            let name = text.strip_prefix('<').and_then(|t| t.strip_suffix('>')).unwrap_or(&text);
            let Some(name) = crate::editing_blocks::FORMATTABLE_BLOCKS.into_iter().find(|b| b.eq_ignore_ascii_case(name)) else { return Some(Formatted::Refused) };
            // (…a term or a description in a list of its own)
            let holder = if matches!(name, "dt" | "dd") { "dl" } else { name };
            if !draft.ask(scope, |t| t.allows(host, holder)) {
                return Some(Formatted::Refused);
            }
            draft.onto_lines(scope, Some(name))?;
            draft.format_block(scope, name)?;
        }
        Format::Rule => {
            let (from, to) = draft.range();
            draft.delete_apart(scope)?;
            draft.horizontal_rule(scope, from != to)?;
        }
        Format::Image if value.is_empty() => return Some(Formatted::Refused),
        Format::Image => {
            draft.delete(scope)?;
            draft.image(scope, value)?;
        }
    }
    let inline = matches!(format, Format::Toggle(_) | Format::Set(_) | Format::RemoveFormat | Format::Link | Format::Unlink);
    let (start, end) = draft.range();
    if !inline && start == end {
        // (…a link's not past an image, as with a line break)
        draft.overrides().keep(if format == Format::Image { overrides.unlinked() } else { overrides });
    }
    Some(Formatted::Done(data))
}
// __dom.editInsertFragment(hostNid, anchorNid, anchorOffset, focusNid, focusOffset, fragmentNid, steps) -> as
// `editCommand` answers (`input` fired; its `data` none), or undefined where nothing goes in: the children of `fragment`, a
// document fragment of the document's, at the start of the selection in the editing host `host` (the Editing draft's
// insertHTML: the selection deleted before the fragment is made, in the place that left: `Draft::fragment`), the caret at
// the end of what the last of them holds (Chrome, Firefox and web-platform-tests, where the draft has it after that).
fn edit_insert_fragment(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(host), Some(selected), Some(fragment)) = (crate::dom::nid_arg(scope, &args, 0), selection_arg(scope, &args), crate::dom::nid_arg(scope, &args, 5)) else { return };
    crate::edit_history::recorded(scope, selected, Part::Markup, |scope| fragment_edit(scope, &args, &mut rv, host, selected, fragment));
}
fn fragment_edit(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, rv: &mut v8::ReturnValue<'_, v8::Value>, host: NodeId, (anchor, focus): Range, fragment: NodeId) {
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(6)) else { return };
    let caller = crate::dom::realm_id(scope);
    let Some(cid) = crate::dom::dom(scope).arena.get(host).map(|n| n.realm) else { return };
    crate::cloning::begin_clone(scope);
    let steps = v8::Local::new(scope, steps);
    let arena = realm(scope, cid);
    let Some((host, range)) = crate::editing::selection_host(arena, anchor, focus).filter(|_| arena.editing_root(anchor.0) == Some(host)) else { return };
    let kids = arena.get(fragment).map_or_else(Vec::new, |n| n.children.to_vec());
    if kids.is_empty() {
        return;
    }
    let mut descendants = Vec::new();
    let mut stack: Vec<NodeId> = kids.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        descendants.push(id);
        stack.extend(arena.get(id).map_or(&[][..], |n| &n.children[..]).iter().rev());
    }
    let (mut changes, mut copies, mut written, mut held) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    // (…what its steps ask of the styles, the page's as they are now)
    if crate::dom::flush_style(scope, cid).is_err() {
        return;
    }
    let edit = Edit { cid, caller, steps, host, changes: &mut changes, copies: &mut copies, written: &mut written, held: &mut held };
    let doc = crate::dom::node_document(scope, host);
    let settings = doc.and_then(|doc| crate::dom::dom(scope).arena.document_states.editing(doc)).cloned().unwrap_or_default();
    let joined = doc.is_some_and(|doc| crate::dom::dom(scope).arena.markup_joins(doc));
    let mut draft = Draft::new(edit, (range.0, range.0), &settings);
    let done = draft.fragment(scope, &kids, &descendants, joined);
    let ((node, offset), _) = draft.range();
    let caret = match done {
        Some(()) => {
            // (…what shows nothing told by the styles the nodes have: they are styled first — markup, no keystroke)
            let place = crate::rendered::with_engine_in(scope, cid, |engine, arena, now| {
                engine.flush(arena, now);
                let before = arena.get(node).map_or(&[][..], |n| &n.children[..(offset as usize).min(n.children.len())]);
                crate::editing_insert::shown_end(arena, before)
            });
            let (node, offset) = place.flatten().unwrap_or((node, offset));
            Caret::At(node, offset)
        }
        None if crate::dom::dom(scope).clone_exception.is_some() => Caret::Keep,
        None => return,
    };
    answer_edit(scope, rv, cid, true, None, caret, &written, &copies, &changes, held);
}

// What the engine's own typing and deleting made (editing_insert.rs `Inserted`), answered as `editCommand` answers.
pub(crate) fn answer_made(scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>, fire: bool, data: Option<&[u16]>, made: crate::editing_insert::Inserted) {
    let caret = made.place();
    answer_edit(scope, rv, made.cid, fire, data, caret, &made.written, &made.copies, &made.changes, made.held);
}
impl crate::editing_insert::Inserted {
    fn place(&self) -> Caret {
        self.caret.map_or(Caret::Keep, |(node, offset)| Caret::Moved(node, offset))
    }
}
// (…what `editCommand` answers)
#[allow(clippy::too_many_arguments)]
pub(crate) fn answer_edit(
    scope: &mut v8::PinScope<'_, '_>,
    rv: &mut v8::ReturnValue<'_, v8::Value>,
    cid: i32,
    fire: bool,
    data: Option<&[u16]>,
    caret: Caret,
    written: &[crate::attributes::Changed],
    copies: &crate::cloning::BindingsSteps,
    changes: &[crate::mutation::Change],
    held: Vec<v8::cppgc::Persistent<crate::node_handle::NodeHandle>>,
) {
    realm(scope, cid).histories.note_answer(caret.range(), fire);
    let mut out: Vec<v8::Local<'_, v8::Value>> = vec![
        v8::Boolean::new(scope, fire).into(),
        data_value(scope, data),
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
        Caret::Backward(a, ao, b, bo) => {
            out.push(v8::Integer::new(scope, CARET_BACKWARD).into());
            vec![(a, ao), (b, bo)]
        }
    };
    for (node, offset) in places {
        out.push(crate::dom::node_value(scope, Some(node)));
        if crate::dom::factory_threw(scope) {
            return;
        }
        out.push(v8::Integer::new_from_unsigned(scope, offset).into());
    }
    out.push(v8::Integer::new_from_unsigned(scope, written.len() as u32).into());
    let elements: Vec<NodeId> = written.iter().map(|w| w.element).collect();
    let Ok(elements) = v8::Local::<v8::Array>::try_from(crate::dom::nodes_value(scope, cid, &elements)) else { return };
    for (k, changed) in written.iter().enumerate() {
        out.push(elements.get_index(scope, k as u32).unwrap_or_else(|| v8::null(scope).into()));
        out.push(crate::attributes::changed_value(scope, changed));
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
    let cid = crate::dom::realm_id(scope);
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

// The `fontSize` command's value as the legacy font size it sets (execCommand draft, "The fontSize command"): "If value
// is not a valid floating point number, and would not be a valid floating point number if a single leading "+"
// character were stripped, return false." — which Chrome and Firefox don't ask: "15px" is 15 to them, as it is to the
// `size` attribute — then its sign taken off as the mode, "the rules for parsing non-negative integers" applied to the
// rest (none for ".5", which begins with no digit), relative to 3 where it was signed, held to 1–7.
pub(crate) fn legacy_font_size(value: &str) -> Option<i64> {
    let value = value.trim_matches(|c: char| c.is_ascii_whitespace());
    let (relative, rest) = match value.as_bytes().first()? {
        b'+' => (1, &value[1..]),
        b'-' => (-1, &value[1..]),
        _ => (0, value),
    };
    let digits = &rest[..rest.bytes().take_while(u8::is_ascii_digit).count()];
    let number = if digits.is_empty() { return None } else { digits.parse::<i64>().unwrap_or(i64::from(i32::MAX)) };
    Some(if relative == 0 { number } else { 3 + relative * number }.clamp(1, 7))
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
        arena.set_text_selection(ta, 1, 1, Direction::Forward);
        // (…text: what went in, nothing at a caret firing none)
        let e = control_command(arena, ta, Action::Text, "insertText", &u("x"), at);
        assert_eq!((e.fire, e.data, e.changed & TYPED_VALUE != 0), (true, Some(u("x")), true));
        let e = control_command(arena, ta, Action::Text, "insertText", &[], at);
        assert_eq!((e.fire, e.data), (false, Some(Vec::new())));
        // (…and nothing over a selection firing all the same)
        arena.set_text_selection(ta, 0, 2, Direction::Forward);
        let e = control_command(arena, ta, Action::Text, "insertText", &[], at);
        assert_eq!((e.fire, e.data), (true, Some(Vec::new())));
        // (…a cut no data, a paste what went in; markup's text as a textarea takes it)
        arena.set_text_selection(ta, 0, 1, Direction::Forward);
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
        arena.set_text_selection(line, 0, 0, Direction::Forward);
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
        arena.set_text_selection(plain, 0, 3, Direction::Forward);
        assert_eq!(arena.selected_text(plain).as_deref(), Some("sec"));
        arena.set_text_selection(plain, 2, 2, Direction::Forward);
        assert_eq!(arena.selected_text(plain), None);
    }
}
