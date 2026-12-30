// HTML "constructing the entry list" (§4.10.21.4) over the arena: the name–value pairs a form's submittable elements
// contribute, in tree order — each field's VALUE as its `value` getter has it, sanitized for its type (Chrome: an email
// field's `value=" a@b "` submits `a@b`, a range's out-of-range value its clamped one). What only the bindings hold —
// a file input's selected files, a form-associated custom element's submission value — the list names, for them to
// fill in.

use crate::dom::{nid_arg, NodeData, NodeId, RealmArena, Text, STATE_FORM_ASSOCIATED, STATE_SELECTED};
use crate::reflect_keywords::{FORM_ENCTYPE, FORM_METHOD, TABLES};

pub(crate) enum Entry {
    // A name and a string value.
    Text(Vec<u16>, Vec<u16>),
    // A file input's selected files, under its name.
    Files(Vec<u16>, NodeId),
    // A form-associated custom element's submission value.
    Custom(NodeId),
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl RealmArena {
    // The entry list of `form`, submitted by `submitter` — an image button at its selected coordinate `at` — in the
    // character encoding `encoding` (what a `_charset_` hidden field takes); `colour` the style engine's reading of a
    // colour field's value.
    pub(crate) fn entry_list(
        &self,
        form: NodeId,
        submitter: Option<NodeId>,
        at: (i32, i32),
        encoding: &[u16],
        colour: &dyn Fn(&str, &crate::input_value::Attrs<'_>) -> String,
    ) -> Vec<Entry> {
        let mut out = Vec::new();
        for field in self.form_submittables(form, submitter) {
            let Some(n) = self.get(field) else { continue };
            if n.state & STATE_FORM_ASSOCIATED != 0 {
                out.push(Entry::Custom(field));
                continue;
            }
            let submits = Some(field) == submitter;
            let name = n.plain_attr_units("name").unwrap_or_default();
            let attr = |local: &str, or: &str| n.plain_attr_units(local).unwrap_or_else(|| units(or));
            // (…a nameless field submits nothing, but an image button submitting: its selected coordinate, under bare `x`
            // and `y` where it has no name)
            if n.is_html_named("input") && n.input_type() == "image" && submits {
                let coordinate = |axis: &str| if name.is_empty() { units(axis) } else { [&name[..], &units(&format!(".{axis}"))].concat() };
                out.push(Entry::Text(coordinate("x"), units(&at.0.to_string())));
                out.push(Entry::Text(coordinate("y"), units(&at.1.to_string())));
                continue;
            }
            if name.is_empty() || !n.is_html() {
                continue;
            }
            let (value, dirname) = match &*n.local_name {
                "input" => match n.input_type() {
                    "image" => continue,
                    "submit" | "reset" | "button" if !submits => continue,
                    "checkbox" | "radio" if !self.is_checked(field) => continue,
                    "file" => {
                        out.push(Entry::Files(name, field));
                        continue;
                    }
                    // (…a `_charset_` hidden field: the encoding, whatever its value — Chrome too)
                    "hidden" if String::from_utf16_lossy(&name).eq_ignore_ascii_case("_charset_") => {
                        (encoding.to_vec(), true)
                    }
                    ty => (self.input_value(n, ty, colour).map_or_else(Vec::new, Text::into_units), crate::input_types::facts(ty) & crate::input_types::DIRNAME != 0),
                },
                "textarea" => {
                    let value = self.raw_value_units(n);
                    let hard = n.plain_attr("wrap").is_some_and(|w| w.eq_ignore_ascii_case("hard"));
                    let cols = n.plain_attr("cols").and_then(crate::validity::parse_positive).unwrap_or(20);
                    (if hard { hard_wrap(&value, cols as usize) } else { value }, true)
                }
                // (…each option selected and not disabled — the first only where it takes one)
                "select" => {
                    for option in self.list_of_options(field) {
                        if self.get(option).is_some_and(|o| o.state & STATE_SELECTED != 0) && !self.option_disabled(option) {
                            out.push(Entry::Text(name.clone(), self.option_value(option)));
                            if n.plain_attr("multiple").is_none() {
                                break;
                            }
                        }
                    }
                    continue;
                }
                "button" if submits => (attr("value", ""), false),
                _ => continue,
            };
            out.push(Entry::Text(name, value));
            if dirname {
                self.push_dirname(&mut out, field, n);
            }
        }
        out
    }

    // A field's `dirname` entry, where it has a non-empty one: its directionality under that name.
    fn push_dirname(&self, out: &mut Vec<Entry>, field: NodeId, n: &NodeData) {
        if let Some(dirname) = n.plain_attr_units("dirname").filter(|d| !d.is_empty()) {
            out.push(Entry::Text(dirname, units(if self.is_rtl(field) { "rtl" } else { "ltr" })));
        }
    }
}

// HTML's "textarea wrapping transformation" for `wrap=hard`: each line broken where it passes `cols` — at the last space
// within it, that space dropped, else at `cols` itself. The algorithm is the UA's to choose (any that inserts the breaks
// conforms; Chrome breaks where the rendered lines do).
fn hard_wrap(text: &[u16], cols: usize) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    for (i, line) in text.split(|&u| u == 0x0A).enumerate() {
        if i > 0 {
            out.push(0x0A);
        }
        let mut rest = line;
        while rest.len() > cols {
            match rest[..=cols].iter().rposition(|&u| u == 0x20).filter(|&b| b > 0) {
                Some(space) => {
                    out.extend_from_slice(&rest[..space]);
                    rest = &rest[space + 1..];
                }
                None => {
                    out.extend_from_slice(&rest[..cols]);
                    rest = &rest[cols..];
                }
            }
            out.push(0x0A);
        }
        out.extend_from_slice(rest);
    }
    out
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "formEntries", form_entries);
    crate::dom::register(scope, ns, "formSubmission", form_submission);
    crate::dom::register(scope, ns, "formSubmitNext", form_submit_next);
}

