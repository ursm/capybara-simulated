// Web Storage's areas (HTML §12.2): a storage shed per partition — a session's for `localStorage`, which every window
// of the session shares, a top-level browsing context's for `sessionStorage` — of one area per storage key: the origin,
// and the site of the top-level document it is under (the storage partitioning Chrome and Firefox ship: a third-party
// frame's area is not the one the same origin has as a first party, privacycg/storage-partitioning) — each an ordered
// list of key-value pairs of DOMStrings (UTF-16, a lone surrogate kept). The host makes the partitions and clears them;
// the bindings read and write an area through the realm whose global's area it is, by that realm's document's origin.
//
// And a change's `storage` events (HTML §12.2.1 "broadcast"): at every document whose Storage object is of the area but
// the one of the object changed — the isolate's, each a task of its realm's queued as the change is made, and, a
// localStorage change's, those of the session's other windows, which take it as their event loops next run
// (window_mail.rs). The bindings fire each (storage.js `fireStorageEvent`).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

use crate::dom::{realm_id, register, utf16_arg, utf16_value};

// What an area may hold, in code units of its keys and values together — Chrome and Firefox both cap an area at ~5 MiB
// (the WPT quota tests `setItem` in a loop until QuotaExceededError).
const QUOTA_UNITS: usize = 5 * 1024 * 1024;

// An area: its items in the order each key was first set, with each key's place among them, and the code units they hold.
#[derive(Default)]
struct Area {
    items: Vec<(Vec<u16>, Vec<u16>)>,
    places: HashMap<Vec<u16>, usize>,
    units: usize,
}
impl Area {
    fn position(&self, key: &[u16]) -> Option<usize> {
        self.places.get(key).copied()
    }
    fn remove(&mut self, key: &[u16]) -> Option<Vec<u16>> {
        let i = self.places.remove(key)?;
        let (k, v) = self.items.remove(i);
        self.units -= k.len() + v.len();
        for (place, (k, _)) in self.items.iter().enumerate().skip(i) {
            self.places.insert(k.clone(), place);
        }
        Some(v)
    }
}

#[derive(Default)]
struct Registry {
    next: u64,
    areas: HashMap<(u64, String, String), Area>,
}
static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));
fn lock() -> MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ── For the host ─────────────────────────────────────────────────────────────────────────────────────────────────────
// A new storage shed.
pub(crate) fn partition_new() -> u64 {
    let mut reg = lock();
    reg.next += 1;
    reg.next
}
// Every area of a shed emptied (a session reset; a window closed).
pub(crate) fn clear(partition: u64) {
    lock().areas.retain(|(p, _, _), _| *p != partition);
}
// Shed `to`'s areas made copies of `from`'s, each as it stands — HTML "copy the session storage" a new auxiliary
// browsing context's is of its opener's (Chrome measured: the copy taken as the window opens, the two apart after).
pub(crate) fn copy(from: u64, to: u64) {
    let mut reg = lock();
    let copies: Vec<_> = reg
        .areas
        .iter()
        .filter(|((p, _, _), _)| *p == from)
        .map(|((_, site, origin), area)| {
            ((to, site.clone(), origin.clone()), Area { items: area.items.clone(), places: area.places.clone(), units: area.units })
        })
        .collect();
    reg.areas.extend(copies);
}

// The bytes an area holds, its keys' and its values' (storage_manager.rs).
pub(crate) fn usage(partition: u64, (site, origin): (String, String)) -> usize {
    lock().areas.get(&(partition, site, origin)).map_or(0, |area| 2 * area.units)
}

// ── For the bindings ─────────────────────────────────────────────────────────────────────────────────────────────────
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "storageGet", get_op);
    register(scope, ns, "storageSet", set_op);
    register(scope, ns, "storageRemove", remove_op);
    register(scope, ns, "storageClear", clear_op);
    register(scope, ns, "storageKey", key_op);
    register(scope, ns, "storageLength", length_op);
    register(scope, ns, "localStorageShed", local_storage_shed_op);
}

