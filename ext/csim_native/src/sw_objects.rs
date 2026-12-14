// What a realm's Service Worker objects — its `navigator.serviceWorker`, its registrations and ServiceWorkers, a service
// worker's Clients — read and set of their session's registry (sw_registry.rs), which a realm reads itself, whichever
// thread its isolate runs on: each of the storage key of its environment, its document's origin and its top-level
// traversable's site (blob_rules.rs `partition_site`), a worker's its owner's.

use crate::dom::{realm, realm_id, register};
use crate::subresource_obtain::text;
use crate::sw_registry as registry;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "setServiceWorkerRegistry", set_registry_op, context_id);
    register(scope, ns, "swRegistrations", registrations_op, context_id);
    register(scope, ns, "swMatchRegistration", match_registration_op, context_id);
    register(scope, ns, "swVersions", versions_op, context_id);
    register(scope, ns, "swWorker", worker_op, context_id);
    register(scope, ns, "swRegistrationSettings", registration_settings_op, context_id);
    register(scope, ns, "swSetNavigationPreload", set_navigation_preload_op, context_id);
    register(scope, ns, "swClient", client_op, context_id);
    register(scope, ns, "swMatchClients", match_clients_op, context_id);
}

// __dom.setServiceWorkerRegistry(partition) — the registry of the isolate's session (`sw_partition_new`), the host's to
// say.
fn set_registry_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let partition = args.get(0).number_value(scope).map_or(0, |n| n as u64);
    crate::dom::dom(scope).arena.sw_registry = partition;
}

// The calling realm's storage key in its session's registry, `(partition, top-level site, origin)`.
fn storage_key(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> (u64, String, String) {
    let arena = realm(scope, cid);
    (arena.sw_registry, crate::blob_rules::partition_site(arena, cid), arena.location.origin().to_owned())
}
// A number the bindings name a registration or a worker by.
fn number(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> u32 {
    args.get(0).uint32_value(scope).unwrap_or(0)
}
fn array<'s>(scope: &mut v8::PinScope<'s, '_>, items: &[v8::Local<'s, v8::Value>]) -> v8::Local<'s, v8::Value> {
    v8::Array::new_with_elements(scope, items).into()
}
fn registration_value<'s>(scope: &mut v8::PinScope<'s, '_>, (id, at): (u32, String)) -> v8::Local<'s, v8::Value> {
    let items = [v8::Integer::new_from_unsigned(scope, id).into(), text(scope, &at)];
    array(scope, &items)
}

// __dom.swRegistrations() -> the registration map as the calling realm's storage key has it, `[id, scope]` of each, in the
// order made.
fn registrations_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let (partition, site, origin) = storage_key(scope, cid);
    let found: Vec<_> = registry::registrations_of(partition, &site, &origin).into_iter().map(|r| registration_value(scope, r)).collect();
    rv.set(array(scope, &found));
}
// __dom.swMatchRegistration(url) -> `[id, scope]` of the one of them `url` matches (Match Service Worker Registration),
// undefined for none.
fn match_registration_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let cid = realm_id(scope, &args);
    let (partition, site, origin) = storage_key(scope, cid);
    if let Some(found) = registry::match_registration(partition, &site, &origin, &url) {
        rv.set(registration_value(scope, found));
    }
}
// __dom.swVersions(id) -> the registration `id`'s versions, `[installing, waiting, active]`, each a worker's handle or 0.
fn versions_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = number(scope, &args);
    let cid = realm_id(scope, &args);
    let (installing, waiting, active) = registry::versions(realm(scope, cid).sw_registry, id);
    let items = [installing, waiting, active].map(|h| v8::Integer::new_from_unsigned(scope, h.unwrap_or(0)).into());
    rv.set(array(scope, &items));
}
// __dom.swWorker(handle) -> `[script URL, state]` of the service worker `handle`, undefined for one the registry has let go.
fn worker_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let handle = number(scope, &args);
    let cid = realm_id(scope, &args);
    if let Some((url, _, state, _)) = registry::worker(realm(scope, cid).sw_registry, handle) {
        let items = [text(scope, &url), text(scope, &state)];
        rv.set(array(scope, &items));
    }
}
// __dom.swRegistrationSettings(id) -> what an object of the registration `id` reads of it, the map's or not: `[updateViaCache
// mode (undefined before a job committed one), preload enabled, preload header value]`, undefined for none of the session's.
fn registration_settings_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = number(scope, &args);
    let cid = realm_id(scope, &args);
    if let Some((update_via_cache, enabled, header)) = registry::registration_settings(realm(scope, cid).sw_registry, id) {
        let items = [
            match update_via_cache {
                Some(mode) => text(scope, &mode),
                None => v8::undefined(scope).into(),
            },
            v8::Boolean::new(scope, enabled).into(),
            text(scope, &header),
        ];
        rv.set(array(scope, &items));
    }
}
// __dom.swSetNavigationPreload(id, enabled, header) — its navigation preload state set, what is null left as it is.
fn set_navigation_preload_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = number(scope, &args);
    let enabled = (!args.get(1).is_null()).then(|| args.get(1).is_true());
    let header = (!args.get(2).is_null()).then(|| args.get(2).to_rust_string_lossy(scope));
    let cid = realm_id(scope, &args);
    registry::set_navigation_preload(realm(scope, cid).sw_registry, id, enabled, header);
}

// The calling realm, a service worker's global, as its Clients are asked of: `(partition, its handle, its origin)`.
fn service_worker(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> (u64, u32, String) {
    let arena = realm(scope, cid);
    let handle = arena.realm_state(cid).map_or(0, |s| s.identity.worker_handle());
    (arena.sw_registry, handle, arena.location.origin().to_owned())
}
fn client_value<'s>(scope: &mut v8::PinScope<'s, '_>, c: &registry::ClientSeen) -> v8::Local<'s, v8::Value> {
    let items = [
        text(scope, &c.id),
        text(scope, &c.url),
        text(scope, &c.kind),
        text(scope, &c.frame_type),
        v8::Boolean::new(scope, c.controlled).into(),
        v8::Boolean::new(scope, c.focused).into(),
        v8::Boolean::new(scope, c.ready).into(),
    ];
    array(scope, &items)
}
// __dom.swClient(id) -> the client `id` as the calling service worker sees it (`ClientSeen`), `[id, url, type, frame type,
// controlled by it, focused, execution ready]`; undefined where it is none, or of another storage key.
fn client_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = args.get(0).to_rust_string_lossy(scope);
    let cid = realm_id(scope, &args);
    let (partition, handle, origin) = service_worker(scope, cid);
    if let Some(client) = registry::client(partition, handle, &origin, &id) {
        rv.set(client_value(scope, &client));
    }
}
// __dom.swMatchClients(includeUncontrolled, type) -> Clients.matchAll()'s, each as `swClient`'s.
fn match_clients_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let include_uncontrolled = args.get(0).is_true();
    let kind = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope, &args);
    let (partition, handle, origin) = service_worker(scope, cid);
    let clients: Vec<_> = registry::match_clients(partition, handle, &origin, include_uncontrolled, &kind).iter().map(|c| client_value(scope, c)).collect();
    rv.set(array(scope, &clients));
}
