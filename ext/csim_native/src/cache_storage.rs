// Cache Storage (Service Workers §5.4-5.5): per storage key — a driver session's partition, and the storage key the
// bindings name (realm_location.rs `storage_key`: top-level site and origin) — a name-to-cache map in creation order, each cache a list of
// request-response entries in stored order. One registry for the process, so every window and worker of a session reads
// the same caches, and a page reloaded finds what the last one stored. A cache outlives its name: a Cache object stays
// bound to the cache it opened after `delete()` unmaps the name, and the name opened again is a new cache — so a cache
// unmapped stays until its session's storage is cleared (no Cache object's lifetime is tracked here: a bounded leak, of
// one session), and cache numbers are the process's, never one a cache of a session before had.
//
// The requests' matching is cache_matching.rs's, over the entries as they are stored. What the bindings keep is the
// objects: the requests (each stored as the metadata they rebuild one from) and the responses (as their wire form),
// both opaque here.

use std::collections::HashMap;
use rustc_hash::FxHashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

use crate::cache_matching::{has_duplicate, query, Entry};
use crate::dom::{register, utf16_arg, utf16_value};

// A stored entry: its number, the request as the matcher reads it, the request's metadata and the response's wire form
// as the bindings gave them.
struct Stored {
    id: u32,
    request: Entry,
    meta: String,
    response: String,
    // (…the bytes the response takes, its body's its own and not its wire form's)
    size: usize,
}
impl AsRef<Entry> for Stored {
    fn as_ref(&self) -> &Entry {
        &self.request
    }
}

#[derive(Default)]
struct Cache {
    last_entry: u32,
    entries: Vec<Stored>,
}

// A storage key's caches: the names mapped (DOMStrings, a lone surrogate kept), in the order each was created, and
// every cache by its number, mapped or not.
#[derive(Default)]
struct StorageKeyCaches {
    names: Vec<(Vec<u16>, u32)>,
    caches: FxHashMap<u32, Cache>,
}

static REGISTRY: LazyLock<Mutex<HashMap<(u64, String), StorageKeyCaches>>> = LazyLock::new(Default::default);
static LAST_CACHE: AtomicU32 = AtomicU32::new(0);

fn lock() -> MutexGuard<'static, HashMap<(u64, String), StorageKeyCaches>> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
}

// A session's caches deleted (its storage cleared).
pub(crate) fn clear(partition: u64) {
    lock().retain(|(p, _), _| *p != partition);
}

// The bytes the caches of a storage key's hold, their names' and their entries' (storage_manager.rs) — a cache unmapped, whose
// name is gone, none of them.
pub(crate) fn usage(partition: u64, storage: &str) -> usize {
    let reg = lock();
    let Some(caches) = reg.get(&(partition, storage.to_owned())) else { return 0 };
    caches
        .names
        .iter()
        .map(|(name, id)| 2 * name.len() + caches.caches.get(id).map_or(0, |c| c.entries.iter().map(|e| e.meta.len() + e.size).sum()))
        .sum()
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "cacheOpen", open_op);
    register(scope, ns, "cacheHas", has_op);
    register(scope, ns, "cacheDelete", delete_op);
    register(scope, ns, "cacheNames", names_op);
    register(scope, ns, "cacheMatch", match_op);
    register(scope, ns, "cacheMatchNamed", match_named_op);
    register(scope, ns, "cacheMatchAll", match_all_op);
    register(scope, ns, "cacheKeys", keys_op);
    register(scope, ns, "cachePutAll", put_all_op);
    register(scope, ns, "cacheRemove", remove_op);
}

// What the first two arguments name: the session's partition and the storage key.
fn key(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> (u64, String) {
    (args.get(0).integer_value(scope).unwrap_or(0) as u64, args.get(1).to_rust_string_lossy(scope))
}
fn u32_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> u32 {
    args.get(i).uint32_value(scope).unwrap_or(0)
}

// __dom.cacheOpen(partition, origin, name) -> the number of the cache `name` maps to — a new one where it maps none.
fn open_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = key(scope, &args);
    let name = utf16_arg(scope, args.get(2));
    let mut reg = lock();
    let caches = reg.entry(key).or_default();
    let id = match caches.names.iter().find(|(n, _)| *n == name) {
        Some(&(_, id)) => id,
        None => {
            let id = LAST_CACHE.fetch_add(1, Ordering::Relaxed) + 1;
            caches.names.push((name, id));
            caches.caches.insert(id, Cache::default());
            id
        }
    };
    rv.set_uint32(id);
}