// __dom.localStorageShed() -> the session's localStorage shed: the one its window's mailbox names, as every window of the
// session has it (window_mail.rs `Mail`) — 0 for none, a shed whose areas hold nothing (`area_key`): an isolate the host
// has told of no window. The isolate's, not a realm's to ask its host for: a document no longer fully active — a frame
// navigated, whose host functions went with it — still reads and writes its area through a Storage object a script
// holds (HTML's Storage methods ask nothing of their document; Firefox's answer, measured).
fn local_storage_shed_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let shed = crate::dom::dom(scope).arena.mail.as_ref().map_or(0, |mail| mail.local_storage);
    rv.set_double(shed as f64);
}

// The storage key of realm `realm`'s document (realm_location.rs `storage_key`), the realm whose global's area it is,
// whichever realm's method runs. None for an opaque origin, which has none: the bindings' getters throw before any op
// runs.
fn storage_key(scope: &mut v8::PinScope<'_, '_>, realm: v8::Local<'_, v8::Value>) -> Option<(String, String)> {
    let realm = if realm.is_int32() { realm.int32_value(scope)? } else { realm_id(scope) };
    let arena = &mut crate::dom::dom(scope).arena;
    if arena.is_dropped(realm) {
        return None;
    }
    crate::realm_location::storage_key(arena, realm).filter(|(_, origin)| !crate::realm_location::is_opaque_origin_key(origin))
}
// The area an op names: its shed (arg 0) and realm arg 1's storage key — None for none, or no shed.
fn area_key(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> Option<(u64, String, String)> {
    let partition = args.get(0).number_value(scope).filter(|p| *p >= 1.0)? as u64;
    let (site, origin) = storage_key(scope, args.get(1))?;
    Some((partition, site, origin))
}

// __dom.storageGet(partition, realm, key) -> the item's value, or null.
fn get_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = utf16_arg(scope, args.get(2));
    let value = area_key(scope, &args).and_then(|k| {
        let reg = lock();
        let area = reg.areas.get(&k)?;
        area.position(&key).map(|i| area.items[i].1.clone())
    });
    match value {
        Some(v) => rv.set(utf16_value(scope, &v)),
        None => rv.set_null(),
    }
}
// __dom.storageSet(partition, realm, key, value) -> whether it was stored: false where the area's quota leaves no room
// (nothing stored, no event). With no area — no shed — nothing is stored, and nothing refused. A value that changed is
// told the area's other documents (`changed`).
fn set_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (key, value) = (utf16_arg(scope, args.get(2)), utf16_arg(scope, args.get(3)));
    let Some(k) = area_key(scope, &args) else { return rv.set_bool(true) };
    let old = {
        let mut reg = lock();
        let area = reg.areas.entry(k.clone()).or_default();
        let had = area.position(&key);
        let freed = had.map_or(0, |i| area.items[i].0.len() + area.items[i].1.len());
        if area.units - freed + key.len() + value.len() > QUOTA_UNITS {
            return rv.set_bool(false);
        }
        area.units = area.units - freed + key.len() + value.len();
        match had {
            Some(i) => Some(std::mem::replace(&mut area.items[i].1, value.clone())),
            None => {
                area.places.insert(key.clone(), area.items.len());
                area.items.push((key.clone(), value.clone()));
                None
            }
        }
    };
    rv.set_bool(true);
    if old.as_ref() != Some(&value) {
        changed(scope, &args, k, Some(key), old, Some(value));
    }
}
// __dom.storageRemove(partition, realm, key) — the item gone, the area's other documents told where there was one.
fn remove_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let key = utf16_arg(scope, args.get(2));
    let Some(k) = area_key(scope, &args) else { return };
    let old = lock().areas.get_mut(&k).and_then(|area| area.remove(&key));
    if old.is_some() {
        changed(scope, &args, k, Some(key), old, None);
    }
}
// __dom.storageClear(partition, realm) — every item gone, the area's other documents told where it had any (no key, nor
// values: a bulk clear's).
fn clear_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(k) = area_key(scope, &args) else { return };
    let had = lock().areas.remove(&k).is_some_and(|area| !area.items.is_empty());
    if had {
        changed(scope, &args, k, None, None, None);
    }
}

