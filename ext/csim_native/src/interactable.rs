// Whether an element takes what a driver does to it, as Selenium says of it in Chrome and Firefox alike (WebDriver's
// "element not interactable"): the keys `send_keys` types, and what Capybara's `set` does to it by what it is — types
// over it, clears it, clicks it, or has a script write it.

use crate::dom::{NodeId, RealmArena};
use crate::keys::{SET_CLICK, SET_KIND, SetValue};
use crate::rendered::with_engine_in;

// Why keys can't be typed at `id`, in the driver's words; None where they can: at a focusable area, at the root element
// or the body, inert as they are behind a modal dialog, and at a file input, which takes its files hidden or not. (…at
// a color input, as at a file one: Chrome's; Firefox refuses)
// (…at what is displayed and takes no focus the two refuse them too, where the driver hands them on: keys.rs
// `send_target`)
fn keys_refusal(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Option<&'static str> {
    if with_engine_in(scope, cid, |engine, arena, now| crate::focus::focusable(engine, arena, id, now)) != Some(false) {
        return None;
    }
    let arena = crate::dom::realm(scope, cid);
    let doc = arena.shadow_including_root(id);
    if arena.first_element_child(doc) == Some(id) || arena.body_element(doc) == Some(id) {
        return None;
    }
    if arena.is_inert(id) {
        return Some("is inert");
    }
    if arena.is_actually_disabled(id) {
        return Some("is disabled");
    }
    let n = arena.get(id)?;
    let chosen = n.is_html_named("input") && matches!(n.input_type(), "file" | "color");
    let hidden = !chosen && crate::rendered::rendered_in(scope, cid, id, false, true) == Some(false);
    hidden.then_some("is not displayed")
}

// What Selenium does to an element for Capybara's `set`.
enum Way {
    // …types over what it holds — or, given nothing, clears it (WebDriver's Element Clear)…
    Type,
    Clear,
    // …clicks it: a checkbox the value changes, a radio button to be checked, an editing host or whatever is no field,
    // which it clicks to focus…
    Click,
    // …or does what no hidden element refuses: a file input takes its files, a range, a color, or a date given as one
    // is written by a script.
    Whatever,
}
fn way_of(arena: &RealmArena, id: NodeId, value: &SetValue, dated: bool) -> Way {
    let Some(n) = arena.get(id) else { return Way::Whatever };
    let kind = match () {
        () if n.is_html_named("input") => n.input_type(),
        () if n.is_html_named("textarea") => "textarea",
        () => return Way::Click,
    };
    match kind {
        "file" | "range" | "color" => Way::Whatever,
        "date" | "time" | "datetime-local" if dated => Way::Whatever,
        "checkbox" | "radio" if crate::keys::set_plan(arena, id, value).0 & SET_KIND == SET_CLICK => Way::Click,
        "checkbox" | "radio" => Way::Whatever,
        _ if matches!(value, SetValue::Text(t) if t.is_empty()) => Way::Clear,
        _ => Way::Type,
    }
}

// __dom.keysRefusal(nid) -> why keys can't be typed at the element (`keys_refusal`), or undefined where they can.
fn keys_refusal_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0).filter(|&id| crate::dom::realm(scope, cid).is_connected(id)) else { return };
    if let Some(why) = keys_refusal(scope, cid, id).and_then(|why| v8::String::new(scope, why)) {
        rv.set(why.into());
    }
}
// __dom.setRefusal(nid, value, dated) -> why the element can't be `set` to the value (`dated`: given as a date or a
// time): undefined where it can — one that left the page too, in whose place another may have come (keys.rs `SET`) —
// true where that is for its click to say (hit_test.rs `clickRefusal`).
fn set_refusal_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(value) = crate::keys::set_value_arg(scope, args.get(1)) else { return };
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0).filter(|&id| crate::dom::realm(scope, cid).is_connected(id)) else { return };
    let why = match way_of(crate::dom::realm(scope, cid), id, &value, args.get(2).is_true()) {
        Way::Whatever => None,
        Way::Click => return rv.set_bool(true),
        Way::Type => keys_refusal(scope, cid, id),
        // (…which asks its size and place of it too, not its opacity)
        Way::Clear => keys_refusal(scope, cid, id).or_else(|| (!crate::displayed::displayed_but_for_opacity(scope, cid, id)).then_some("is not displayed")),
    };
    if let Some(why) = why.and_then(|why| v8::String::new(scope, why)) {
        rv.set(why.into());
    }
}
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "keysRefusal", keys_refusal_op);
    crate::dom::register(scope, ns, "setRefusal", set_refusal_op);
}
