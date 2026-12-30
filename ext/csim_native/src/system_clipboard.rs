// The system clipboard (Clipboard API and events): one for a driver session — every window's and frame's, kept across
// visits until the session's storage is cleared — holding one item, its representations each a type (an essence, or a
// web custom format's "web " and its essence) and its bytes, and a change count that moves with every write, which a
// ClipboardItem read from it compares at getType() and a realm's Blobs of it are kept against (clipboard.js). One
// registry for the process, by the session's partition (lib.rs `session_partition_new`). The counts are the process's:
// one a session's clipboard had is never another's, nor the same session's after a clear.

use rustc_hash::FxHashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

use crate::dom::register;

#[derive(Default)]
struct Clipboard {
    entries: Vec<(String, Vec<u8>)>,
    count: u32,
}

static REGISTRY: LazyLock<Mutex<FxHashMap<u64, Clipboard>>> = LazyLock::new(Default::default);
// What a session's driver or `test_driver.set_permission` says of `clipboard-read` and `clipboard-write`: `true` granted,
// `false` denied; none, the UA's default.
static PERMISSIONS: LazyLock<Mutex<FxHashMap<(u64, bool), bool>>> = LazyLock::new(Default::default);
static LAST_COUNT: AtomicU32 = AtomicU32::new(0);

fn lock() -> MutexGuard<'static, FxHashMap<u64, Clipboard>> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
}

// A session's clipboard emptied (its storage cleared).
pub(crate) fn clear(partition: u64) {
    lock().remove(&partition);
    permissions().retain(|&(p, _), _| p != partition);
}
fn permissions() -> MutexGuard<'static, FxHashMap<(u64, bool), bool>> {
    PERMISSIONS.lock().unwrap_or_else(|e| e.into_inner())
}
// The permission a session says of writing (else reading) the clipboard.
pub(crate) fn permission(partition: u64, write: bool) -> Option<bool> {
    permissions().get(&(partition, write)).copied()
}
// Whether a script may modify (`write`, §5.3.1: the action "invoked from a scripting thread which is allowed to show a
// popup", a transient activation — or the permission granted, without one) or read the clipboard (§5.3.2: only with the
// permission granted: Chrome and Firefox refuse a page's read otherwise). Denied, neither.
pub(crate) fn script_may_access(partition: u64, write: bool, activated: bool) -> bool {
    match permission(partition, write) {
        Some(granted) => granted,
        None => write && activated,
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "clipboardCount", count_op);
    register(scope, ns, "clipboardRead", read_op);
    register(scope, ns, "clipboardWrite", write_op);
    register(scope, ns, "clipboardKey", key_op);
    register(scope, ns, "clipboardItemTypes", item_types_op);
    register(scope, ns, "clipboardItemIndex", item_index_op);
    register(scope, ns, "clipboardWriteKeys", write_keys_op);
    register(scope, ns, "clipboardFiles", files_op);
    register(scope, ns, "clipboardWriteSelected", write_selected_op);
    register(scope, ns, "clipboardAllowed", allowed_op);
    register(scope, ns, "clipboardSetPermission", set_permission_op);
    register(scope, ns, "clipboardFillStore", fill_store_op);
}

// The data types a page may write and read (§6.4, §6.5): the mandatory ones, and the optional ones this clipboard
// recognises — text/uri-list, image/svg+xml, and a web custom format ("web " and a MIME type) — by a type's essence, as
// writeText's own "text/plain;charset=utf-8" Blob has it.
const KNOWN_TYPES: [&str; 5] = ["text/plain", "text/html", "image/png", "text/uri-list", "image/svg+xml"];
const WEB: &str = "web ";

// The key a representation of `ty` is held under: its essence, or "web " and its essence — none for one no page may
// write.
fn key(ty: &str) -> Option<String> {
    let custom = ty.strip_prefix(WEB);
    let mime = crate::mime::parse(custom.unwrap_or(ty))?;
    match custom {
        Some(_) => Some(format!("{WEB}{}", mime.essence)),
        None => KNOWN_TYPES.contains(&mime.essence.as_str()).then_some(mime.essence),
    }
}