impl RealmArena {
    // The method a submission of `form` by `submitter` takes: the submitter's `formmethod`, else the form's `method`, as
    // its state (an invalid or missing one GET).
    fn submission_method(&self, form: &NodeData, submitter: Option<&NodeData>) -> &'static str {
        let value = submitter.and_then(|s| s.plain_attr("formmethod")).or_else(|| form.plain_attr("method"));
        TABLES[FORM_METHOD].state(value).unwrap_or_default()
    }
    // …and the result a `dialog` method closes its dialog with: the submitter's `value` — none, the dialog's return value
    // kept, for one with none — an image button's selected coordinate ("x,y"), the empty string for no submitter but the
    // form (`submit()`, Chrome and Firefox: HTML's null result keeps the return value there too, a spec bug
    // whatwg/html#13462 has open).
    fn dialog_result(&self, submitter: Option<NodeId>) -> Option<Vec<u16>> {
        let Some(id) = submitter else { return Some(Vec::new()) };
        let s = self.get(id)?;
        if s.is_html_named("input") && s.input_type() == "image" {
            let (x, y) = self.selected_coordinates.get(id);
            return Some(units(&format!("{x},{y}")));
        }
        s.plain_attr_units("value")
    }
    // A form's flags of its submission (element_flags.rs `FORM_*`), `on` or off.
    fn set_submission_flag(&mut self, form: NodeId, flag: u16, on: bool) {
        if let Some(n) = self.get_mut_quietly(form) {
            n.element_flags = if on { n.element_flags | flag } else { n.element_flags & !flag };
        }
    }
}

// HTML "submit" (§4.10.21.3), the engine's to sequence: the step a submission of `form` by `submitter` takes next, after
// the one it took (`SUBMIT_BEGIN` to start) and what the bindings answered of it — the events, the entry list and the
// navigation's planning theirs (dom-nodes.js `runFormSubmit`) — or, where it has none left, whether it submitted.
// `SUBMIT_METHOD` where `submit()` asked it, which fires no events and validates nothing (steps 6.1-6.8 skipped).
const SUBMIT_METHOD: u32 = 1;
// The steps: begun, aborted (a step's exception, its firing flag let go); the form's sandbox refusing it (the bindings
// log it); its constraints interactively validated (whether they were); its `submit` fired (whether no listener
// canceled it); its entry list constructed (`formdata` fired); and the navigation planned with that list.
const SUBMIT_BEGIN: u32 = 0;
const SUBMIT_ABORT: u32 = 1;
const SUBMIT_REFUSED: u32 = 2;
const SUBMIT_VALIDATE: u32 = 3;
const SUBMIT_EVENT: u32 = 4;
const SUBMIT_ENTRY_LIST: u32 = 5;
const SUBMIT_PLAN: u32 = 6;
enum Submit {
    Step(u32),
    Done(bool),
}

