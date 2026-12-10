// HTMLOptionsCollection's tree changes (HTML §2.6.4) a select's list of options (validity.rs `list_of_options`) makes
// itself: blank options appended — the `length` setter's, and the padding an indexed setter puts before its option —
// at once, one DocumentFragment of them as HTML says (one mutation record, not one per option), and options removed
// from the list. What an option a page hands over goes through — an `add()`'s, an indexed setter's — is the bindings'
// pre-insertion (its adoption and checks), with the place these steps answer.

use crate::dom::{nid_arg, realm, realm_id, NodeId};

// The most blank options one change appends — an indexed write's padding, which HTML does not bound: to an index near
// 2^32 it would hang (Chrome refuses one past about as many, Firefox throws). (The `length` setter's own bound is on the
// value it is given, the bindings'.)
const PAD_LIMIT: u32 = 100_000;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "optionsPlace", options_place, context_id);
    crate::dom::register(scope, ns, "optionsAddReference", options_add_reference, context_id);
    crate::dom::register(scope, ns, "optionsRemove", options_remove, context_id);
    crate::dom::register(scope, ns, "optionsSetLength", options_set_length, context_id);
}

// __dom.optionsPlace(select, index, steps) -> [place, changes…]: HTML "setting a new indexed property value" of the
// select's options collection to an option: the list padded with new blank options — HTML elements of the select's node
// document, made by the calling realm's code, appended at once — up to `index`, and the place the option goes: the
// index-th option, which it replaces, or none (null), the select it is appended to. Nothing where the padding is more
// than `PAD_LIMIT`.
fn options_place(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(select) = nid_arg(scope, &args, 0) else { return };
    let index = args.get(1).uint32_value(scope).unwrap_or(0);
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(2)) else { return };
    let Some(cid) = crate::dom::dom(scope).arena.get(select).map(|n| n.realm) else { return };
    let options = realm(scope, cid).list_of_options(select);
    let Some(count) = index.checked_sub(options.len() as u32) else {
        if let Some(out) = crate::tables::answer(scope, cid, Some(options[index as usize]), &[]) {
            rv.set(out);
        }
        return;
    };
    let change = if count == 0 { None } else { Some(pad(scope, &args, select, count, steps)) };
    if let Some(out) = match change {
        None => crate::tables::answer(scope, cid, None, &[]),
        Some(change) => change.and_then(|change| crate::tables::answer(scope, cid, None, &[change])),
    } {
        rv.set(out);
    }
}
// (…a padding of `count` blank options appended to the select at once — none for more than `PAD_LIMIT` — as one change)
fn pad<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    select: NodeId,
    count: u32,
    steps: v8::Local<'_, v8::Array>,
) -> Option<crate::mutation::Change> {
    if count == 0 || count > PAD_LIMIT {
        return None;
    }
    let caller = realm_id(scope, args);
    let cid = crate::dom::dom(scope).arena.get(select).map(|n| n.realm)?;
    let (mut made, mut held) = (Vec::new(), Vec::new());
    for _ in 0..count {
        let (option, handle) = crate::editing::make_element(scope, cid, caller, select, "option");
        made.push(option);
        held.push(handle);
    }
    let change = crate::mutation::insert(scope, cid, caller, select, &made, None, steps);
    drop(held);
    change
}

// __dom.optionsRemove(select, from, to, steps) -> [null, changes…]: the options of the select's list at `from`..`to`
// removed from their parents, the last first (the `length` setter's shrinking: each its own removal) — `remove(index)`'s
// and a null indexed write's one, `to` `from` + 1; none out of range.
fn options_remove(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(select) = nid_arg(scope, &args, 0) else { return };
    let from = args.get(1).uint32_value(scope).unwrap_or(u32::MAX) as usize;
    let to = args.get(2).uint32_value(scope).unwrap_or(0) as usize;
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(3)) else { return };
    if let Some(out) = remove(scope, &args, select, from, to, steps) {
        rv.set(out);
    }
}
fn remove<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    select: NodeId,
    from: usize,
    to: usize,
    steps: v8::Local<'_, v8::Array>,
) -> Option<v8::Local<'s, v8::Value>> {
    let caller = realm_id(scope, args);
    let cid = crate::dom::dom(scope).arena.get(select).map(|n| n.realm)?;
    let options: Vec<NodeId> = realm(scope, cid).list_of_options(select);
    let gone: Vec<NodeId> = options.get(from..to.min(options.len())).map(<[NodeId]>::to_vec).unwrap_or_default();
    let mut changes = Vec::new();
    for &option in gone.iter().rev() {
        changes.push(crate::mutation::remove(scope, cid, caller, option, steps)?);
    }
    crate::tables::answer(scope, cid, None, &changes)
}

// __dom.optionsSetLength(select, length, steps) -> [null, changes…]: HTMLOptionsCollection's `length` set — the list
// grown by blank options appended where `length` is no more than `PAD_LIMIT` (a greater one changes nothing), or shrunk
// by the options past it removed, the last first; nothing where it is that long already.
fn options_set_length(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(select) = nid_arg(scope, &args, 0) else { return };
    let length = args.get(1).uint32_value(scope).unwrap_or(0);
    let Ok(steps) = v8::Local::<v8::Array>::try_from(args.get(2)) else { return };
    let Some(cid) = crate::dom::dom(scope).arena.get(select).map(|n| n.realm) else { return };
    let current = realm(scope, cid).list_of_options(select).len();
    let out = match (length as usize).cmp(&current) {
        std::cmp::Ordering::Greater if length <= PAD_LIMIT => {
            pad(scope, &args, select, length - current as u32, steps).and_then(|change| crate::tables::answer(scope, cid, None, &[change]))
        }
        std::cmp::Ordering::Less => remove(scope, &args, select, length as usize, current, steps),
        _ => None,
    };
    if let Some(out) = out {
        rv.set(out);
    }
}

// What `optionsAddReference` answers instead of a place: `before` an element outside the select (the caller's
// NotFoundError), or the option itself (it stays where it is).
const ADD_NOT_FOUND: i32 = -1;
const ADD_IN_PLACE: i32 = 0;
// __dom.optionsAddReference(select, element, before) -> the reference child HTMLOptionsCollection's `add(element,
// before)` inserts `element` before, in that child's parent (the optgroup of a nested option) — `before` an index into
// the list of options, or an element of the select's — or null, the select it is appended to: `before` none or an
// index out of range; `ADD_NOT_FOUND` or `ADD_IN_PLACE`.
fn options_add_reference(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(select) = nid_arg(scope, &args, 0) else { return };
    let element = crate::node_handle::nid_of(scope, args.get(1));
    let before = args.get(2);
    let reference = if before.is_number() {
        let index = before.int32_value(scope).unwrap_or(-1);
        usize::try_from(index).ok().and_then(|i| crate::dom::dom(scope).arena.list_of_options(select).get(i).copied())
    } else if before.is_null_or_undefined() {
        None
    } else {
        let node = crate::node_handle::nid_of(scope, before);
        let arena = &crate::dom::dom(scope).arena;
        let Some(node) = node.filter(|&n| n != select && crate::ranges::contains(arena, select, n)) else {
            return rv.set_int32(ADD_NOT_FOUND);
        };
        if Some(node) == element {
            return rv.set_int32(ADD_IN_PLACE);
        }
        Some(node)
    };
    rv.set(crate::dom::node_value(scope, reference));
}
