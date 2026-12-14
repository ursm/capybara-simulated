// The host side of the blob URL store (File API §8.3): what a window's contexts — its realms and its workers, each an
// isolate of its own or not — know of the blob URLs any of them made, so one resolves a URL another made and a revoke
// in any reaches them all. One registry for the process, by window (`window_new`): a URL's entry is the blob's bytes —
// none where no other context could resolve it yet, the entry then only the marker a revoke anywhere clears, its bytes
// filled in as one comes to (a worker made: `markers` / `fill`) — its type, and the context that made it (a worker's
// `w:<handle>`, a realm's `r:<id>`), which revokes it as it goes, and its storage partition — its maker's top-level
// site, from which alone another window of its session resolves or revokes it (`partition`); or a copy of a blob:
// document's, which the window's next page lets go of. The isolate's own store (blob_urls.rs) holds the blob.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use crate::blob_urls::entry_key;
use crate::dom::register;

struct Entry {
    bytes: Option<Arc<[u8]>>,
    ty: String,
    // (…none for a copy: a blob: document's, booted here)
    owner: Option<String>,
    // (…none for a copy too, which keeps the partition of the URL it copies)
    site: Option<String>,
}

// (…each window's entries, and the session — the Capybara session's storage partition — it belongs to: another
// window's URL is resolved or revoked across that session's windows alone, never another session's)
type Windows = HashMap<u64, HashMap<String, Entry>>;
static REGISTRY: LazyLock<Mutex<Windows>> = LazyLock::new(Default::default);
static SESSIONS: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(Default::default);
fn session_of(window: u64) -> Option<u64> {
    SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).get(&window).copied()
}

fn lock() -> MutexGuard<'static, Windows> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
}

// What the blob URL `key` (its `entry_key`) resolves to in window `window`'s registry: its bytes (none where the entry holds
// none) and its type — none for no entry (revoked, here or in another context, or never made).
pub(crate) fn lookup(window: u64, key: &str) -> Option<(Option<Arc<[u8]>>, String)> {
    lock().get(&window).and_then(|e| e.get(key)).map(|e| (e.bytes.clone(), e.ty.clone()))
}
// …and its storage partition: its maker's top-level site, none for no entry or one it keeps none of (a copy).
pub(crate) fn site_of(window: u64, key: &str) -> Option<String> {
    lock().get(&window).and_then(|e| e.get(key)).and_then(|e| e.site.clone())
}

// A new window's registry, the process's, never one a window before had — of the session `session`.
pub(crate) fn window_new(session: u64) -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let window = LAST.fetch_add(1, Ordering::Relaxed) + 1;
    SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).insert(window, session);
    window
}
// …its every entry gone (the window reset or disposed).
pub(crate) fn clear(window: u64) {
    lock().remove(&window);
}
// …and the window itself, disposed: its entries and the session it was of.
pub(crate) fn window_dispose(window: u64) {
    clear(window);
    SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).remove(&window);
}
// …the URL `url` named whole — its fragment and all (`revoked_key`'s, as the bindings key a revoke) — no more.
pub(crate) fn delete(window: u64, url: magnus::RString) {
    let url = url_text(url);
    if let Some(entries) = lock().get_mut(&window) {
        entries.remove(&url);
    }
}
// …every URL the context `owner` made revoked, as it goes (a worker terminated, a realm's document gone) — those URLs.
pub(crate) fn revoke_owner(window: u64, owner: magnus::RString) -> Vec<String> {
    let owner = url_text(owner);
    let mut reg = lock();
    let Some(entries) = reg.get_mut(&window) else { return Vec::new() };
    let urls: Vec<String> = entries.iter().filter(|(_, e)| e.owner.as_deref() == Some(&owner)).map(|(u, _)| u.clone()).collect();
    for url in &urls {
        entries.remove(url);
    }
    urls
}
// …a blob: document's bytes and type, booted as the window's document: resolvable from it as it loads — its own
// fetches of itself — a copy, which the window's next page lets go of (`forget_copies`), whose owner's revoke, where
// a context of the window had made the URL, is not this document's.
pub(crate) fn copy(window: u64, url: magnus::RString, bytes: magnus::RString, ty: magnus::RString) {
    // SAFETY: copied at once, before anything could run Ruby code that moves or frees it.
    let bytes: Arc<[u8]> = unsafe { bytes.as_slice() }.into();
    let (url, ty) = (entry_key(&url_text(url)), url_text(ty));
    lock().entry(window).or_default().insert(url, Entry { bytes: Some(bytes), ty, owner: None, site: None });
}
// …the copies let go of.
pub(crate) fn forget_copies(window: u64) {
    if let Some(entries) = lock().get_mut(&window) {
        entries.retain(|_, e| e.owner.is_some());
    }
}
// …what the URL resolves to, as the host reads it (a worker's script, another window's blob): its bytes and its type —
// or nil for none, or for an entry that holds no bytes (its maker's isolate alone has them).
pub(crate) fn get_for_ruby(ruby: &magnus::Ruby, window: u64, url: magnus::RString) -> Option<(magnus::RString, String)> {
    let url = entry_key(&url_text(url));
    let (bytes, ty) = lock().get(&window)?.get(&url).and_then(|e| Some((e.bytes.clone()?, e.ty.clone())))?;
    Some((ruby.str_from_slice(&bytes), ty))
}

