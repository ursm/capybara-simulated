// The blob URL store (File API §8.3): the blob each blob URL a realm of the isolate made — or took in, a blob: document
// loaded into it — names, with that realm, for whichever realm resolves the URL. A worker isolate, and another window's,
// resolve it through the host's registry, which is also what says whether a revoke anywhere reached it.

use std::collections::HashMap;

use crate::dom::{dom, realm_id, register};

// One entry a URL (§8.3: the blob and the environment that made it), whichever realm revokes it: the realm that made it,
// the Blob, and its bytes object and type, which the engine reads the blob by (`resolve`).
pub(crate) struct Entry {
    realm: i32,
    blob: v8::Global<v8::Object>,
    bytes: v8::Global<v8::Value>,
    ty: String,
}
#[derive(Default)]
pub(crate) struct BlobUrls(HashMap<String, Entry>);

impl BlobUrls {
    // Whether realm `cid` made the blob URL `url` — the entry it resolves to (`entry_key`).
    pub(crate) fn made_by(&self, url: &str, cid: i32) -> bool {
        self.maker(&entry_key(url)) == Some(cid)
    }
    // …the realm that made the URL `key` (`entry_key`), None where none of the isolate's did.
    pub(crate) fn maker(&self, key: &str) -> Option<i32> {
        self.0.get(key).map(|e| e.realm)
    }
    // …of realm `cid` no more: its document went (a frame removed or navigated, its page torn down, a new one begun in
    // its context), and the URLs it made with it (url-lifetime: "Removing an iframe").
    pub(crate) fn forget_realm(&mut self, cid: i32) {
        self.0.retain(|_, e| e.realm != cid);
    }
}

// The store's key for `url` as "resolve a blob URL" looks it up (§8.3.4): the URL serialized with its fragment
// excluded — a fragment names no other resource, a query or a path more does — its text up to a `#` where it is no URL.
pub(crate) fn entry_key(url: &str) -> String {
    crate::url_ops::without_fragment(url)
}
// …and the URL "remove an entry from the blob URL store" names (§8.3.2): serialized whole, its fragment and all — so
// revoking `<url>#frag` removes no entry — itself where it is no URL.
pub(crate) fn revoked_key(url: &str) -> String {
    ada_url::Url::parse(url, None).map_or_else(|_| url.to_owned(), |u| u.href().to_owned())
}
// …for the host: `entry_key`.
pub(crate) fn entry_key_for_ruby(url: String) -> String {
    entry_key(&url)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "blobUrlKey", blob_url_key, context_id);
    register(scope, ns, "blobUrlSet", blob_url_set, context_id);
    register(scope, ns, "blobUrlGet", blob_url_get, context_id);
    register(scope, ns, "blobUrlDelete", blob_url_delete, context_id);
    register(scope, ns, "blobResolve", blob_resolve, context_id);
    register(scope, ns, "navigationBlob", navigation_blob_op, context_id);
    register(scope, ns, "frameNavBlob", frame_nav_blob, context_id);
}

// What a `blob:` URL names, as window `window` knows it: a blob of this isolate's store — while the window's registry, the
// cross-context authority on whether a revoke anywhere reached it, still has it — or of the registry (another of the
// window's contexts made it); `Some(None)` none; None where neither knows it — which the host may, another window of the
// session having made it (browser.rb `partition_blob`). `judge` the realm that resolves it to fetch it ("obtain a blob
// object"), by a context of its storage key alone — a realm of another origin none, as it revokes none (blob_rules.rs
// `usable`); none for the host's read of it for a window it opens, a download, a worker's script.
enum Found {
    Stored(v8::Global<v8::Object>, v8::Global<v8::Value>, String),
    Registered(Option<std::sync::Arc<[u8]>>, String),
}
fn find(scope: &mut v8::PinScope<'_, '_>, window: u64, key: &str, judge: Option<i32>) -> Option<Option<Found>> {
    if let Some(cid) = judge {
        let arena = crate::dom::realm(scope, cid);
        let site = crate::blob_registry::site_of(window, key);
        if !crate::blob_rules::usable_by(arena, cid, key) || !crate::blob_rules::same_partition(arena, cid, site.as_deref()) {
            return Some(None);
        }
    }
    let entry = crate::blob_registry::lookup(window, key);
    if let Some(e) = dom(scope).arena.blob_urls.0.get(key) {
        return Some(entry.map(|_| Found::Stored(e.blob.clone(), e.bytes.clone(), e.ty.clone())));
    }
    entry.map(|(bytes, ty)| Some(Found::Registered(bytes, ty)))
}

