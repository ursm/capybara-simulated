// Customizable-combobox filtering (open-ui, tentative): an `<input filter=ID>` filters the `<select id=ID>`'s options,
// an `<input list=ID>` the `<datalist id=ID>`'s, against its value — an option whose `text` (its descendant text but a
// script's, ASCII whitespace stripped and collapsed) does not start with the value (both lowercased) is `:filtered`,
// which the UA sheet's `option:filtered { display: none }` hides. The bindings fire the cancelable `beforefilter`
// between finding the list and filtering it. And the datalist of an `<input list>` whose computed `appearance` is `base`,
// shown as a popover while the input has the focus.

use crate::dom::{dom, nid_arg, node_value, realm, realm_id, NodeId, RealmArena, STATE_FILTERED, STATE_POPOVER_OPEN};
use crate::toggle_tasks::{fire_toggle_event, queue_toggle_task, Tracker};

impl RealmArena {
    // The `<select>` or `<datalist>` a combobox `<input>` names: the element of its tree whose ID its `filter`
    // attribute is, else its `list` — None for neither, nor for an element of another kind.
    pub(crate) fn combobox_list(&self, input: NodeId) -> Option<NodeId> {
        let n = self.get(input)?;
        let id = n.plain_attr_units("filter").or_else(|| n.plain_attr_units("list"))?;
        let list = self.element_by_id(self.root_of(input), &id)?;
        self.get(list).filter(|l| l.is_html_named("select") || l.is_html_named("datalist")).map(|_| list)
    }
    // `list`'s options filtered by `input`'s value — a select's list of options, a datalist's descendant options — each
    // one's `:filtered` written (a cascade input no attribute stands behind: its write moves the style state).
    pub(crate) fn filter_combobox(&mut self, input: NodeId, list: NodeId) {
        let Some(l) = self.get(list) else { return };
        let options = if l.is_html_named("select") { self.list_of_options(list) } else { self.descendant_options(list) };
        let needle = self.get(input).map_or_else(String::new, |n| String::from_utf16_lossy(&self.relevant_value(n)).to_lowercase());
        for option in options {
            let text = String::from_utf16_lossy(&self.option_text_units(option));
            let filtered = !needle.is_empty() && !text.to_lowercase().starts_with(&needle);
            let had = self.get(option).map_or(0, |o| o.state);
            let next = if filtered { had | STATE_FILTERED } else { had & !STATE_FILTERED };
            if next != had {
                self.set_state(option, next);
            }
        }
    }
    // The `<datalist>` the `<input>` `input` suggests by its `list`, showing or not (`open`): None where it has none so.
    fn combobox_datalist(&self, input: NodeId, open: bool) -> Option<NodeId> {
        self.get(input).filter(|n| n.is_html_named("input") && n.plain_attr("list").is_some())?;
        let list = self.combobox_list(input)?;
        self.get(list).filter(|l| l.is_html_named("datalist") && (l.state & STATE_POPOVER_OPEN != 0) == open).map(|_| list)
    }
    fn descendant_options(&self, root: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = self.get(root).map_or_else(Vec::new, |n| n.children.iter().rev().copied().collect());
        while let Some(c) = stack.pop() {
            let Some(n) = self.get(c) else { continue };
            if n.is_html_named("option") {
                out.push(c);
            }
            stack.extend(n.children.iter().rev());
        }
        out
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "comboboxList", combobox_list_op, context_id);
    crate::dom::register(scope, ns, "filterCombobox", filter_combobox_op, context_id);
    crate::dom::register(scope, ns, "comboboxShow", show_op, context_id);
    crate::dom::register(scope, ns, "comboboxHide", hide_op, context_id);
}
// __dom.comboboxShow(input): the datalist of the customizable combobox `input`, focused or an arrow key down on it, shown: a
// cancelable `beforetoggle` first, a listener that cancels it, throws or disconnects the datalist suppressing the show
// (customizable-combobox-popover-exception) — then its popover-open state (`:popover-open`), and a `toggle`. The
// `appearance: base` gate keeps an ordinary `<input list>`, whose drop-down is native, from ever opening its datalist.
fn show_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(input) = crate::node_handle::nid_of(scope, args.get(0)) {
        let _ = show(scope, input);
    }
}
fn show(scope: &mut v8::PinScope<'_, '_>, input: NodeId) -> Option<()> {
    dom(scope).arena.get(input).filter(|n| n.input_has(crate::input_types::LIST))?;
    let list = dom(scope).arena.combobox_datalist(input, false)?;
    let base = crate::rendered::ask_engine(scope, input, |engine, arena, now| {
        engine.computed_style(arena, input, None, now).is_some_and(|s| s.get_box().clone_appearance() == style::values::computed::Appearance::Base)
    })?;
    if base != Some(true) || !toggling(scope, list, true)? {
        return None;
    }
    let arena = &dom(scope).arena;
    let closed = arena.get(list).is_some_and(|l| l.state & STATE_POPOVER_OPEN == 0);
    if closed && arena.is_connected(list) { toggle(scope, list, true) } else { None }
}
// __dom.comboboxHide(input): …and closed as the input loses the focus, its `beforetoggle` (none a listener can cancel) and
// its `toggle` fired.
fn hide_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(input) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let Some(list) = dom(scope).arena.combobox_datalist(input, true) else { return };
    if toggling(scope, list, false).is_some() {
        let _ = toggle(scope, list, false);
    }
}
fn toggling(scope: &mut v8::PinScope<'_, '_>, list: NodeId, open: bool) -> Option<bool> {
    let target = node_value(scope, Some(list));
    let source = v8::null(scope).into();
    fire_toggle_event(scope, target, "beforetoggle", !open, open, source, open)
}
fn toggle(scope: &mut v8::PinScope<'_, '_>, list: NodeId, open: bool) -> Option<()> {
    let cid = dom(scope).arena.get(list)?.realm;
    let arena = realm(scope, cid);
    let had = arena.get(list)?.state;
    arena.set_state(list, if open { had | STATE_POPOVER_OPEN } else { had & !STATE_POPOVER_OPEN });
    queue_toggle_task(scope, list, Tracker::Element, !open, open, None)
}
// __dom.comboboxList(inputNid) -> the list it filters (`combobox_list`), or null.
fn combobox_list_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let list = nid_arg(scope, &args, 0).and_then(|input| realm(scope, cid).combobox_list(input));
    let list = node_value(scope, list);
    rv.set(list);
}
// __dom.filterCombobox(inputNid, listNid) — `filter_combobox`.
fn filter_combobox_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(input), Some(list)) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else { return };
    let cid = realm_id(scope, &args);
    realm(scope, cid).filter_combobox(input, list);
}