// __dom.formSubmitNext(form, submitterNid, flags, taken, answer) -> the next step, or whether the form submitted.
fn form_submit_next(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(form) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let submitter = nid_arg(scope, &args, 1);
    let by_method = args.get(2).uint32_value(scope).unwrap_or(0) & SUBMIT_METHOD != 0;
    let taken = args.get(3).uint32_value(scope).unwrap_or(SUBMIT_ABORT);
    let answer = args.get(4).boolean_value(scope);
    match submit_next(scope, form, submitter, by_method, taken, answer) {
        Submit::Step(step) => rv.set_uint32(step),
        Submit::Done(submitted) => rv.set_bool(submitted),
    }
}
fn submit_next(scope: &mut v8::PinScope<'_, '_>, form: NodeId, submitter: Option<NodeId>, by_method: bool, taken: u32, answer: bool) -> Submit {
    use crate::element_flags::{FORM_CONSTRUCTING_ENTRY_LIST, FORM_FIRING_SUBMISSION_EVENTS};
    // (…step 1, and again after its events and after its entry list: a listener may have taken the form out of its
    // document, or navigated that document away — HTML "cannot navigate")
    let cannot_navigate = |scope: &mut v8::PinScope<'_, '_>| {
        let doc = crate::dom::node_document(scope, form);
        let arena = &crate::dom::dom(scope).arena;
        !arena.is_connected(form) || !doc.is_some_and(|d| arena.document_fully_active(d))
    };
    match taken {
        SUBMIT_BEGIN => {
            let arena = &crate::dom::dom(scope).arena;
            let Some(f) = arena.get(form).filter(|f| f.is_html_named("form")) else { return Submit::Done(false) };
            let (flags, realm) = (f.element_flags, f.realm);
            if cannot_navigate(scope) || flags & FORM_CONSTRUCTING_ENTRY_LIST != 0 {
                return Submit::Done(false);
            }
            // (…its controls' states written in the realm whose tree they are in, as any write of them is)
            let arena = crate::dom::realm(scope, realm);
            // (…step 3, its form's document sandboxed against forms)
            if arena.sandboxed(realm, crate::sandbox::FORMS) {
                return Submit::Step(SUBMIT_REFUSED);
            }
            if by_method {
                return entry_list_next(cannot_navigate(scope));
            }
            // (…step 6: one re-entered from its own `invalid` or `submit` listener bails; its controls' user validity set —
            // `:user-invalid` shows on the ones that stop it — and, unless the form or its submitter says `novalidate`, its
            // constraints interactively validated)
            if flags & FORM_FIRING_SUBMISSION_EVENTS != 0 {
                return Submit::Done(false);
            }
            arena.set_submission_flag(form, FORM_FIRING_SUBMISSION_EVENTS, true);
            for control in arena.form_listed(form) {
                let state = arena.get(control).map_or(0, |n| n.state);
                if state & crate::dom::STATE_USER_INTERACTED == 0 {
                    arena.set_state(control, state | crate::dom::STATE_USER_INTERACTED);
                }
            }
            let novalidate = arena.get(form).is_some_and(|f| f.plain_attr("novalidate").is_some())
                || submitter.and_then(|s| arena.get(s)).is_some_and(|s| s.plain_attr("formnovalidate").is_some());
            Submit::Step(if novalidate { SUBMIT_EVENT } else { SUBMIT_VALIDATE })
        }
        SUBMIT_VALIDATE if answer => Submit::Step(SUBMIT_EVENT),
        SUBMIT_VALIDATE | SUBMIT_EVENT | SUBMIT_ABORT => {
            crate::dom::dom(scope).arena.set_submission_flag(form, FORM_FIRING_SUBMISSION_EVENTS, false);
            if taken == SUBMIT_EVENT && answer {
                return entry_list_next(cannot_navigate(scope));
            }
            Submit::Done(false)
        }
        // (…a `dialog` method closing the form's nearest ancestor dialog, where it has one, rather than navigating)
        SUBMIT_ENTRY_LIST => {
            if cannot_navigate(scope) {
                return Submit::Done(false);
            }
            let arena = &crate::dom::dom(scope).arena;
            let Some(f) = arena.get(form) else { return Submit::Done(false) };
            if arena.submission_method(f, submitter.and_then(|s| arena.get(s))) != "dialog" {
                return Submit::Step(SUBMIT_PLAN);
            }
            if let Some(dialog) = arena.html_ancestor(form, "dialog", false) {
                let result = arena.dialog_result(submitter);
                crate::dialogs::close_the_dialog(scope, dialog, result, None);
            }
            Submit::Done(true)
        }
        SUBMIT_PLAN => Submit::Done(true),
        _ => Submit::Done(false),
    }
}
// (…the entry list its next step where it can still navigate)
fn entry_list_next(cannot_navigate: bool) -> Submit {
    if cannot_navigate { Submit::Done(false) } else { Submit::Step(SUBMIT_ENTRY_LIST) }
}