// A ClipboardItem's type: whether it is a web custom format — "web " and a MIME type — and that MIME type; a TypeError
// thrown, of the `operation`, for one that is none.
fn item_type(scope: &mut v8::PinScope<'_, '_>, ty: &str, operation: &str) -> Option<(bool, crate::mime::MimeType)> {
    let custom = ty.strip_prefix(WEB);
    let mime = crate::mime::parse(custom.unwrap_or(ty));
    if mime.is_none() {
        crate::clone::throw_type_error(scope, &format!("Failed to {operation} 'ClipboardItem': Invalid MIME type '{ty}'."));
    }
    mime.map(|mime| (custom.is_some(), mime))
}
// A list of strings an op was handed.
fn strings(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Vec<String> {
    let Ok(list) = v8::Local::<v8::Array>::try_from(value) else { return Vec::new() };
    (0..list.length()).filter_map(|i| list.get_index(scope, i)).map(|v| v.to_rust_string_lossy(scope)).collect()
}
fn strings_value<'s>(scope: &mut v8::PinScope<'s, '_>, strings: &[String]) -> v8::Local<'s, v8::Value> {
    let items: Vec<v8::Local<v8::Value>> = strings.iter().filter_map(|s| v8::String::new(scope, s)).map(Into::into).collect();
    v8::Array::new_with_elements(scope, &items).into()
}

// __dom.clipboardItemTypes(keys) -> the `types` of a ClipboardItem constructed of a record of those keys (§7.2.1), in
// order: each a MIME type serialized, a web custom format's after its "web " — a TypeError for no key at all, one that
// is no MIME type, or one given more than once.
fn item_types_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let keys = strings(scope, args.get(0));
    if keys.is_empty() {
        return crate::clone::throw_type_error(scope, "Failed to construct 'ClipboardItem': Empty dictionary argument");
    }
    let mut types: Vec<String> = Vec::with_capacity(keys.len());
    for key in &keys {
        let Some((custom, mime)) = item_type(scope, key, "construct") else { return };
        let ty = format!("{}{}", if custom { WEB } else { "" }, crate::mime::serialize(&mime));
        if types.contains(&ty) {
            return crate::clone::throw_type_error(scope, &format!("Failed to construct 'ClipboardItem': The type '{key}' is given more than once."));
        }
        types.push(ty);
    }
    rv.set(strings_value(scope, &types));
}
// __dom.clipboardItemIndex(types, type) -> the index among a ClipboardItem's `types` of the one `getType(type)` asks
// for (§7.2.3), by its essence and whether it is a web custom format; undefined for none, a TypeError for no MIME type.
fn item_index_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let types = strings(scope, args.get(0));
    let ty = args.get(1).to_rust_string_lossy(scope);
    let Some((custom, mime)) = item_type(scope, &ty, "execute 'getType' on") else { return };
    let same = |held: &String| {
        let held_custom = held.strip_prefix(WEB);
        held_custom.is_some() == custom && crate::mime::parse(held_custom.unwrap_or(held)).is_some_and(|m| m.essence == mime.essence)
    };
    if let Some(i) = types.iter().position(same) {
        rv.set_uint32(i as u32);
    }
}

// What a paste event's `clipboardData.files` holds of a representation held under `key`: the one binary a page can write
// (§6.4) a File named by its kind and extension — none for text, markup (text/html, text/uri-list, image/svg+xml: Chrome),
// a web custom format, which no paste event sees, or a string a copy event's page set under a type of its own.
fn file_name(key: &str) -> Option<String> {
    (key == "image/png").then(|| "image.png".to_owned())
}

fn partition(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> u64 {
    args.get(0).integer_value(scope).unwrap_or(0) as u64
}

// __dom.clipboardCount(partition) -> the change count of the session's clipboard (0 for one never written).
fn count_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let partition = partition(scope, &args);
    rv.set_uint32(lock().get(&partition).map_or(0, |c| c.count));
}