// …the window of window `asker`'s session whose context made the URL `url` resolves to (`entry_key`: its fragment aside)
// and its storage partition: none of one revoked, never made, a copy alone, or another session's.
fn partition(asker: u64, url: &str) -> Option<(u64, String)> {
    let (url, session) = (entry_key(url), session_of(asker));
    lock().iter().filter(|(w, _)| session_of(**w) == session).find_map(|(&window, entries)| {
        entries.get(&url).and_then(|e| e.site.clone()).map(|site| (window, site))
    })
}
// …that window, as the host asks (nil for none).
pub(crate) fn maker(asker: u64, url: magnus::RString) -> Option<u64> {
    partition(asker, &url_text(url)).map(|(window, _)| window)
}
// …that window, where its context is of the storage partition `site`, a context of window `asker`'s — the top-level
// site the two are under (File API "check for same-partition blob URL usage"): nil for none, and for another
// partition's.
pub(crate) fn maker_in_partition(asker: u64, url: magnus::RString, site: magnus::RString) -> Option<u64> {
    partition(asker, &url_text(url)).filter(|(_, made_in)| *made_in == url_text(site)).map(|(window, _)| window)
}
// …whether the URL is one of another storage partition than `site`: not one no context is known to have made.
pub(crate) fn cross_partition(asker: u64, url: magnus::RString, site: magnus::RString) -> bool {
    partition(asker, &url_text(url)).is_some_and(|(_, made_in)| made_in != url_text(site))
}
// …and what it resolves to for a worker of window `asker`, of the storage partition `site` and at `worker_url`: the
// bytes and the type its maker entered — by a worker of the URL's own origin (blob_rules.rs `usable`) — nil for none.
pub(crate) fn get_for_worker(ruby: &magnus::Ruby, asker: u64, url: magnus::RString, site: magnus::RString, worker_url: magnus::RString) -> Option<(magnus::RString, String)> {
    let here = ada_url::Url::parse(url_text(worker_url), None).map(|u| u.origin().to_owned()).unwrap_or_default();
    let maker = maker_in_partition(asker, url, site).filter(|_| crate::blob_rules::usable(&url_text(url), &here, || true))?;
    get_for_ruby(ruby, maker, url)
}
// …a revoke of the URL from a context of window `asker` whose storage partition is `site` (File API §8.3.2
// `revokeObjectURL`: "if url's blob URL entry's environment's partition is not the current settings object's, return"):
// whether it goes through — none of another partition's — and the window whose context made the URL, its entry to drop
// there too (nil for none: revoked already, never made, a copy alone, another session's).
pub(crate) fn revoke_partitioned(asker: u64, url: magnus::RString, site: magnus::RString) -> (bool, Option<u64>) {
    match partition(asker, &url_text(url)) {
        Some((maker, made_in)) => (made_in == url_text(site), Some(maker)),
        None => (true, None),
    }
}
fn url_text(s: magnus::RString) -> String {
    // SAFETY: copied at once, before anything could run Ruby code that moves or frees it.
    String::from_utf8_lossy(unsafe { s.as_slice() }).into_owned()
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "blobRegistrySet", set_op, context_id);
    register(scope, ns, "blobRegistryMarkers", markers_op, context_id);
    register(scope, ns, "blobRegistryFill", fill_op, context_id);
    register(scope, ns, "setBlobWindow", set_window_op, context_id);
}

