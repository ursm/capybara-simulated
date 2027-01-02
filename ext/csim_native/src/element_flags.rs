// The flags of an element's own steps that no attribute carries (`NodeData::element_flags`), which the bindings set
// and read (element-flags.js names them): a `<select>`'s "has a `<selectedcontent>`" it keeps mirroring its
// selection; a select's "connected before", and "on the stack of open elements"; a `<form>`'s "constructing entry list",
// "firing submission events" and "locked for reset" (HTML §4.10.21.3, §4.10.21.4, §4.10.22); a `<style>`'s queued `load`;
// a `<script>`'s resource timing entry filed; a `style` attribute a content security policy blocked;
// an SVG text's `textLength` taken away. A clone starts without any but the blocked attribute's. (A custom element state is a state's: dom.rs `STATE_PRECUSTOMIZED`.)

use crate::dom::nid_arg;

const ELEMENT_FLAGS: u16 = 0b11_1111_1111;
// A `<select>` has a `<selectedcontent>` it keeps mirroring its selection (element-flags.js
// `SELECT_HAS_SELECTED_CONTENT`): the parser pauses at its options for the bindings to mirror them.
pub(crate) const SELECT_HAS_SELECTED_CONTENT: u16 = 1 << 0;
// A select connected before (`selectConnected`): a batch that connects its options again is not its first.
pub(crate) const EVER_CONNECTED: u16 = 1 << 1;
// A select with a `<selectedcontent>` that the parser is not done with (HTML "on the stack of open elements"): a
// `multiple` one shows its options once it is (selected_content.rs).
pub(crate) const SELECT_BEING_PARSED: u16 = 1 << 2;
// A `<form>` constructing its entry list, and firing its submission events (element-flags.js
// `FORM_CONSTRUCTING_ENTRY_LIST`, `FORM_FIRING_SUBMISSION_EVENTS`): a submission re-entered from a handler bails
// (form_entries.rs `formSubmitNext`).
pub(crate) const FORM_CONSTRUCTING_ENTRY_LIST: u16 = 1 << 3;
pub(crate) const FORM_FIRING_SUBMISSION_EVENTS: u16 = 1 << 4;
// A `<form>` locked for reset (HTML §4.10.22, element-flags.js `FORM_LOCKED_FOR_RESET`): a reset nested in its `reset`
// event does nothing — the bindings' alone.
#[allow(dead_code)]
pub(crate) const FORM_LOCKED_FOR_RESET: u16 = 1 << 5;
// A `<style>`'s `load` queued for the sheet it has (link_loads.rs `styleLoadBegin`): a new sheet owes another.
pub(crate) const STYLE_LOAD_FIRED: u16 = 1 << 6;
// A classic script's Resource Timing entry filed (element-flags.js `SCRIPT_TIMING_FILED`): an element's once.
pub(crate) const SCRIPT_TIMING_FILED: u16 = 1 << 9;
// A `style` attribute whose declarations its document's CSP list blocked (csp.rs `csp_style_attribute_set`): the
// engine's alone, until the attribute is written again — and a clone's too, which no check of its own is made of.
pub(crate) const STYLE_ATTRIBUTE_BLOCKED: u16 = 1 << 10;
// A `<style>` the parser has given the page and is not done with (HTML "on the stack of open elements"): it has no sheet until
// it is (html_parse.rs `style_closed`) — the engine's alone.
pub(crate) const STYLE_BEING_PARSED: u16 = 1 << 11;
// An element has had a `textLength` taken away (dom.rs `remove_attr`): an SVG text's is 0 from then on, and no more its advance.
pub(crate) const TEXT_LENGTH_TAKEN: u16 = 1 << 12;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "elementFlags", element_flags);
    crate::dom::register(scope, ns, "setElementFlags", set_element_flags);
}

// __dom.elementFlags(nid) -> the element's flags.
fn element_flags(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    rv.set_uint32(u32::from(crate::dom::dom(scope).arena.get(id).map_or(0, |n| n.element_flags)));
}

// __dom.setElementFlags(nid, mask, bits) — the flags in `mask` set to `bits`'.
fn set_element_flags(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let mask = u16::try_from(args.get(1).uint32_value(scope).unwrap_or(0) & u32::from(ELEMENT_FLAGS)).unwrap_or(0);
    let bits = u16::try_from(args.get(2).uint32_value(scope).unwrap_or(0) & u32::from(ELEMENT_FLAGS)).unwrap_or(0);
    // (…no input to any memo of the arena, nor to a layout: a write that moves none)
    if let Some(n) = crate::dom::dom(scope).arena.get_mut_quietly(id) {
        n.element_flags = (n.element_flags & !mask) | (bits & mask);
    }
}
