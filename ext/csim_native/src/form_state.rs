// A document's controls' persisted user state (HTML §7.4.6.2 "persisted user state"): what a history traversal back to
// a document puts back into its form controls — each value of its own, checkedness and selected options as the user
// left them, NOT their defaults, and without an `input` or `change` (a restore, not an edit). The host keeps it with
// the session history entry the document is navigated away from, and the document fetched again lines its controls
// up with it one to one, in tree order.
//
// What is remembered is what the autofill processing model lets be (HTML §4.10.18.7.1): a control whose autofill field
// name is "off" — its own `autocomplete`, or its form owner's where its own says neither — keeps its data to itself, as
// does a password field (Chrome). (Chrome also forgets the controls that say `on` in a form that says
// `off`; the spec makes theirs "on".) A value is a control's own only in the value mode "value": a hidden field's value,
// like a button's, is its attribute, which the document fetched again has. A form-associated custom element's state is
// the one its internals were last given, which the bindings hold and hand back to its `formStateRestoreCallback` with
// "restore" (HTML §4.13.7.4) — at once, or as it is upgraded where it was not yet (Chrome); `autocomplete` does not apply
// to one, but its form owner's "off" keeps it (Chrome 155).

use crate::dom::{
    nid_arg, realm, realm_id, NodeId, RealmArena, STATE_CHECKED, STATE_CHECKED_DIRTY, STATE_DIRTY_BY_USER, STATE_FORM_ASSOCIATED, STATE_SELECTED,
    STATE_SELECTED_DIRTY,
};
use crate::input_types::{value_mode, MODE_DEFAULT_ON, MODE_VALUE};

pub(crate) enum PersistedState {
    // Nothing remembered.
    None,
    // A text control's value.
    Value(Vec<u16>),
    // A checkbox's or a radio button's checkedness.
    Checked(bool),
    // The values of a select's selected options.
    Selected(Vec<Vec<u16>>),
}