// __dom.clipboardRead(partition) -> `[count, type, bytes, …]`: the change count and each representation, its bytes a
// Uint8Array.
fn read_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let partition = partition(scope, &args);
    let (count, entries) = lock().get(&partition).map_or((0, Vec::new()), |c| (c.count, c.entries.clone()));
    let mut items: Vec<v8::Local<v8::Value>> = vec![v8::Integer::new_from_unsigned(scope, count).into()];
    for (ty, bytes) in entries {
        let Some(ty) = v8::String::new(scope, &ty) else { continue };
        items.push(ty.into());
        items.push(crate::dom::u8_array(scope, bytes));
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.clipboardKey(type) -> the key a representation of `type` is held under, or null for a type no page may write.
fn key_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let ty = args.get(0).to_rust_string_lossy(scope);
    match key(&ty).and_then(|k| v8::String::new(scope, &k)) {
        Some(k) => rv.set(k.into()),
        None => rv.set_null(),
    }
}

// __dom.clipboardWriteKeys(types, blobTypes) -> the keys `write()`'s representations, of an item's `types`, are held under, in
// order — a NotAllowedError for a type no page may write, one whose key an earlier one has already (a clipboard holding a
// Blob per type cannot keep both), or one whose Blob is of another type (Chrome 159, Firefox 162) — a web custom format's
// with the "web " or without.
fn write_keys_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let types = strings(scope, args.get(0));
    let blob_types = strings(scope, args.get(1));
    let whole = |ty: &str| crate::mime::parse(ty).map(|mime| (mime.essence.clone(), crate::mime::serialize(&mime)));
    let mut keys: Vec<String> = Vec::with_capacity(types.len());
    for (ty, blob_type) in types.iter().zip(&blob_types) {
        let blob_type = blob_type.strip_prefix(WEB).filter(|_| ty.starts_with(WEB)).unwrap_or(blob_type);
        let refused = match key(ty) {
            None => "not supported on write",
            Some(_) if !whole(blob_type).is_some_and(|(essence, whole)| [essence.as_str(), whole.as_str()].contains(&ty.strip_prefix(WEB).unwrap_or(ty))) => "does not match the type of its Blob",
            Some(k) if keys.contains(&k) => "is given more than once",
            Some(k) => {
                keys.push(k);
                continue;
            }
        };
        let words = format!("Failed to execute 'write' on 'Clipboard': Type {ty} {refused}.");
        return crate::clone::throw_named(scope, "NotAllowedError", &words);
    }
    rv.set(strings_value(scope, &keys));
}

// __dom.clipboardFiles(partition) -> `[type, name, …]`: the session's clipboard's representations a paste event hands
// over as Files, in order, each its type and the name its File takes.
fn files_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let partition = partition(scope, &args);
    let files: Vec<String> = lock()
        .get(&partition)
        .map(|c| c.entries.iter().filter_map(|(ty, _)| Some([ty.clone(), file_name(ty)?])).flatten().collect())
        .unwrap_or_default();
    rv.set(strings_value(scope, &files));
}

// __dom.clipboardWrite(partition, entries): the session's clipboard holds `entries` — `[type, bytes, …]`, each's bytes a
// blob's (blob_data.rs `bytes_arg`) — from now on, its change count moved on: a text type's the text they are in UTF-8, with no
// byte order mark and U+FFFD for what is none. A DataError for an image that is none (Chrome 159
// and Firefox 162, where §7.3.3 has a NotAllowedError "If sanitization was attempted and was not successfully completed":
// w3c/clipboard-apis#235), the clipboard as it was.
fn write_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let partition = partition(scope, &args);
    let mut entries = Vec::new();
    if let Ok(list) = v8::Local::<v8::Array>::try_from(args.get(1)) {
        let mut k = 0;
        while k + 1 < list.length() {
            let ty = list.get_index(scope, k).map(|v| v.to_rust_string_lossy(scope)).unwrap_or_default();
            let Some(bytes) = list.get_index(scope, k + 1).map_or_else(|| Some(Vec::new()), |v| crate::blob_data::bytes_arg(scope, v)) else { return };
            if ty == "image/png" && !matches!(crate::image_decode::decode(&bytes, None), crate::image_decode::Decoded::Bitmap(b) if !b.rgba.is_empty()) {
                return crate::clone::throw_named(scope, "DataError", "Failed to execute 'write' on 'Clipboard': Failed to decode the image/png data.");
            }
            entries.push(if ty.starts_with("text/") { (ty, encoding_rs::UTF_8.decode_with_bom_removal(&bytes).0.into_owned().into_bytes()) } else { (ty, bytes) });
            k += 2;
        }
    }
    write(partition, entries);
}