// HTML "broadcast" a change to the area `area` made through the Storage object of realm arg 1's global (the calling
// realm's for none): a `storage` event at each document of the area but that one — the isolate's now (`fire`), and, the
// session's localStorage, in the session's other windows as each next takes its mail. The event's `url` that document's.
fn changed(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    area: (u64, String, String),
    key: Option<Vec<u16>>,
    old: Option<Vec<u16>>,
    new: Option<Vec<u16>>,
) {
    let realm = if args.get(1).is_int32() { args.get(1).int32_value(scope).unwrap_or(0) } else { realm_id(scope) };
    let arena = &crate::dom::dom(scope).arena;
    let url = arena.realm_state(realm).map(|s| s.location.href().to_owned()).unwrap_or_default();
    let mail = arena.mail.clone().filter(|mail| mail.local_storage == area.0);
    let change = crate::window_mail::Change { area, key, old, new, url, made: crate::document_state::last_generation() };
    for other in mail.map(|mail| mail.others()).unwrap_or_default() {
        other.change(change.clone());
    }
    fire(scope, &change, Some(realm));
}

// The `storage` events of `change` queued in this isolate: one at each of its documents that has the area — its storage
// key the area's and, a sessionStorage area's, its top-level traversable's shed the area's — a task of its realm's event
// loop (HTML "queue a global task on the DOM manipulation task source": timers.rs `queue_task_at`), which the bindings
// fire it in (storage.js `fireStorageEvent`): the documents there were as the change was made (`storage_event_targets`),
// but `source`'s — the one whose Storage object changed, none for another window's.
pub(crate) fn fire(scope: &mut v8::PinScope<'_, '_>, change: &crate::window_mail::Change, source: Option<i32>) {
    let arena = &mut crate::dom::dom(scope).arena;
    let (shed, site, origin) = (change.area.0, &change.area.1, &change.area.2);
    let local = arena.mail.as_ref().is_some_and(|mail| mail.local_storage == shed);
    let mut targets = arena.storage_event_targets(source, change.made);
    targets.retain(|&realm| {
        (local || crate::session_history::session_storage_of(arena, realm) == shed)
            && crate::realm_location::storage_key(arena, realm).is_some_and(|(s, o)| s == *site && o == *origin)
    });
    if targets.is_empty() {
        return;
    }
    let [key, old, new] = [&change.key, &change.old, &change.new].map(|units| -> v8::Local<'_, v8::Value> {
        match units {
            Some(u) => utf16_value(scope, u),
            None => v8::null(scope).into(),
        }
    });
    let Some(url) = v8::String::new(scope, &change.url) else { return };
    let shed = v8::Number::new(scope, shed as f64).into();
    let Some(event) = crate::dom::host_step(scope, "fireStorageEvent") else { return };
    for realm in targets {
        let at = v8::Integer::new(scope, realm).into();
        crate::timers::queue_task_at(scope, realm, event, &[at, shed, key, old, new, url.into()]);
    }
}
// __dom.storageKey(partition, realm, index) -> the index-th item's key, in the order the items were set first, or null.
fn key_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let index = args.get(2).number_value(scope).unwrap_or(-1.0);
    let key = area_key(scope, &args).and_then(|k| {
        let reg = lock();
        let area = reg.areas.get(&k)?;
        (index >= 0.0).then(|| area.items.get(index as usize).map(|(k, _)| k.clone())).flatten()
    });
    match key {
        Some(k) => rv.set(utf16_value(scope, &k)),
        None => rv.set_null(),
    }
}
// __dom.storageLength(partition, realm) -> how many items the area has.
fn length_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let n = area_key(scope, &args).map_or(0, |k| lock().areas.get(&k).map_or(0, |a| a.items.len()));
    rv.set_uint32(n as u32);
}

#[cfg(test)]
mod copy_tests {
    use super::*;