impl RealmArena {
    // The controls whose state a document keeps — its `<input>`s, `<textarea>`s and `<select>`s, in tree order…
    pub(crate) fn persisted_state_controls(&self, doc: NodeId) -> Vec<NodeId> {
        self.light_tree_elements(doc, |_, n| n.is_html_named("input") || n.is_html_named("textarea") || n.is_html_named("select"))
    }
    // …and the elements that are or may become form-associated custom elements — a valid custom element name, or an
    // `is` value — in tree order, each with whether its state is kept: a list of their own, the same whichever of them
    // a definition has upgraded by now, so that one defined only after the document is fetched again takes its place.
    pub(crate) fn persisted_custom_elements(&self, doc: NodeId) -> Vec<(NodeId, bool)> {
        let candidate = |n: &crate::dom::NodeData| {
            n.state & STATE_FORM_ASSOCIATED != 0 || n.is_value.is_some() || crate::element_state::is_valid_custom_element_name(&n.local_name)
        };
        self.light_tree_elements(doc, |_, n| n.kind == crate::dom::NodeKind::Element && candidate(n))
            .into_iter()
            .map(|id| (id, !self.autofill_off(id, false)))
            .collect()
    }
    // What each of the controls remembers.
    pub(crate) fn persisted_state(&self, control: NodeId) -> PersistedState {
        let Some(n) = self.get(control) else { return PersistedState::None };
        if self.autofill_off(control, true) {
            return PersistedState::None;
        }
        if n.is_html_named("select") {
            let selected = self.selected_options(control, false).into_iter().map(|(_, o)| self.option_value(o)).collect();
            return PersistedState::Selected(selected);
        }
        if n.is_html_named("textarea") {
            return PersistedState::Value(self.raw_value_units(n));
        }
        let ty = n.input_type();
        match value_mode(ty) {
            _ if ty == "password" => PersistedState::None,
            MODE_VALUE => PersistedState::Value(self.raw_value_units(n)),
            MODE_DEFAULT_ON if matches!(ty, "checkbox" | "radio") => PersistedState::Checked(self.is_checked(control)),
            _ => PersistedState::None,
        }
    }
    // Whether a control's autofill field name is "off": its own `autocomplete` says so (where it applies: a form-associated
    // custom element's, defined or not yet, says nothing), or says neither and its form owner's does — an enumerated attribute, matched ASCII
    // case-insensitively as written (" off " is an invalid value, so "on").
    fn autofill_off(&self, control: NodeId, own_applies: bool) -> bool {
        let own = self
            .get(control)
            .filter(|_| own_applies)
            .and_then(|n| n.plain_attr("autocomplete"))
            .map_or(String::new(), |v| crate::reflect::autofill(v, false));
        match own.as_str() {
            "off" => true,
            "" => self
                .form_owner(control)
                .and_then(|f| self.get(f))
                .and_then(|f| f.plain_attr("autocomplete"))
                .is_some_and(|v| v.eq_ignore_ascii_case("off")),
            _ => false,
        }
    }
    // A select's selected options remembered as `values` put back: a single one's first option of the first of them
    // that one has, a multiple one's every option of one of them — each dirty, as a user's pick. A select none of whose
    // options has one keeps the selection it was parsed with. The options whose selectedness changed.
    pub(crate) fn restore_selected(&mut self, select: NodeId, values: &[Vec<u16>]) -> Vec<NodeId> {
        let Some(n) = self.get(select).filter(|n| n.is_html_named("select")) else { return Vec::new() };
        if n.plain_attr("multiple").is_none() {
            let options = self.list_of_options(select);
            let Some(value) = values.iter().find(|v| options.iter().any(|&o| self.option_value(o) == **v)) else { return Vec::new() };
            return self.select_option(select, |arena, _, o| arena.option_value(o) == *value);
        }
        let mut changed = Vec::new();
        for o in self.list_of_options(select) {
            let Some(had) = self.get(o).map(|n| n.state) else { continue };
            let selected = values.contains(&self.option_value(o));
            let next = self.option_initialised(o) & !STATE_SELECTED | STATE_SELECTED_DIRTY | if selected { STATE_SELECTED } else { 0 };
            if next != had {
                self.set_state(o, next);
            }
            if (next ^ had) & STATE_SELECTED != 0 {
                changed.push(o);
            }
        }
        changed
    }
    // The nodes of `doc`'s tree — not into a shadow tree or a template's contents — that `keep` keeps, in tree order.
    fn light_tree_elements(&self, doc: NodeId, keep: impl Fn(NodeId, &crate::dom::NodeData) -> bool) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![doc];
        while let Some(id) = stack.pop() {
            let Some(n) = self.get(id) else { continue };
            if keep(id, n) {
                out.push(id);
            }
            stack.extend(n.children.iter().rev().copied());
        }
        out
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "persistedStateControls", persisted_state_controls, context_id);
    crate::dom::register(scope, ns, "persistedFormState", persisted_form_state, context_id);
    crate::dom::register(scope, ns, "persistedCustomElements", persisted_custom_elements, context_id);
    crate::dom::register(scope, ns, "restoreFormControl", restore_form_control, context_id);
}

// __dom.persistedStateControls(docNid) -> the document's controls whose state it keeps (`persisted_state_controls`).
fn persisted_state_controls(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope, &args);
    let controls = realm(scope, cid).persisted_state_controls(doc);
    rv.set(crate::dom::nodes_value(scope, cid, &controls));
}