// __dom.formSubmission(formNid, submitterNid, documentEncoding) -> `[action, method, enctype, target, rel, encoding,
// dialogResult]`:
// how a form submits (HTML §4.10.21.3) — the submitter's `formaction`, `formmethod`, `formenctype` and `formtarget`
// where it has them, else the form's own; the action as written (null for none: the bindings resolve it against the
// document's base URL); the method and the enctype their states (an invalid or missing one GET, urlencoded); the target
// the form's `target`, else the first `<base target>` of its node document's; its submission character encoding — the first of
// its `accept-charset` labels that names an encoding, else the document's, UTF-8 for a UTF-16 one or `replacement`; and
// the result a `dialog` method closes its dialog with — the submitter's `value`, an image button's selected coordinate
// ("x,y"), none for no submitter or one with no value.
fn form_submission(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(form) = nid_arg(scope, &args, 0) else { return };
    let submitter = nid_arg(scope, &args, 1);
    let document_encoding = args.get(2).to_rust_string_lossy(scope);
    // (…the submitter's `formtarget`, else the form's `target`, else its node document's base target)
    let own_target = {
        let arena = &crate::dom::dom(scope).arena;
        submitter.and_then(|id| arena.get(id)?.plain_attr_units("formtarget")).or_else(|| arena.get(form)?.plain_attr_units("target"))
    };
    let target = own_target.or_else(|| crate::url_ops::node_base_target(scope, form)).map(crate::url_ops::sanitized_target);
    let arena = &crate::dom::dom(scope).arena;
    let Some(f) = arena.get(form) else { return };
    let s = submitter.and_then(|id| arena.get(id));
    let own = |submitter_attr: &str, form_attr: &str| s.and_then(|s| s.plain_attr(submitter_attr)).or_else(|| f.plain_attr(form_attr));
    let action = s.and_then(|s| s.plain_attr_units("formaction")).or_else(|| f.plain_attr_units("action"));
    let method = arena.submission_method(f, s);
    let enctype = TABLES[FORM_ENCTYPE].state(own("formenctype", "enctype")).unwrap_or_default();
    let rel = f.plain_attr_units("rel").unwrap_or_default();
    let ascii_ws = |c: char| matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ' | ',');
    let labelled = f.plain_attr("accept-charset").and_then(|ac| ac.split(ascii_ws).filter(|l| !l.is_empty()).find_map(|l| encoding_rs::Encoding::for_label(l.as_bytes())));
    let encoding = labelled.or_else(|| encoding_rs::Encoding::for_label(document_encoding.as_bytes())).map_or("UTF-8", |e| e.name());
    let encoding = if matches!(encoding, "replacement" | "UTF-16BE" | "UTF-16LE") { "UTF-8" } else { encoding };
    let dialog_result = arena.dialog_result(submitter);
    let action = match action {
        Some(a) => crate::dom::utf16_value(scope, &a),
        None => v8::null(scope).into(),
    };
    let dialog_result = match dialog_result {
        Some(r) => crate::dom::utf16_value(scope, &r),
        None => v8::null(scope).into(),
    };
    let values: [v8::Local<'_, v8::Value>; 7] = [
        action,
        v8::String::new(scope, method).map_or_else(|| v8::null(scope).into(), Into::into),
        v8::String::new(scope, enctype).map_or_else(|| v8::null(scope).into(), Into::into),
        crate::dom::utf16_value(scope, &target.unwrap_or_default()),
        crate::dom::utf16_value(scope, &rel),
        v8::String::new(scope, encoding).map_or_else(|| v8::null(scope).into(), Into::into),
        dialog_result,
    ];
    rv.set(v8::Array::new_with_elements(scope, &values).into());
}