// The window the calling isolate is of, whose registry its contexts' blob URLs go in (`setBlobWindow`).
pub(crate) fn window_here(scope: &mut v8::PinScope<'_, '_>) -> Option<u64> {
    crate::dom::dom(scope).arena.blob_window
}
// __dom.setBlobWindow(window): the isolate's window's registry the one of number `window` (Browser#blob_window) — a
// page's, as its realm is made (v8_runtime.rb `init_page_realm`), before any document of it, and a worker's, its maker's
// window's, as it is built (`build_worker`).
fn set_window_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let window = args.get(0).is_number().then(|| args.get(0).number_value(scope)).flatten().filter(|w| *w >= 0.0).map(|w| w as u64);
    crate::dom::dom(scope).arena.blob_window = window;
}

// __dom.blobRegistrySet(url, bytes, type, owner): the blob URL `url` a context of the isolate's window made — its
// blob's bytes (null: none, the entry only its marker), its type, the context (`w:<handle>` / `r:<id>`) and its storage
// partition, the calling realm's (blob_rules.rs `partition_site`) — entered, taking it over from any entry it had.
fn set_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(window) = window_here(scope) else { return };
    let url = args.get(0).to_rust_string_lossy(scope);
    // (…a view's, which is read: blob.js `registryBytes` has a blob's read already, or left the entry its marker)
    let bytes = (!args.get(1).is_null_or_undefined()).then(|| crate::blob_data::bytes_arg(scope, args.get(1)).unwrap_or_default().into());
    let ty = args.get(2).to_rust_string_lossy(scope);
    let owner = Some(args.get(3).to_rust_string_lossy(scope));
    let cid = crate::dom::realm_id(scope, &args);
    let site = Some(crate::blob_rules::partition_site(crate::dom::realm(scope, cid), cid));
    lock().entry(window).or_default().insert(url, Entry { bytes, ty, owner, site });
}

// __dom.blobRegistryMarkers() -> the URLs of the isolate's window's registry whose entries hold no bytes: made before
// any other context could resolve them, which one now may (a worker made).
fn markers_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(window) = window_here(scope) else { return };
    let urls: Vec<String> = lock().get(&window).map(|e| e.iter().filter(|(_, e)| e.bytes.is_none()).map(|(u, _)| u.clone()).collect()).unwrap_or_default();
    let items: Vec<v8::Local<v8::Value>> = urls.iter().filter_map(|u| v8::String::new(scope, u)).map(Into::into).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.blobRegistryFill(url, bytes): the marker `url` names in the isolate's window's registry given its blob's bytes
// — its type and its owner as they are; nothing where it is no marker any more.
fn fill_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(window) = window_here(scope) else { return };
    let url = args.get(0).to_rust_string_lossy(scope);
    let bytes: Arc<[u8]> = crate::blob_data::bytes_arg(scope, args.get(1)).unwrap_or_default().into();
    if let Some(entry) = lock().get_mut(&window).and_then(|e| e.get_mut(&url)).filter(|e| e.bytes.is_none()) {
        entry.bytes = Some(bytes);
    }
}