// __dom.persistedCustomElements(docNid) -> `[element, kept, …]`: the document's elements that are or may become
// form-associated custom elements, each with whether its state is kept (`persisted_custom_elements`).
fn persisted_custom_elements(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope, &args);
    let elements = realm(scope, cid).persisted_custom_elements(doc);
    let mut items: Vec<v8::Local<v8::Value>> = Vec::with_capacity(elements.len() * 2);
    for (id, kept) in elements {
        items.push(crate::dom::node_value(scope, Some(id)));
        items.push(v8::Boolean::new(scope, kept).into());
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.persistedFormState(docNid) -> what each of those remembers (`persisted_state`), in their order: null for
// nothing, a value as a string, a checkedness as a boolean, a select's selected options' values as an array of strings.
fn persisted_form_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope, &args);
    let arena = realm(scope, cid);
    let states: Vec<PersistedState> = arena.persisted_state_controls(doc).into_iter().map(|c| arena.persisted_state(c)).collect();
    let items: Vec<v8::Local<v8::Value>> = states
        .iter()
        .map(|s| match s {
            PersistedState::None => v8::null(scope).into(),
            PersistedState::Value(v) => crate::dom::utf16_value(scope, v),
            PersistedState::Checked(on) => v8::Boolean::new(scope, *on).into(),
            PersistedState::Selected(values) => {
                let values: Vec<v8::Local<v8::Value>> = values.iter().map(|v| crate::dom::utf16_value(scope, v)).collect();
                v8::Array::new_with_elements(scope, &values).into()
            }
        })
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.restoreFormControl(control, saved) -> what `persistedFormState` answered for a control, the one of the document
// fetched again for its entry in its place, put back into it where it remembers the same kind of thing now and is
// connected still (an earlier one's restore may have taken it out: a select's `<selectedcontent>` rebuilt) — as a
// script's write puts it, dirty, with no `input` or `change`: a select's options as a user's pick (`restore_selected`),
// a checkbox's or radio button's checkedness (a radio's checked unchecking the rest of its group), a text control's
// value sanitized, its text entry cursor at its end where it changed. Its answer the bindings' to follow up: a select's
// options whose selectedness changed, `true` where a text control's cursor moved, else undefined.
fn restore_form_control(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(control) = nid_arg(scope, &args, 0) else { return };
    let v = args.get(1);
    let saved = if v.is_null_or_undefined() {
        return;
    } else if let Ok(list) = v8::Local::<v8::Array>::try_from(v) {
        PersistedState::Selected((0..list.length()).filter_map(|j| list.get_index(scope, j).map(|v| crate::dom::utf16_arg(scope, v))).collect())
    } else if v.is_boolean() {
        PersistedState::Checked(v.is_true())
    } else {
        PersistedState::Value(crate::dom::utf16_arg(scope, v))
    };
    let cid = realm_id(scope, &args);
    let d = crate::dom::dom(scope);
    let arena = d.arena.enter(cid);
    let engine = d.styles.get(&cid);
    if !arena.is_connected(control) {
        return;
    }
    match (saved, arena.persisted_state(control)) {
        (PersistedState::Selected(values), PersistedState::Selected(_)) => {
            let changed = arena.restore_selected(control, &values);
            rv.set(crate::dom::nodes_value(scope, cid, &changed));
        }
        (PersistedState::Checked(on), PersistedState::Checked(_)) => {
            let was_checked = arena.is_checked(control);
            let had = arena.get(control).map_or(0, |n| n.state);
            let next = had & !STATE_CHECKED | STATE_CHECKED_DIRTY | if on { STATE_CHECKED } else { 0 };
            if next != had {
                arena.set_state(control, next);
            }
            if !was_checked && on {
                arena.radio_steps(control);
            }
        }
        (PersistedState::Value(value), PersistedState::Value(_)) => {
            let Some(n) = arena.get(control) else { return };
            let colour = |v: &str| crate::input_value::colour_value(engine, arena, v);
            let old = arena.relevant_value_with(n, &colour);
            let next = if n.is_html_named("textarea") {
                crate::validity::normalize_newlines(value.iter().copied())
            } else {
                crate::input_value::sanitize_units(n.input_type(), &value, &crate::input_value::Attrs::of(n), &colour)
            };
            let (len, changed) = (next.len() as u32, next != old);
            let written = arena.write_live_value(control, Some(next.into_boxed_slice()));
            let had = arena.get(control).map_or(0, |n| n.state);
            if had & STATE_DIRTY_BY_USER != 0 {
                arena.set_state(control, had & !STATE_DIRTY_BY_USER);
            }
            let moved = changed && arena.set_text_selection(control, len, len, crate::text_selection::Direction::None);
            if written {
                crate::node_handle::forget_live_value_of(scope, control);
            }
            if moved {
                rv.set_bool(true);
            }
        }
        _ => {}
    }
}