// The blob a top-level navigation to `url` begins with, where it is a `blob:` URL (HTML "navigate": the URL's blob URL
// entry, which a revoke after it does not take back) — as the isolate's window knows it (`find`, unjudged: the
// navigable it opens judges it, navigables.rs `new_window`) — `{bytes, type}`, the record the host takes with the plan
// (browser.rb `host_blob`); none for another URL, a blob whose bytes cannot be read, or one neither the isolate nor the
// registry knows (the host's to ask the window that made it: `blob_snapshot`).
pub(crate) fn navigation_blob(scope: &mut v8::PinScope<'_, '_>, url: &str) -> Option<v8::Global<v8::Value>> {
    if !url.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("blob:")) {
        return None;
    }
    let window = crate::blob_registry::window_here(scope)?;
    let found = find(scope, window, &entry_key(url), None)??;
    let (bytes, ty) = found_bytes(scope, found)?;
    let bytes = crate::blob_data::byte_array(scope, bytes);
    let ty = v8::String::new(scope, &ty)?.into();
    let blob = crate::dom::record(scope, &[("bytes", bytes), ("type", ty)]);
    Some(v8::Global::new(scope, v8::Local::<v8::Value>::from(blob)))
}

// __dom.navigationBlob(url) -> `navigation_blob`, null for none: a hyperlink's into a new window of its own isolate,
// which the host opens with it.
fn navigation_blob_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let url = args.get(0).to_rust_string_lossy(scope);
    match navigation_blob(scope, &url) {
        Some(blob) => rv.set(v8::Local::new(scope, blob)),
        None => rv.set_null(),
    }
}
// What a blob `find` found is made of: its bytes and its type — none for a blob whose bytes cannot be read (a picked
// file's gone from the disk) or a registry entry that is only its marker.
fn found_bytes(scope: &mut v8::PinScope<'_, '_>, found: Found) -> Option<(Vec<u8>, String)> {
    match found {
        Found::Stored(_, bytes, ty) => {
            let bytes = v8::Local::new(scope, bytes);
            crate::blob_data::readable(scope, bytes).map(|b| (b, ty))
        }
        Found::Registered(bytes, ty) => Some((bytes?.to_vec(), ty)),
    }
}

// __dom.blobResolve(url, resolving) -> the blob the `blob:` URL `url` names (File API §8.3.4, its fragment no part of it:
// `entry_key`) as the isolate's window knows it (`find`): a Blob of this isolate's store, or `[bytes, type]` of the
// registry's; null for none; undefined where neither knows it. `resolving`: judged by the calling realm (`find`'s
// `judge`).
fn blob_resolve(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(window) = crate::blob_registry::window_here(scope) else { return rv.set_null() };
    let key = entry_key(&args.get(0).to_rust_string_lossy(scope));
    let judge = args.get(1).is_true().then(|| realm_id(scope, &args));
    match find(scope, window, &key, judge) {
        Some(Some(Found::Stored(blob, ..))) => rv.set(v8::Local::new(scope, blob).into()),
        Some(Some(Found::Registered(Some(bytes), ty))) => {
            let bytes = crate::blob_data::byte_array(scope, bytes.to_vec());
            let ty = v8::String::new(scope, &ty).map_or_else(|| v8::undefined(scope).into(), Into::into);
            rv.set(v8::Array::new_with_elements(scope, &[bytes, ty]).into());
        }
        Some(_) => rv.set_null(),
        None => {}
    }
}