// __dom.cacheHas(partition, origin, name) -> whether `name` maps a cache.
fn has_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = key(scope, &args);
    let name = utf16_arg(scope, args.get(2));
    rv.set_bool(lock().get(&key).is_some_and(|s| s.names.iter().any(|(n, _)| *n == name)));
}

// __dom.cacheDelete(partition, origin, name) -> whether `name` mapped a cache, which it maps no more (the cache stays
// for the Cache objects bound to it).
fn delete_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = key(scope, &args);
    let name = utf16_arg(scope, args.get(2));
    let mut reg = lock();
    let Some(caches) = reg.get_mut(&key) else { return rv.set_bool(false) };
    let before = caches.names.len();
    caches.names.retain(|(n, _)| *n != name);
    rv.set_bool(caches.names.len() != before);
}

// __dom.cacheNames(partition, origin) -> the names mapped, in the order each was created.
fn names_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = key(scope, &args);
    let names: Vec<Vec<u16>> = lock().get(&key).map(|c| c.names.iter().map(|(name, _)| name.clone()).collect()).unwrap_or_default();
    let names: Vec<v8::Local<v8::Value>> = names.iter().map(|name| utf16_value(scope, name)).collect();
    rv.set(v8::Array::new_with_elements(scope, &names).into());
}

// What an op queries a cache for, its arguments 3 to 8: `url, headers, method, ignoreSearch, ignoreVary, ignoreMethod`,
// the headers a flat `[name, value, …]` list, names lowercased — no request where `url` is undefined.
struct Query {
    request: Option<(String, HashMap<String, String>, String)>,
    ignore_search: bool,
    ignore_vary: bool,
    ignore_method: bool,
}
impl Query {
    fn of(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> Query {
        let request = (!args.get(3).is_undefined())
            .then(|| (args.get(3).to_rust_string_lossy(scope), crate::cache_matching::headers(scope, args.get(4)), args.get(5).to_rust_string_lossy(scope)));
        Query { request, ignore_search: args.get(6).is_true(), ignore_vary: args.get(7).is_true(), ignore_method: args.get(8).is_true() }
    }
    // The entries of `cache` it selects ("Query Cache", in stored order) — every one where there is no request
    // (matchAll and keys allow none), none for a request that is no GET unless `ignoreMethod`.
    fn of_cache<'c>(&self, cache: &'c Cache) -> Vec<&'c Stored> {
        match &self.request {
            None => cache.entries.iter().collect(),
            Some((_, _, method)) if method != "GET" && !self.ignore_method => Vec::new(),
            Some((url, headers, _)) => query(url, headers, self.ignore_search, self.ignore_vary, &cache.entries).into_iter().map(|i| &cache.entries[i]).collect(),
        }
    }
}
fn answer(scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>, response: Option<String>) {
    if let Some(response) = response.and_then(|r| v8::String::new(scope, &r)) {
        rv.set(response.into());
    }
}

// __dom.cacheMatch(partition, origin, cache, …query) -> the response of the first entry of `cache` the query selects
// (its wire form), undefined where it selects none or the cache is gone.
fn match_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (key, id, query) = (key(scope, &args), u32_arg(scope, &args, 2), Query::of(scope, &args));
    let response = lock().get(&key).and_then(|s| s.caches.get(&id)).and_then(|c| query.of_cache(c).first().map(|e| e.response.clone()));
    answer(scope, &mut rv, response);
}

// __dom.cacheMatchNamed(partition, origin, name, …query) -> …of the cache `name` maps — none where it maps none — or,
// where `name` is undefined, of every cache mapped, in the order each was created: CacheStorage's match (§5.5.1).
fn match_named_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (key, query) = (key(scope, &args), Query::of(scope, &args));
    let name = (!args.get(2).is_undefined()).then(|| utf16_arg(scope, args.get(2)));
    let response = lock().get(&key).and_then(|s| {
        let mut caches = s.names.iter().filter(|(n, _)| name.as_ref().is_none_or(|name| n == name)).filter_map(|(_, id)| s.caches.get(id));
        caches.find_map(|c| query.of_cache(c).first().map(|e| e.response.clone()))
    });
    answer(scope, &mut rv, response);
}

