//! A window's child navigables as its own properties — `'0' in window`, `Object.keys(window)` (HTML's WindowProxy
//! [[GetOwnProperty]] and [[OwnPropertyKeys]]) — on a realm's global itself, which its scripts have for its WindowProxy.
//! Each index there is a native data property of the global's, enumerable and read-only, whose value is the window of the
//! navigable of that place as it is read; the indices are brought in line as a frame of the window's document comes or
//! goes (`reflect`). An element of the global's, that costs the read of a name nothing, nor a page with no frame anything
//! — an interceptor for them would be asked about names too.
//!
//! (A bounded gap: the properties are ordinary configurable ones of an ordinary object, so a script's `delete
//! window[0]` takes one away, `defineProperty` replaces it and `window[7] = x` sets one past the last, where a
//! WindowProxy refuses all three — until the window's next frame comes or goes, which writes them all again. Not
//! configurable, they would refuse, but V8 lets nothing take such a property off again, its own API neither: a frame's
//! index would outlive it. What a WindowProxy does takes an indexed property handler on the template the global is made
//! of, in the snapshot every realm comes of: rusty_racer's to give, with the external references of its callbacks.)

use crate::dom::{NodeId, RealmArena, dom, realm, realm_id};

#[derive(Default)]
pub(crate) struct WindowIndices {
    // What answers the window of the child navigable of an index, the bindings' (dom-nodes.js `childNavigableWindow`).
    item: Option<v8::Global<v8::Function>>,
    // How many indices its global has.
    shown: u32,
}

impl RealmArena {
    fn child_navigable_count(&self, cid: i32) -> u32 {
        self.realm_document(cid).map_or(0, |doc| self.child_navigable_containers(doc, usize::MAX).len() as u32)
    }
}

// __dom.windowIndices(item) — this realm's global shows its document's child navigables, `item(index)` the window of one.
fn window_indices(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(item) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let item = v8::Global::new(scope, item);
    let cid = realm_id(scope);
    if let Some(state) = realm(scope, cid).realm_state_mut(cid) {
        state.window_indices = WindowIndices { item: Some(item), shown: 0 };
    }
}

// The window of the document `node` is in has a frame more, or one fewer, perhaps: its indices are as many as those.
pub(crate) fn reflect(scope: &mut v8::PinScope<'_, '_>, node: NodeId) {
    let d = dom(scope);
    let Some(cid) = d.arena.get(node).map(|n| n.realm) else { return };
    let Some(shown) = d.arena.realm_state(cid).map(|s| s.window_indices.shown) else { return };
    let count = d.arena.child_navigable_count(cid);
    if count == shown {
        return;
    }
    let Some(context) = d.realm_contexts.get(&cid).cloned() else { return };
    let Some(state) = d.arena.realm_state_mut(cid) else { return };
    let Some(item) = state.window_indices.item.clone() else { return };
    state.window_indices.shown = count;
    let context = v8::Local::new(scope, context);
    let item = v8::Local::new(scope, item);
    let scope = &mut v8::ContextScope::new(scope, context);
    // (…a global its page made non-extensible, or an index of it non-configurable, refuses: not the frame's insertion)
    v8::tc_scope!(let scope, scope);
    let global = context.global(scope);
    for index in count..shown {
        global.delete_index(scope, index);
    }
    for index in 0..count {
        let name = v8::Integer::new_from_unsigned(scope, index).to_string(scope);
        if let Some(name) = name {
            let property = v8::AccessorConfiguration::new(window_at).data(item.into()).property_attribute(v8::PropertyAttribute::READ_ONLY);
            global.set_accessor_with_configuration(scope, name.into(), property);
        }
    }
}

fn window_at<'s>(scope: &mut v8::PinScope<'s, '_>, name: v8::Local<'s, v8::Name>, args: v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<v8::Value>) {
    let Ok(item) = v8::Local::<v8::Function>::try_from(args.data()) else { return };
    let undefined = v8::undefined(scope).into();
    let Some(index) = name.to_number(scope) else { return };
    // (…none for one whose frame is on its way out)
    if let Some(window) = item.call(scope, undefined, &[index.into()]).filter(|w| !w.is_null()) {
        rv.set(window);
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "windowIndices", window_indices);
}