    #[test]
    fn a_copy_is_a_shed_apart() {
        let (from, to) = (partition_new(), partition_new());
        let key = (String::from("http://a.test"), String::from("http://a.test"));
        let mut area = Area::default();
        let (k, v): (Vec<u16>, Vec<u16>) = ("k".encode_utf16().collect(), "v".encode_utf16().collect());
        area.units = k.len() + v.len();
        area.places.insert(k.clone(), 0);
        area.items.push((k, v));
        lock().areas.insert((from, key.0.clone(), key.1.clone()), area);
        copy(from, to);
        assert_eq!(lock().areas.get(&(to, key.0.clone(), key.1.clone())).map(|a| a.items.len()), Some(1));
        clear(from);
        assert!(lock().areas.contains_key(&(to, key.0.clone(), key.1.clone())));
        clear(to);
        assert!(!lock().areas.contains_key(&(to, key.0, key.1)));
    }
}

impl crate::dom::RealmArena {
    // The realms of the documents a `storage` event of a change made as document number `made` was the last begun may go
    // to (HTML "broadcast": each Document whose Storage of the area is not the one changed): the documents of the
    // isolate's trees — the page's, and those of the windows `window.open` made in it — that were there then, a document
    // begun since (a navigation's, the realm reused or not) none of them, nor one no longer fully active (a closed
    // window's, a destroyed page's: HTML's task would not run), but `source`'s, the one that made it. Which of them have
    // the area is `fire`'s to tell.
    // (…by DOCUMENT, not by Window: "queue a global task" gives the task its global's associated Document as it is
    // queued, and a task whose document is not fully active is not runnable (HTML §8.1.7.1, "event loops") — so a change
    // queued at an initial about:blank whose Window the next document keeps fires at neither, the about:blank no longer
    // fully active by then)
    pub(crate) fn storage_event_targets(&self, source: Option<i32>, made: u32) -> Vec<i32> {
        let mut realms: Vec<i32> = std::iter::once(0).chain(self.stepped_windows()).collect();
        let tops = realms.clone();
        for top in tops {
            realms.extend(self.descendant_realms(top));
        }
        realms.sort_unstable();
        realms.dedup();
        realms.retain(|&r| {
            Some(r) != source
                && self.navigables.fully_active(r)
                && self.realm_document(r).is_none_or(|doc| self.document_states.lifecycle(doc).began() <= made)
        });
        realms
    }
}

#[cfg(test)]
mod event_tests {
    #[test]
    fn an_event_goes_to_the_documents_there_were_as_the_change_was_made_but_its_own() {
        use crate::dom::{NodeData, NodeKind, RealmArena};
        let mut arena = RealmArena::default();
        // (…the page's document (realm 0) with a frame (realm 1), and a window `window.open` made (realm 2))
        let document = |arena: &mut RealmArena, realm: i32| {
            arena.enter(realm);
            let doc = arena.create(NodeData::of_kind(NodeKind::Document, Vec::new()), None);
            arena.set_realm_document(realm, doc);
            let generation = arena.document_states.next_generation();
            arena.document_states.lifecycle_mut(doc).begin(generation);
            doc
        };
        let page = document(&mut arena, 0);
        let mut frame = NodeData::of_kind(NodeKind::Element, Vec::new());
        frame.local_name = "iframe".into();
        frame.ns = web_atoms::ns!(html);
        let container = arena.create(frame, Some(page));
        document(&mut arena, 1);
        document(&mut arena, 2);
        arena.enter(0);
        arena.set_frame_realm(container, Some(1));
        arena.set_stepped_window(2, true, Some(0), 2);
        let made = crate::document_state::last_generation();
        assert_eq!(arena.storage_event_targets(Some(1), made), vec![0, 2]);
        assert_eq!(arena.storage_event_targets(None, made), vec![0, 1, 2]);
        // (…the page navigated since, its realm reused: its next document was not there)
        document(&mut arena, 0);
        assert_eq!(arena.storage_event_targets(None, made), vec![1, 2]);
        // (…nor a window discarded since)
        arena.forget_navigables_of(2, false);
        assert_eq!(arena.storage_event_targets(None, made), vec![1]);
    }
}