// __dom.frameNavBlob(containerNid, url, navigatorRealm) -> whether the navigation of container `containerNid`'s
// navigable to `blob:` URL `url` took its blob as it began (HTML "navigate": the URL's blob URL entry, which a revoke
// after it does not take back; File API "obtain a blob object"), carried as its pending blob (frame_navigation.rs
// `CONTENT_PENDING_BLOB`) — resolved by the realm whose document navigates it, `navigatorRealm`, as the isolate's
// window knows it (`find`): a URL that realm may not resolve an empty document's, one that names no blob none, the
// navigation then loading what such a URL loads — false, none carried, where neither the isolate nor the registry knows
// it (the bindings ask the host: another window of the session may have made it).
fn frame_nav_blob(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(true);
    let Some(container) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let url = args.get(1).to_rust_string_lossy(scope);
    let Some(navigator) = args.get(2).int32_value(scope) else { return };
    let Some(window) = crate::blob_registry::window_here(scope) else { return };
    let key = entry_key(&url);
    // (…a navigator whose realm is gone — a script of a document navigated away since — judges nothing)
    let site = crate::blob_registry::site_of(window, &key);
    let usable = match crate::dom::dom(scope).arena.enter_known(navigator) {
        Some(arena) => crate::blob_rules::usable_by(arena, navigator, &key) && crate::blob_rules::same_partition(arena, navigator, site.as_deref()),
        None => true,
    };
    let blob = if usable {
        match find(scope, window, &key, None) {
            None => {
                crate::frame_navigation::carry_pending_blob(scope, container, None);
                return rv.set_bool(false);
            }
            Some(found) => found.and_then(|found| found_bytes(scope, found)),
        }
    } else {
        Some((Vec::new(), String::new()))
    };
    let blob = blob.map(|(bytes, ty)| (url, bytes, if ty.is_empty() { "text/html".to_owned() } else { ty }));
    crate::frame_navigation::carry_pending_blob(scope, container, blob);
}

// __dom.blobUrlKey(url, revoking) -> `entry_key` — or, `revoking`, `revoked_key` — what the host's registry knows the
// URL by too.
fn blob_url_key(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let key = if args.get(1).is_true() { revoked_key(&url) } else { entry_key(&url) };
    if let Some(key) = v8::String::new(scope, &key) {
        rv.set(key.into());
    }
}

// __dom.blobUrlSet(url, blob, bytes, type): `url` (its fragment excluded) names `blob`, made in the calling realm — its
// bytes object and its type.
fn blob_url_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(blob) = v8::Local::<v8::Object>::try_from(args.get(1)) else { return };
    let url = entry_key(&args.get(0).to_rust_string_lossy(scope));
    let cid = realm_id(scope, &args);
    let (blob, bytes) = (v8::Global::new(scope, blob), v8::Global::new(scope, args.get(2)));
    let ty = args.get(3).to_rust_string_lossy(scope);
    dom(scope).arena.blob_urls.0.insert(url, Entry { realm: cid, blob, bytes, ty });
}

// __dom.blobUrlGet(url) -> the blob `url` resolves to (`entry_key`: its fragment excluded), whichever realm of the
// isolate made it, or undefined for none.
fn blob_url_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let url = entry_key(&args.get(0).to_rust_string_lossy(scope));
    let Some(entry) = dom(scope).arena.blob_urls.0.get(&url) else { return };
    let blob = entry.blob.clone();
    rv.set(v8::Local::new(scope, blob).into());
}

// __dom.blobUrlDelete(url): `url` names no blob any more — revoked (the origin's check the bindings', before), or
// dropped as another window revoked it — whichever realm made it. Matched as it is, its fragment and all: revoking
// `<url>#frag` removes no entry (`revoked_key`).
fn blob_url_delete(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let url = revoked_key(&args.get(0).to_rust_string_lossy(scope));
    dom(scope).arena.blob_urls.0.remove(&url);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blob_url_resolves_without_its_fragment_and_is_revoked_whole() {
        assert_eq!(entry_key("blob:http://a.test/u#x"), "blob:http://a.test/u");
        assert_eq!(entry_key("blob:http://a.test/u?q"), "blob:http://a.test/u?q");
        assert_eq!(entry_key("BLOB:http://a.test/u"), "blob:http://a.test/u");
        assert_eq!(entry_key("not a url#x"), "not a url");
        assert_eq!(revoked_key("BLOB:http://a.test/u#x"), "blob:http://a.test/u#x");
        assert_eq!(revoked_key("not a url#x"), "not a url#x");
    }
}