// The URL a form's submission requests, its request the bindings' `request` (form-fields.js `formSerialize`): its action's,
// a GET's query its entries (text_codec.rs `form_request`, which the host makes the request by).
pub(crate) fn request_url(scope: &mut v8::PinScope<'_, '_>, request: v8::Local<'_, v8::Object>) -> String {
    let text = |scope: &mut v8::PinScope<'_, '_>, object: v8::Local<'_, v8::Object>, key: &str| crate::dom::member(scope, object, key).map(|v| v.to_rust_string_lossy(scope));
    let action = text(scope, request, "action").unwrap_or_default();
    if text(scope, request, "method").is_some_and(|m| m.eq_ignore_ascii_case("post")) {
        return action;
    }
    let encoding = text(scope, request, "encoding").and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes())).filter(|e| *e != encoding_rs::UTF_8);
    let entries = crate::dom::member(scope, request, "entries").and_then(|v| v8::Local::<v8::Array>::try_from(v).ok());
    let mut named = Vec::new();
    for i in 0..entries.map_or(0, |e| e.length()) {
        let Some(entry) = entries.and_then(|e| e.get_index(scope, i)).and_then(|e| v8::Local::<v8::Object>::try_from(e).ok()) else { continue };
        let value = text(scope, entry, "filename").or_else(|| text(scope, entry, "value")).unwrap_or_default();
        named.push((text(scope, entry, "name").unwrap_or_default(), value));
    }
    crate::text_codec::get_url(&action, encoding, &named)
}

// __dom.formEntries(formNid, submitterNid, encoding, x, y) -> [entries, nodes] — `x`, `y` an image submitter's selected
// coordinate: `entries` flat, three to an entry — `ENTRY_TEXT, name, value` a string entry, `ENTRY_FILES, name, k` the
// files of `nodes[k]`, `ENTRY_CUSTOM, null, k` the custom element `nodes[k]`'s — and `nodes` those elements, as
// `nodes_value` answers them.
const ENTRY_TEXT: i32 = 0;
const ENTRY_FILES: i32 = 1;
const ENTRY_CUSTOM: i32 = 2;
fn form_entries(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(form) = nid_arg(scope, &args, 0) else { return };
    let submitter = nid_arg(scope, &args, 1);
    let encoding = crate::dom::utf16_arg(scope, args.get(2));
    let at = (args.get(3).int32_value(scope).unwrap_or(0), args.get(4).int32_value(scope).unwrap_or(0));
    let cid = crate::dom::realm_id(scope);
    let entries = {
        let d = crate::dom::dom(scope);
        let arena: &RealmArena = d.arena.enter(cid);
        let engine = d.styles.get(&cid);
        let colour = |v: &str, attrs: &crate::input_value::Attrs<'_>| crate::input_value::colour_value(engine, arena, v, attrs);
        arena.entry_list(form, submitter, at, &encoding, &colour)
    };
    let (mut flat, mut nodes): (Vec<v8::Local<'_, v8::Value>>, Vec<NodeId>) = (Vec::new(), Vec::new());
    for entry in entries {
        let (kind, name, value) = match entry {
            Entry::Text(name, value) => (ENTRY_TEXT, Some(name), crate::dom::utf16_value(scope, &value)),
            Entry::Files(name, field) => {
                nodes.push(field);
                (ENTRY_FILES, Some(name), v8::Integer::new(scope, nodes.len() as i32 - 1).into())
            }
            Entry::Custom(field) => {
                nodes.push(field);
                (ENTRY_CUSTOM, None, v8::Integer::new(scope, nodes.len() as i32 - 1).into())
            }
        };
        flat.push(v8::Integer::new(scope, kind).into());
        let name = match name {
            Some(name) => crate::dom::utf16_value(scope, &name),
            None => v8::null(scope).into(),
        };
        flat.push(name);
        flat.push(value);
    }
    let entries = v8::Array::new_with_elements(scope, &flat).into();
    let nodes = crate::dom::nodes_value(scope, cid, &nodes);
    rv.set(v8::Array::new_with_elements(scope, &[entries, nodes]).into());
}