// __dom.clipboardAllowed(partition, write) -> `script_may_access` of the calling realm's window.
fn allowed_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let partition = partition(scope, &args);
    let write = args.get(1).is_true();
    let cid = crate::dom::realm_id(scope);
    let activated = crate::dom::realm(scope, cid).transiently_activated(cid);
    rv.set_bool(script_may_access(partition, write, activated));
}
// __dom.clipboardSetPermission(partition, name, state): what the session says of `clipboard-read` or `clipboard-write`
// (`granted`, `denied`; any other, the default) — any other permission's name nothing.
fn set_permission_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let partition = partition(scope, &args);
    let (name, state) = (args.get(1).to_rust_string_lossy(scope), args.get(2).to_rust_string_lossy(scope));
    let write = match name.as_str() {
        "clipboard-write" => true,
        "clipboard-read" => false,
        _ => return,
    };
    match state.as_str() {
        "granted" => permissions().insert((partition, write), true),
        "denied" => permissions().insert((partition, write), false),
        _ => permissions().remove(&(partition, write)),
    };
}
// The representations a paste's data holds as strings: for a paste event, all but a file's and a web custom format's
// (which no paste event sees); for an `insertFromPaste` InputEvent (`rich` no), its text and markup alone, what the clipboard
// has of them.
fn paste_strings(partition: u64, rich_only: bool) -> Vec<(String, Vec<u16>)> {
    let reg = lock();
    let Some(c) = reg.get(&partition) else { return Vec::new() };
    let entries = c.entries.iter().filter(|(key, bytes)| {
        if rich_only { matches!(key.as_str(), "text/plain" | "text/html") && !bytes.is_empty() } else { !key.starts_with(WEB) && file_name(key).is_none() }
    });
    entries.map(|(key, bytes)| (key.clone(), String::from_utf8_lossy(bytes).encode_utf16().collect())).collect()
}
// The markup a paste of an image-only clipboard inserts into an editing host: the image, its data its URL (Chrome and
// Firefox insert an `<img>`) — none where the clipboard holds text or markup, or no image.
pub(crate) fn pasted_image(partition: u64) -> Option<String> {
    let reg = lock();
    let c = reg.get(&partition)?;
    if c.entries.iter().any(|(key, bytes)| matches!(key.as_str(), "text/plain" | "text/html") && !bytes.is_empty()) {
        return None;
    }
    let (_, bytes) = c.entries.iter().find(|(key, _)| key == "image/png")?;
    Some(format!("<img src=\"data:image/png;base64,{}\" alt=\"\">", crate::data_url::base64_encode(bytes)))
}
// __dom.clipboardFillStore(store, partition, richOnly): `paste_strings` added to a DataTransfer's store (drag_data_store.rs).
fn fill_store_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let partition = args.get(1).integer_value(scope).unwrap_or(0) as u64;
    let rich_only = args.get(2).is_true();
    crate::drag_data_store::add_strings(scope, args.get(0), paste_strings(partition, rich_only));
}
// __dom.clipboardWriteSelected(partition, text, html): the selected contents of a page copied (Clipboard API §8.1:
// "alternate text/html and text/plain clipboard formats") — a flavor that is empty not held, and nothing selected at
// all leaving the clipboard as it was, as Chrome and Firefox leave it.
fn write_selected_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let partition = partition(scope, &args);
    let (text, html) = (args.get(1).to_rust_string_lossy(scope), args.get(2).to_rust_string_lossy(scope));
    write_selected(partition, &text, &html);
}
pub(crate) fn write_selected(partition: u64, text: &str, html: &str) {
    let entries: Vec<(String, Vec<u8>)> = [("text/plain", text), ("text/html", html)]
        .into_iter()
        .filter(|(_, flavor)| !flavor.is_empty())
        .map(|(ty, flavor)| (ty.to_owned(), flavor.as_bytes().to_vec()))
        .collect();
    if !entries.is_empty() {
        write(partition, entries);
    }
}