// __dom.cacheMatchAll(partition, origin, cache, …query) -> the responses of every entry the query selects (their wire
// forms), in stored order.
fn match_all_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    selected_op(scope, args, rv, |e| &e.response);
}

// __dom.cacheKeys(partition, origin, cache, …query) -> …the metadata of their requests.
fn keys_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    selected_op(scope, args, rv, |e| &e.meta);
}
fn selected_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>, part: fn(&Stored) -> &String) {
    let (key, id, query) = (key(scope, &args), u32_arg(scope, &args, 2), Query::of(scope, &args));
    let parts: Vec<String> =
        lock().get(&key).and_then(|s| s.caches.get(&id)).map(|c| query.of_cache(c).into_iter().map(|e| part(e).clone()).collect()).unwrap_or_default();
    let parts: Vec<v8::Local<v8::Value>> = parts.iter().filter_map(|part| v8::String::new(scope, part)).map(Into::into).collect();
    rv.set(v8::Array::new_with_elements(scope, &parts).into());
}

// __dom.cachePutAll(partition, origin, cache, items, op): Batch Cache Operations' "put" of every item — each `[url,
// headers, vary, meta, response, size]`, the request of `url` and `headers` (a flat list, names lowercased) whose response's
// `Vary` is `vary`, stored as `meta` and `response`, which takes `size` bytes — each in place of every entry its request
// matches, all at once (no other realm sees half of it); none where two of them are one request (`has_duplicate`): an
// InvalidStateError thrown, the method `op`'s.
fn put_all_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let key = key(scope, &args);
    let id = u32_arg(scope, &args, 2);
    let mut batch = Vec::new();
    if let Ok(list) = v8::Local::<v8::Array>::try_from(args.get(3)) {
        for i in 0..list.length() {
            let Some(item) = list.get_index(scope, i).and_then(|v| v8::Local::<v8::Array>::try_from(v).ok()) else { continue };
            let field = |k: u32| item.get_index(scope, k).map(|v| v.to_rust_string_lossy(scope)).unwrap_or_default();
            let (url, vary, meta, response) = (field(0), field(2), field(3), field(4));
            let size = item.get_index(scope, 5).and_then(|v| v.uint32_value(scope)).unwrap_or(0) as usize;
            let headers = item.get_index(scope, 1).map(|h| crate::cache_matching::headers(scope, h)).unwrap_or_default();
            batch.push(Stored { id: 0, request: Entry::new(url, headers, vary), meta, response, size });
        }
    }
    if has_duplicate(&batch) {
        let op = args.get(4).to_rust_string_lossy(scope);
        return crate::clone::throw_named(scope, "InvalidStateError", &format!("Failed to execute '{op}' on 'Cache': duplicate requests"));
    }
    let mut reg = lock();
    let Some(cache) = reg.get_mut(&key).and_then(|c| c.caches.get_mut(&id)) else { return };
    for mut stored in batch {
        let replaced = query(stored.request.url(), stored.request.headers(), false, false, &cache.entries);
        let mut at = 0;
        cache.entries.retain(|_| {
            at += 1;
            !replaced.contains(&(at - 1))
        });
        cache.last_entry += 1;
        stored.id = cache.last_entry;
        cache.entries.push(stored);
    }
}

// __dom.cacheRemove(partition, origin, cache, …query) -> whether the query selected any entry of `cache`, which holds
// those no more.
fn remove_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (key, id, query) = (key(scope, &args), u32_arg(scope, &args, 2), Query::of(scope, &args));
    let mut reg = lock();
    let Some(cache) = reg.get_mut(&key).and_then(|s| s.caches.get_mut(&id)) else { return rv.set_bool(false) };
    let gone: Vec<u32> = query.of_cache(cache).into_iter().map(|e| e.id).collect();
    cache.entries.retain(|e| !gone.contains(&e.id));
    rv.set_bool(!gone.is_empty());
}
