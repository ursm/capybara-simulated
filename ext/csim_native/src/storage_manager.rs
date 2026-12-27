// The Storage Standard's usage of a storage shelf (§4): how much its storage key's IndexedDB databases, caches and
// localStorage hold in the session — a rough estimate, as the standard has it, of the bytes their keys and values take,
// the same for the same writes on every machine. (Chrome's counts no localStorage, Firefox's does, and so does the
// standard: localStorage is of the shelf.)

use crate::dom::{realm_id, register};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "storageUsage", usage_op);
}

// __dom.storageUsage(partition) -> the usage of the calling realm's shelf in the session's `partition` — null where it has
// none, its origin opaque ("obtain a local storage shelf": failure).
fn usage_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let partition = args.get(0).integer_value(scope).unwrap_or(0) as u64;
    let realm = realm_id(scope);
    let arena = &mut crate::dom::dom(scope).arena;
    let Some(key) = crate::realm_location::storage_key(arena, realm).filter(|(_, origin)| !crate::realm_location::is_opaque_origin_key(origin)) else {
        return rv.set_null();
    };
    let text = crate::realm_location::storage_key_text(arena, realm);
    let local = crate::window_mail::local_storage(partition).map_or(0, |shed| crate::storage_areas::usage(shed, key));
    let used = crate::idb_databases::usage(partition, &text) + crate::cache_storage::usage(partition, &text) + local;
    rv.set_double(used as f64);
}