// The session's clipboard holds `entries` from now on, its change count moved on.
pub(crate) fn write(partition: u64, entries: Vec<(String, Vec<u8>)>) {
    // (…its count taken under the lock, so a later write of one session's never holds a smaller one)
    let mut reg = lock();
    let count = LAST_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    reg.insert(partition, Clipboard { entries, count });
}
// What the session's clipboard holds as text of a type, UTF-8 decoded: what a paste inserts.
pub(crate) fn text_of(partition: u64, ty: &str) -> Vec<u16> {
    let reg = lock();
    let held = reg.get(&partition).and_then(|c| c.entries.iter().find(|(key, _)| key == ty));
    held.map_or_else(Vec::new, |(_, bytes)| String::from_utf8_lossy(bytes).encode_utf16().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_writes_the_flavors_it_has() {
        let partition = 0x5e1ec7;
        write_selected(partition, "", "");
        assert!(lock().get(&partition).is_none());
        write_selected(partition, "t", "");
        assert_eq!(lock().get(&partition).map(|c| c.entries.len()), Some(1));
        assert_eq!(text_of(partition, "text/plain"), "t".encode_utf16().collect::<Vec<u16>>());
        // (…nothing selected leaves the clipboard as it was)
        let count = lock().get(&partition).map(|c| c.count);
        write_selected(partition, "", "");
        assert_eq!(lock().get(&partition).map(|c| c.count), count);
        write_selected(partition, "t", "<b>t</b>");
        assert_eq!(lock().get(&partition).map(|c| c.entries.iter().map(|(ty, _)| ty.clone()).collect::<Vec<_>>()), Some(vec!["text/plain".to_owned(), "text/html".to_owned()]));
        clear(partition);
    }

    #[test]
    fn a_script_needs_an_activation_or_the_permission() {
        let partition = 0x5e1ec8;
        assert!(script_may_access(partition, true, true));
        assert!(!script_may_access(partition, true, false));
        assert!(!script_may_access(partition, false, true));
        permissions().insert((partition, false), true);
        permissions().insert((partition, true), false);
        assert!(script_may_access(partition, false, false));
        assert!(!script_may_access(partition, true, true));
        clear(partition);
        assert_eq!(permission(partition, true), None);
    }

    #[test]
    fn a_paste_is_given_the_strings_it_sees() {
        let partition = 0x5e1ec9;
        write(partition, vec![("text/plain".into(), b"p".to_vec()), ("web x/y".into(), b"w".to_vec()), ("image/png".into(), b"i".to_vec()), ("x-mine".into(), b"m".to_vec())]);
        let types = |rich| paste_strings(partition, rich).into_iter().map(|(ty, _)| ty).collect::<Vec<_>>();
        assert_eq!(types(false), vec!["text/plain", "x-mine"]);
        assert_eq!(types(true), vec!["text/plain"]);
        clear(partition);
    }

    #[test]
    fn only_a_binary_is_a_file() {
        assert_eq!(file_name("image/png").as_deref(), Some("image.png"));
        for key in ["text/plain", "text/html", "image/svg+xml", "web text/custom", "application/x-trix-document"] {
            assert_eq!(file_name(key), None);
        }
    }
}
