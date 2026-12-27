// Indexed Database's storage (§2.1-2.7): keys and their order, an object store's records sorted by key with its key
// generator, an index's records sorted by key and then primary key, ranges of them, what a request retrieves and where a
// cursor moves next — and what a transaction wrote, which an abort puts back; and each store's and index's schema, its
// name and key path. The stores are their databases' (idb_databases.rs), in the one registry, each named by a number.
// The bindings (idb.js) keep the transactions, requests and events; a page's value is converted to a key here, a key path
// evaluated on its clone and a generated key injected into it here, and it reaches here serialized (clone.rs): its bytes.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use rustc_hash::FxHashMap;
use std::ops::Bound;
use std::sync::Arc;

use crate::clone::throw_named;
use crate::dom::register;
use crate::idb_databases::{lock, DbKey, Name, Registry};

// A key (§2.7): a number, a date (its time value), a string (UTF-16), binary, or an array of keys — and the two bounds a
// range of pairs is read between, which no key is.
#[derive(Clone, Debug)]
pub(crate) enum Key {
    Min,
    Number(f64),
    Date(f64),
    String(Vec<u16>),
    Binary(Vec<u8>),
    Array(Vec<Key>),
    Max,
}

impl Key {
    // "Compare two keys": by type — array > binary > string > date > number — then by value.
    fn rank(&self) -> u8 {
        match self {
            Key::Min => 0,
            Key::Number(_) => 1,
            Key::Date(_) => 2,
            Key::String(_) => 3,
            Key::Binary(_) => 4,
            Key::Array(_) => 5,
            Key::Max => 6,
        }
    }
    // The bytes it holds.
    fn usage(&self) -> usize {
        match self {
            Key::Min | Key::Max => 0,
            Key::Number(_) | Key::Date(_) => 8,
            Key::String(units) => 2 * units.len(),
            Key::Binary(bytes) => bytes.len(),
            Key::Array(keys) => keys.iter().map(Key::usage).sum(),
        }
    }
}
impl Ord for Key {
    fn cmp(&self, other: &Key) -> Ordering {
        match (self, other) {
            (Key::Number(a), Key::Number(b)) | (Key::Date(a), Key::Date(b)) => a.partial_cmp(b).unwrap_or(Ordering::Equal),
            (Key::String(a), Key::String(b)) => a.cmp(b),
            (Key::Binary(a), Key::Binary(b)) => a.cmp(b),
            (Key::Array(a), Key::Array(b)) => a.cmp(b),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}
impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Key) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Key {
    fn eq(&self, other: &Key) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Key {}

// A key range (§2.8): its bounds (none: unbounded) and whether each is open.
#[derive(Clone, Debug, Default)]
struct Range {
    lower: Option<Key>,
    upper: Option<Key>,
    lower_open: bool,
    upper_open: bool,
}

impl Range {
    // Whether `key` is in it ("in a key range"): not below an open lower bound or at it, nor above an upper.
    fn contains(&self, key: &Key) -> bool {
        let above_lower = self.lower.as_ref().is_none_or(|l| if self.lower_open { l < key } else { l <= key });
        let below_upper = self.upper.as_ref().is_none_or(|u| if self.upper_open { key < u } else { key <= u });
        above_lower && below_upper
    }
    // (…its lower and upper bounds as bounds of (key, primary key) pairs)
    fn lower_pair(&self) -> Bound<(Key, Key)> {
        match &self.lower {
            None => Bound::Unbounded,
            Some(l) if self.lower_open => Bound::Excluded((l.clone(), Key::Max)),
            Some(l) => Bound::Included((l.clone(), Key::Min)),
        }
    }
    fn upper_pair(&self) -> Bound<(Key, Key)> {
        match &self.upper {
            None => Bound::Unbounded,
            Some(u) if self.upper_open => Bound::Excluded((u.clone(), Key::Min)),
            Some(u) => Bound::Included((u.clone(), Key::Max)),
        }
    }
}

// A record: its value's bytes, and the keys it is indexed under in each index it is in — what deleting it takes out.
#[derive(Clone)]
struct Record {
    value: Arc<[u8]>,
    indexed: Vec<(u32, Vec<Key>)>,
}

// An index: its name, key path, `unique` and `multiEntry`, whether it holds the store's records yet (an index an
// upgrade makes is filled in its transaction's order, `idbPopulate`), and its records.
#[derive(Clone)]
struct Index {
    name: Name,
    key_path: KeyPath,
    unique: bool,
    multi_entry: bool,
    populated: bool,
    entries: BTreeSet<(Key, Key)>,
}

// A key path (§2.5): none, a string, or a list of strings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum KeyPath {
    None,
    Path(Name),
    List(Vec<Name>),
}

impl KeyPath {
    // "A valid key path" (§2.5): an empty string, identifiers joined by `.` — each an ECMAScript IdentifierName, its
    // escapes aside — or a non-empty list of those. (None is no key path, which no caller asks of.)
    pub(crate) fn is_valid(&self) -> bool {
        match self {
            KeyPath::None => false,
            KeyPath::Path(path) => path.is_empty() || path.split(|&u| u == u16::from(b'.')).all(is_identifier),
            KeyPath::List(paths) => !paths.is_empty() && paths.iter().all(|p| KeyPath::Path(p.clone()).is_valid()),
        }
    }
}
// An IdentifierName (ECMAScript §12.7): an ID_Start, `$` or `_`, then ID_Continue, `$`, ZWNJ or ZWJ — a lone surrogate
// none of them.
fn is_identifier(units: &[u16]) -> bool {
    let mut chars = char::decode_utf16(units.iter().copied());
    let start = |c: char| c == '$' || c == '_' || crate::unicode::is_id_start(c.into());
    let part = |c: char| matches!(c, '$' | '\u{200C}' | '\u{200D}') || crate::unicode::is_id_continue(c.into());
    chars.next().is_some_and(|c| c.is_ok_and(start)) && chars.all(|c| c.is_ok_and(part))
}

// An object store: its database, name and key path, its records, its key generator's current number (none without one;
// infinite past 2^53), its indexes — those it has by name, and those deleted whose deletion has yet to run in their
// transaction's order (a write before it still kept to them) — and the journal of the transaction writing it.
pub(crate) struct Store {
    pub(crate) db: DbKey,
    pub(crate) name: Name,
    key_path: KeyPath,
    records: BTreeMap<Key, Record>,
    current: Option<f64>,
    indexes: FxHashMap<u32, Index>,
    index_names: BTreeMap<Name, u32>,
    journal: Option<Journal>,
}

impl Store {
    pub(crate) fn new(db: DbKey, name: Name, key_path: KeyPath, auto_increment: bool) -> Store {
        Store {
            db,
            name,
            key_path,
            records: BTreeMap::new(),
            current: auto_increment.then_some(1.0),
            indexes: FxHashMap::default(),
            index_names: BTreeMap::new(),
            journal: None,
        }
    }
    // The bytes it holds, its name's and its indexes' among them (storage_manager.rs).
    pub(crate) fn usage(&self) -> usize {
        let records: usize = self.records.iter().map(|(key, record)| key.usage() + record.value.len()).sum();
        let indexes: usize = self.indexes.values().flat_map(|index| &index.entries).map(|(key, primary)| key.usage() + primary.usage()).sum();
        2 * self.name.len() + records + indexes
    }
}

// What a transaction found of a store before it wrote it, which an abort puts back: its key generator's number, and each
// record it wrote as it was (none: no record at that key) — the record's index entries with it. Only what the transaction
// touched is kept, so a write costs what it changes, not what the store holds.
struct Journal {
    tx: u32,
    current: Option<f64>,
    prior: BTreeMap<Key, Option<Record>>,
}

impl Journal {
    // (…begun on `st` by transaction `tx`: nothing written yet)
    fn of(st: &Store, tx: u32) -> Journal {
        Journal { tx, current: st.current, prior: BTreeMap::new() }
    }
}

// (…a copy — an upgrade's start — begins with no journal: what it puts back is the whole store)
impl Clone for Store {
    fn clone(&self) -> Store {
        Store {
            db: self.db.clone(),
            name: self.name.clone(),
            key_path: self.key_path.clone(),
            records: self.records.clone(),
            current: self.current,
            indexes: self.indexes.clone(),
            index_names: self.index_names.clone(),
            journal: None,
        }
    }
}

fn with<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    f(&mut lock())
}

const MAX_GENERATED: f64 = 9_007_199_254_740_992.0; // 2^53

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "idbKey", key_op);
    register(scope, ns, "idbCompare", compare_op);
    register(scope, ns, "idbInRange", in_range_op);
    register(scope, ns, "idbStore", store_info);
    register(scope, ns, "idbIndexCreate", index_create);
    register(scope, ns, "idbIndexDelete", index_delete);
    register(scope, ns, "idbIndexRetire", index_retire);
    register(scope, ns, "idbIndexRename", index_rename);
    register(scope, ns, "idbIndexId", index_id);
    register(scope, ns, "idbIndex", index_info);
    register(scope, ns, "idbKeyGiven", key_given);
    register(scope, ns, "idbRecordKey", record_key);
    register(scope, ns, "idbUpdatesKey", updates_key);
    register(scope, ns, "idbStoreRecord", store_record);
    register(scope, ns, "idbDelete", delete);
    register(scope, ns, "idbRetrieve", retrieve);
    register(scope, ns, "idbCount", count);
    register(scope, ns, "idbCursorOpen", cursor_open);
    register(scope, ns, "idbCursorMove", cursor_move);
    register(scope, ns, "idbCursorIterate", cursor_iterate);
    register(scope, ns, "idbCursorHolds", cursor_holds);
    register(scope, ns, "idbPopulate", populate);
}

// ── Names and key paths as the bindings hold them ───────────────────────────────────────────────────────────────────
// A name: a string's code units.
pub(crate) fn name_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<Name> {
    let s = v8::Local::<v8::String>::try_from(value).ok()?;
    let mut units = vec![0u16; s.length()];
    s.write_v2(scope, 0, &mut units, v8::WriteFlags::empty());
    Some(units)
}
pub(crate) fn name_value<'s>(scope: &mut v8::PinScope<'s, '_>, name: &[u16]) -> v8::Local<'s, v8::Value> {
    v8::String::new_from_two_byte(scope, name, v8::NewStringType::Normal).map_or_else(|| v8::undefined(scope).into(), Into::into)
}
// …a key path: null, a string, or an array of strings.
pub(crate) fn key_path_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> KeyPath {
    if let Ok(list) = v8::Local::<v8::Array>::try_from(value) {
        let names = (0..list.length()).filter_map(|i| list.get_index(scope, i).and_then(|v| name_arg(scope, v))).collect();
        return KeyPath::List(names);
    }
    name_arg(scope, value).map_or(KeyPath::None, KeyPath::Path)
}
fn key_path_value<'s>(scope: &mut v8::PinScope<'s, '_>, key_path: &KeyPath) -> v8::Local<'s, v8::Value> {
    match key_path {
        KeyPath::None => v8::null(scope).into(),
        KeyPath::Path(name) => name_value(scope, name),
        KeyPath::List(names) => {
            let items: Vec<v8::Local<v8::Value>> = names.iter().map(|n| name_value(scope, n)).collect();
            v8::Array::new_with_elements(scope, &items).into()
        }
    }
}
fn names_value<'s>(scope: &mut v8::PinScope<'s, '_>, names: Vec<Name>) -> v8::Local<'s, v8::Value> {
    let items: Vec<v8::Local<v8::Value>> = names.iter().map(|n| name_value(scope, n)).collect();
    v8::Array::new_with_elements(scope, &items).into()
}

// ── Keys as the bindings hold them ──────────────────────────────────────────────────────────────────────────────────
// A number, a string, `{ date: ms }`, `{ binary: Uint8Array }` — a holder of no prototype, its own property read, so
// nothing a page puts on `Object.prototype` makes one of another type — or an array of keys; anything else (undefined)
// none.
fn key_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<Key> {
    if value.is_number() {
        return value.number_value(scope).map(Key::Number);
    }
    if let Ok(s) = v8::Local::<v8::String>::try_from(value) {
        let mut units = vec![0u16; s.length()];
        s.write_v2(scope, 0, &mut units, v8::WriteFlags::empty());
        return Some(Key::String(units));
    }
    if let Ok(array) = v8::Local::<v8::Array>::try_from(value) {
        let mut keys = Vec::with_capacity(array.length() as usize);
        for i in 0..array.length() {
            let item = array.get_index(scope, i)?;
            keys.push(key_arg(scope, item)?);
        }
        return Some(Key::Array(keys));
    }
    let object = v8::Local::<v8::Object>::try_from(value).ok()?;
    if let Some(d) = own(scope, object, "date") {
        return d.number_value(scope).map(Key::Date);
    }
    let b = own(scope, object, "binary")?;
    let view = v8::Local::<v8::ArrayBufferView>::try_from(b).ok()?;
    let mut bytes = vec![0u8; view.byte_length()];
    view.copy_contents(&mut bytes);
    Some(Key::Binary(bytes))
}
fn own<'s>(scope: &mut v8::PinScope<'s, '_>, object: v8::Local<'_, v8::Object>, name: &str) -> Option<v8::Local<'s, v8::Value>> {
    let name = v8::String::new(scope, name)?;
    if object.has_own_property(scope, name.into())? { object.get(scope, name.into()) } else { None }
}
fn key_value<'s>(scope: &mut v8::PinScope<'s, '_>, key: &Key) -> v8::Local<'s, v8::Value> {
    match key {
        Key::Number(n) => v8::Number::new(scope, *n).into(),
        Key::String(units) => v8::String::new_from_two_byte(scope, units, v8::NewStringType::Normal).map_or_else(|| v8::undefined(scope).into(), Into::into),
        Key::Array(keys) => {
            let items: Vec<v8::Local<v8::Value>> = keys.iter().map(|k| key_value(scope, k)).collect();
            v8::Array::new_with_elements(scope, &items).into()
        }
        Key::Date(ms) => {
            let value = v8::Number::new(scope, *ms).into();
            holder(scope, "date", value)
        }
        Key::Binary(bytes) => {
            let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes.clone()).make_shared();
            let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
            let view = v8::Uint8Array::new(scope, buffer, 0, bytes.len()).map_or_else(|| v8::undefined(scope).into(), Into::into);
            holder(scope, "binary", view)
        }
        Key::Min | Key::Max => v8::undefined(scope).into(),
    }
}
// (…a holder: of no prototype)
fn holder<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str, value: v8::Local<'s, v8::Value>) -> v8::Local<'s, v8::Value> {
    let name = v8::String::new(scope, name).expect("a short string").into();
    let null = v8::null(scope).into();
    v8::Object::with_prototype_and_properties(scope, null, &[name], &[value]).into()
}
// …a range: `{ lower, upper, lowerOpen, upperOpen }`, an undefined bound unbounded.
fn range_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Range {
    let Ok(object) = v8::Local::<v8::Object>::try_from(value) else { return Range::default() };
    let field = |name: &str| {
        let key = v8::String::new(scope, name).expect("a short string");
        object.get(scope, key.into()).unwrap_or_else(|| v8::undefined(scope).into())
    };
    let (lower, upper, lower_open, upper_open) = (field("lower"), field("upper"), field("lowerOpen"), field("upperOpen"));
    Range {
        lower: (!lower.is_undefined()).then(|| key_arg(scope, lower)).flatten(),
        upper: (!upper.is_undefined()).then(|| key_arg(scope, upper)).flatten(),
        lower_open: lower_open.is_true(),
        upper_open: upper_open.is_true(),
    }
}
fn id_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> u32 {
    args.get(i).uint32_value(scope).unwrap_or(0)
}
// (…an index's number, where the source is one: -1 none)
fn index_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> Option<u32> {
    let v = args.get(i).int32_value(scope).unwrap_or(-1);
    (v >= 0).then_some(v as u32)
}

// __dom.idbInRange(range, key) -> whether the key is in the range (`Range::contains`).
fn in_range_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let range = range_arg(scope, args.get(0));
    let Some(key) = key_arg(scope, args.get(1)) else { return };
    rv.set_bool(range.contains(&key));
}
// __dom.idbKey(value, multiEntry) -> "convert a value to a key" (§2.7) — or, `multiEntry`, "… to a multiEntry key" — as
// the bindings hold one, undefined for "invalid"; whatever a Get of an Array's item throws thrown.
fn key_op<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::FunctionCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let input = args.get(0);
    let key = if args.get(1).is_true() { multi_entry_key(scope, input) } else { value_to_key(scope, input, &mut Vec::new()) };
    match key {
        Ok(Some(key)) => rv.set(key_value(scope, &key)),
        Ok(None) => rv.set_undefined(),
        Err(Thrown) => {}
    }
}
// (…an exception a page's getter threw, left pending for the caller)
struct Thrown;
// "Convert a value to a key": a number but NaN, a string, a date of a time value, a buffer source's bytes (one over a
// detached, a shared or a resizable buffer none — no buffer source type, Web IDL's, takes it: Firefox's DataError), an
// Array exotic object's own items each converted — one missing, or the array among those it is
// inside (`seen`), invalid, and so is one inside `KEY_MAX_DEPTH` others; anything else invalid (None).
fn value_to_key<'s>(scope: &mut v8::PinScope<'s, '_>, input: v8::Local<'s, v8::Value>, seen: &mut Vec<v8::Local<'s, v8::Value>>) -> Result<Option<Key>, Thrown> {
    if input.is_number() {
        let n = input.number_value(scope).unwrap_or(f64::NAN);
        return Ok((!n.is_nan()).then_some(Key::Number(n)));
    }
    if let Ok(s) = v8::Local::<v8::String>::try_from(input) {
        let mut units = vec![0u16; s.length()];
        s.write_v2(scope, 0, &mut units, v8::WriteFlags::empty());
        return Ok(Some(Key::String(units)));
    }
    if !input.is_object() || seen.iter().any(|v| v.strict_equals(input)) {
        return Ok(None);
    }
    if let Ok(date) = v8::Local::<v8::Date>::try_from(input) {
        let ms = date.value_of();
        return Ok((!ms.is_nan()).then_some(Key::Date(ms)));
    }
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(input) {
        if view.buffer(scope).is_none_or(|b| !fixed_buffer(b)) {
            return Ok(None);
        }
        let mut bytes = vec![0u8; view.byte_length()];
        view.copy_contents(&mut bytes);
        return Ok(Some(Key::Binary(bytes)));
    }
    if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(input) {
        if !fixed_buffer(buffer) {
            return Ok(None);
        }
        let length = buffer.byte_length();
        let Some(view) = v8::Uint8Array::new(scope, buffer, 0, length) else { return Ok(None) };
        let mut bytes = vec![0u8; length];
        view.copy_contents(&mut bytes);
        return Ok(Some(Key::Binary(bytes)));
    }
    let Ok(array) = v8::Local::<v8::Array>::try_from(input) else { return Ok(None) };
    if seen.len() == KEY_MAX_DEPTH {
        return Ok(None);
    }
    seen.push(input);
    // (…no room made for the length the page gave: a sparse one of 2^32 - 1 is invalid at its first hole)
    let mut keys = Vec::new();
    for i in 0..array.length() {
        if !has_own_index(scope, array, i)? {
            return Ok(None);
        }
        let item = array.get_index(scope, i).ok_or(Thrown)?;
        let Some(key) = value_to_key(scope, item, seen)? else { return Ok(None) };
        keys.push(key);
    }
    seen.pop();
    Ok(Some(Key::Array(keys)))
}
// How deep a key's arrays may nest — Chrome's limit, `kMaximumDepth`: the conversion recurses once an array on the
// caller's stack, which may be a Ruby Fiber's 512 KB, and so does everything a key is then put through (its comparison,
// its value, its drop).
const KEY_MAX_DEPTH: usize = 2000;
// (…a buffer a buffer source type takes: not detached, not shared, not resizable)
fn fixed_buffer(buffer: v8::Local<'_, v8::ArrayBuffer>) -> bool {
    !buffer.was_detached()
        && !Into::<v8::Local<v8::Value>>::into(buffer).is_shared_array_buffer()
        && !buffer.get_backing_store().is_resizable_by_user_javascript()
}
// (…HasOwnProperty of an index, which a page's Proxy is not, an Array exotic object being none)
fn has_own_index(scope: &mut v8::PinScope<'_, '_>, array: v8::Local<'_, v8::Array>, i: u32) -> Result<bool, Thrown> {
    let name = v8::String::new(scope, &i.to_string()).ok_or(Thrown)?;
    array.has_own_property(scope, name.into()).ok_or(Thrown)
}
// …"convert a value to a multiEntry key": an Array exotic object's items each a key, the invalid and the repeated left
// out; anything else a key as above.
fn multi_entry_key<'s>(scope: &mut v8::PinScope<'s, '_>, input: v8::Local<'s, v8::Value>) -> Result<Option<Key>, Thrown> {
    let Ok(array) = v8::Local::<v8::Array>::try_from(input) else { return value_to_key(scope, input, &mut Vec::new()) };
    let mut seen = vec![input];
    let mut keys: Vec<Key> = Vec::new();
    for i in 0..array.length() {
        if !has_own_index(scope, array, i)? {
            continue;
        }
        let item = array.get_index(scope, i).ok_or(Thrown)?;
        if let Some(key) = value_to_key(scope, item, &mut seen)? {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    Ok(Some(Key::Array(keys)))
}
// __dom.idbCompare(a, b) -> -1, 0 or 1: "compare two keys".
fn compare_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(a), Some(b)) = (key_arg(scope, args.get(0)), key_arg(scope, args.get(1))) else { return };
    rv.set_int32(a.cmp(&b) as i32);
}

// ── Key paths on values (§2.5) ─────────────────────────────────────────────────────────────────────────────────────
// What "evaluate a key path on a value" reads off a Blob or a File (`size` / `type`, `name` / `lastModified`), which only
// the bindings hold: their `blobMember(value, identifier)`, undefined for a value or a name of none.
const BLOB_MEMBERS: [&str; 4] = ["size", "type", "name", "lastModified"];
fn is(units: &[u16], name: &str) -> bool {
    units.iter().copied().eq(name.encode_utf16())
}
fn dots(path: &[u16]) -> impl Iterator<Item = &[u16]> {
    path.split(|&u| u == u16::from(b'.'))
}
// "Evaluate a key path on a value": a list's each item's (an Array of them), the value itself for an empty path, and
// along a path's identifiers a string's or an Array's `length`, a Blob's or a File's member, an object's own property —
// None (failure) where there is none.
fn evaluate_key_path<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    key_path: &KeyPath,
    blob: v8::Local<'s, v8::Function>,
) -> Result<Option<v8::Local<'s, v8::Value>>, Thrown> {
    let path = match key_path {
        KeyPath::None => return Ok(None),
        KeyPath::Path(path) => path,
        KeyPath::List(paths) => {
            let mut items = Vec::with_capacity(paths.len());
            for path in paths {
                let Some(item) = evaluate_key_path(scope, value, &KeyPath::Path(path.clone()), blob)? else { return Ok(None) };
                items.push(item);
            }
            return Ok(Some(v8::Array::new_with_elements(scope, &items).into()));
        }
    };
    if path.is_empty() {
        return Ok(Some(value));
    }
    let mut value = value;
    for identifier in dots(path) {
        if let Ok(s) = v8::Local::<v8::String>::try_from(value) {
            if !is(identifier, "length") {
                return Ok(None);
            }
            value = v8::Number::new(scope, s.length() as f64).into();
            continue;
        }
        if let Some(array) = v8::Local::<v8::Array>::try_from(value).ok().filter(|_| is(identifier, "length")) {
            value = v8::Number::new(scope, f64::from(array.length())).into();
            continue;
        }
        let Ok(object) = v8::Local::<v8::Object>::try_from(value) else { return Ok(None) };
        let name = v8::String::new_from_two_byte(scope, identifier, v8::NewStringType::Normal).ok_or(Thrown)?;
        if BLOB_MEMBERS.iter().any(|m| is(identifier, m)) {
            let receiver = v8::undefined(scope).into();
            let member = blob.call(scope, receiver, &[value, name.into()]).ok_or(Thrown)?;
            if !member.is_undefined() {
                value = member;
                continue;
            }
        }
        if !object.has_own_property(scope, name.into()).ok_or(Thrown)? {
            return Ok(None);
        }
        value = object.get(scope, name.into()).ok_or(Thrown)?;
    }
    Ok(Some(value))
}
// "Extract a key from a value using a key path" — a multiEntry index's, "… to a multiEntry key": None for failure (no
// value), Some(None) for an invalid key.
fn extract_key<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    key_path: &KeyPath,
    multi_entry: bool,
    blob: v8::Local<'s, v8::Function>,
) -> Result<Option<Option<Key>>, Thrown> {
    let Some(found) = evaluate_key_path(scope, value, key_path, blob)? else { return Ok(None) };
    let key = if multi_entry { multi_entry_key(scope, found)? } else { value_to_key(scope, found, &mut Vec::new())? };
    Ok(Some(key))
}
// The keys a value is indexed under in an index: none (no key, or an invalid one), one, or a multiEntry index's several.
fn index_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    key_path: &KeyPath,
    multi_entry: bool,
    blob: v8::Local<'s, v8::Function>,
) -> Result<Vec<Key>, Thrown> {
    Ok(match extract_key(scope, value, key_path, multi_entry, blob)? {
        Some(Some(Key::Array(keys))) if multi_entry => keys,
        Some(Some(key)) => vec![key],
        _ => Vec::new(),
    })
}
fn store_key_path(store: u32) -> KeyPath {
    with(|s| s.stores.get(&store).map_or(KeyPath::None, |st| st.key_path.clone()))
}
fn blob_arg<'s>(args: &v8::FunctionCallbackArguments<'s>, i: i32) -> Option<v8::Local<'s, v8::Function>> {
    v8::Local::<v8::Function>::try_from(args.get(i)).ok()
}
// "Check that a key could be injected into a value" along a key path: every identifier but the last an object's own
// property, or missing (made as it is injected), down to an object.
fn can_inject<'s>(scope: &mut v8::PinScope<'s, '_>, mut value: v8::Local<'s, v8::Value>, key_path: &KeyPath) -> Result<bool, Thrown> {
    let KeyPath::Path(path) = key_path else { return Ok(false) };
    let identifiers: Vec<&[u16]> = dots(path).collect();
    for identifier in &identifiers[..identifiers.len() - 1] {
        let Some(object) = v8::Local::<v8::Object>::try_from(value).ok().filter(|_| !value.is_function()) else { return Ok(false) };
        let Some(name) = v8::String::new_from_two_byte(scope, identifier, v8::NewStringType::Normal) else { return Err(Thrown) };
        match object.has_own_property(scope, name.into()) {
            Some(true) => {}
            Some(false) => return Ok(true),
            None => return Err(Thrown),
        }
        let Some(next) = object.get(scope, name.into()) else { return Err(Thrown) };
        value = next;
    }
    Ok(value.is_object() && !value.is_function())
}
// "Inject a key into a value" along a key path — each identifier but the last made an object where the value has none,
// the last the key converted to a value, each a data property defined.
fn inject<'s>(scope: &mut v8::PinScope<'s, '_>, value: v8::Local<'s, v8::Value>, key_path: &KeyPath, key: &Key) {
    let KeyPath::Path(path) = key_path else { return };
    let identifiers: Vec<&[u16]> = dots(path).collect();
    let Ok(mut object) = v8::Local::<v8::Object>::try_from(value) else { return };
    for identifier in &identifiers[..identifiers.len() - 1] {
        let Some(name) = v8::String::new_from_two_byte(scope, identifier, v8::NewStringType::Normal) else { return };
        if object.has_own_property(scope, name.into()) != Some(true) {
            let made = v8::Object::new(scope);
            object.create_data_property(scope, name.into(), made.into());
        }
        let Some(next) = object.get(scope, name.into()).and_then(|v| v8::Local::<v8::Object>::try_from(v).ok()) else { return };
        object = next;
    }
    let Some(name) = v8::String::new_from_two_byte(scope, identifiers[identifiers.len() - 1], v8::NewStringType::Normal) else { return };
    let value = key_to_value(scope, key);
    object.create_data_property(scope, name.into(), value);
}
// "Convert a key to a value": a number or a string itself, a date a new Date, binary a new ArrayBuffer, an array a new
// Array of its keys' values.
fn key_to_value<'s>(scope: &mut v8::PinScope<'s, '_>, key: &Key) -> v8::Local<'s, v8::Value> {
    match key {
        Key::Date(ms) => v8::Date::new(scope, *ms).map_or_else(|| v8::undefined(scope).into(), Into::into),
        Key::Binary(bytes) => {
            let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes.clone()).make_shared();
            v8::ArrayBuffer::with_backing_store(scope, &store).into()
        }
        Key::Array(keys) => {
            let items: Vec<v8::Local<v8::Value>> = keys.iter().map(|k| key_to_value(scope, k)).collect();
            v8::Array::new_with_elements(scope, &items).into()
        }
        _ => key_value(scope, key),
    }
}

// ── Stores and indexes ──────────────────────────────────────────────────────────────────────────────────────────────
// __dom.idbStore(store) -> [name, keyPath, autoIncrement, index names]: a store's schema (undefined for none; a deleted
// store has no index names).
fn store_info(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let store = id_arg(scope, &args, 0);
    // (…a deleted one's index names none)
    let found = with(|s| {
        let live = s.store_live(store);
        s.stores.get(&store).map(|st| (st.name.clone(), st.key_path.clone(), st.current.is_some(), if live { st.index_names.keys().cloned().collect() } else { Vec::new() }))
    });
    let Some((name, key_path, auto_increment, index_names)) = found else { return };
    let items = [name_value(scope, &name), key_path_value(scope, &key_path), v8::Boolean::new(scope, auto_increment).into(), names_value(scope, index_names)];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// What `createIndex()` refuses (§4.5), in the order its steps check: an index of the name (ConstraintError), a key path
// that is not valid (SyntaxError), a list key path that is multiEntry (InvalidAccessError).
const INDEX_EXISTS: i32 = -1;
const INDEX_BAD_KEY_PATH: i32 = -2;
const INDEX_MULTI_ENTRY_LIST: i32 = -3;

// __dom.idbIndexCreate(store, name, keyPath, unique, multiEntry) -> a new index's number, empty until `idbPopulate`, or
// what refuses it (`INDEX_*`, negative).
fn index_create(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let store = id_arg(scope, &args, 0);
    let Some(name) = name_arg(scope, args.get(1)) else { return rv.set_int32(INDEX_EXISTS) };
    let key_path = key_path_arg(scope, args.get(2));
    let (unique, multi_entry) = (args.get(3).is_true(), args.get(4).is_true());
    let id = with(|s| {
        if s.stores.get(&store).is_none_or(|st| st.index_names.contains_key(&name)) {
            return Err(INDEX_EXISTS);
        }
        if !key_path.is_valid() {
            return Err(INDEX_BAD_KEY_PATH);
        }
        if multi_entry && matches!(key_path, KeyPath::List(_)) {
            return Err(INDEX_MULTI_ENTRY_LIST);
        }
        let id = s.next_id();
        let st = s.stores.get_mut(&store).expect("looked up");
        st.index_names.insert(name.clone(), id);
        st.indexes.insert(id, Index { name, key_path, unique, multi_entry, populated: false, entries: BTreeSet::new() });
        Ok(id)
    });
    match id {
        Ok(id) => rv.set_uint32(id),
        Err(code) => rv.set_int32(code),
    }
}
// __dom.idbIndexDelete(store, name) -> the number of the index of the name deleted (0 for none): the store has it no
// more, but a write before its deletion runs in the transaction's order still keeps to it (`idbIndexRetire`).
fn index_delete(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let store = id_arg(scope, &args, 0);
    let Some(name) = name_arg(scope, args.get(1)) else { return rv.set_uint32(0) };
    let id = with(|s| s.stores.get_mut(&store).and_then(|st| st.index_names.remove(&name)));
    rv.set_uint32(id.unwrap_or(0));
}
// __dom.idbIndexRetire(store, index): a deleted index's deletion run — its records gone.
fn index_retire(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (store, index) = (id_arg(scope, &args, 0), id_arg(scope, &args, 1));
    with(|s| {
        if let Some(st) = s.stores.get_mut(&store) {
            if !st.index_names.values().any(|&i| i == index) {
                st.indexes.remove(&index);
            }
        }
    });
}
// __dom.idbIndexRename(store, index, name) -> whether it took the name (none of the store's other indexes has it).
fn index_rename(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (store, index) = (id_arg(scope, &args, 0), id_arg(scope, &args, 1));
    let Some(name) = name_arg(scope, args.get(2)) else { return rv.set_bool(false) };
    let took = with(|s| {
        let Some(st) = s.stores.get_mut(&store) else { return false };
        let Some(old) = st.indexes.get(&index).map(|i| i.name.clone()) else { return false };
        if old == name {
            return true;
        }
        if st.index_names.contains_key(&name) {
            return false;
        }
        st.index_names.remove(&old);
        st.index_names.insert(name.clone(), index);
        if let Some(i) = st.indexes.get_mut(&index) {
            i.name = name;
        }
        true
    });
    rv.set_bool(took);
}
// __dom.idbIndexId(store, name) -> the number of the store's index of that name, or 0 for none.
fn index_id(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let store = id_arg(scope, &args, 0);
    let Some(name) = name_arg(scope, args.get(1)) else { return rv.set_uint32(0) };
    let id = with(|s| s.stores.get(&store).and_then(|st| st.index_names.get(&name).copied()));
    rv.set_uint32(id.unwrap_or(0));
}
// __dom.idbIndex(store, index) -> [name, keyPath, unique, multiEntry]: an index's schema (undefined for none).
fn index_info(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (store, index) = (id_arg(scope, &args, 0), id_arg(scope, &args, 1));
    let found = with(|s| s.stores.get(&store).and_then(|st| st.indexes.get(&index)).map(|i| (i.name.clone(), i.key_path.clone(), i.unique, i.multi_entry)));
    let Some((name, key_path, unique, multi_entry)) = found else { return };
    let items = [name_value(scope, &name), key_path_value(scope, &key_path), v8::Boolean::new(scope, unique).into(), v8::Boolean::new(scope, multi_entry).into()];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// Whether store `store` has index `index` — neither it nor its store deleted (beside `Registry::store_live`, which
// cannot see a store's indexes).
impl Registry {
    pub(crate) fn index_live(&self, store: u32, index: u32) -> bool {
        self.store_live(store) && self.stores[&store].index_names.values().any(|&i| i == index)
    }
}
// __dom.idbKeyGiven(store, key) -> the key a page gave `put` / `add` (undefined for none), converted ("add or put"
// steps 6 to 8): a DataError thrown for one given to a store of in-line keys, none to one of out-of-line keys and no
// key generator, and an invalid one — whatever a Get in its conversion throws, thrown.
fn key_given<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::FunctionCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let store = id_arg(scope, &args, 0);
    let (in_line, generates) = with(|s| s.stores.get(&store).map_or((false, false), |st| (st.key_path != KeyPath::None, st.current.is_some())));
    if args.get(1).is_undefined() {
        if !in_line && !generates {
            throw_named(scope, "DataError", "The object store uses out-of-line keys and has no key generator and the key parameter was not provided.");
        }
        return;
    }
    if in_line {
        return throw_named(scope, "DataError", "The object store uses in-line keys and the key parameter was provided.");
    }
    match value_to_key(scope, args.get(1), &mut Vec::new()) {
        Ok(Some(key)) => rv.set(key_value(scope, &key)),
        Ok(None) => throw_named(scope, "DataError", "The parameter is not a valid key."),
        Err(Thrown) => {}
    }
}
// __dom.idbRecordKey(store, value, key, blobMember) -> the key a write of `value` (its clone) is of ("add or put" step
// 11): the one given, where the store's keys are out of line; else the one its key path extracts — undefined for one
// the store generates and can inject. A DataError thrown for a value that has none of these.
fn record_key<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::FunctionCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let store = id_arg(scope, &args, 0);
    let key_path = store_key_path(store);
    if key_path == KeyPath::None {
        return rv.set(args.get(2));
    }
    let Some(blob) = blob_arg(&args, 3) else { return };
    let refused = match extract_key(scope, args.get(1), &key_path, false, blob) {
        Ok(Some(Some(key))) => return rv.set(key_value(scope, &key)),
        Ok(Some(None)) => "Evaluating the object store's key path yielded a value that is not a valid key.",
        Ok(None) if with(|s| s.stores.get(&store).is_none_or(|st| st.current.is_none())) => "Evaluating the object store's key path did not yield a value.",
        Ok(None) => match can_inject(scope, args.get(1), &key_path) {
            Ok(false) => "A generated key could not be inserted into the value.",
            Ok(true) | Err(Thrown) => return,
        },
        Err(Thrown) => return,
    };
    throw_named(scope, "DataError", refused);
}
// __dom.idbUpdatesKey(store, value, key, blobMember): a cursor's `update()` of the record at `key` to `value` (its
// clone) checked: a DataError thrown where the store's keys are in line and the value's is another one, or none.
fn updates_key<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::FunctionCallbackArguments<'s>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let key_path = store_key_path(id_arg(scope, &args, 0));
    if key_path == KeyPath::None {
        return;
    }
    let (Some(key), Some(blob)) = (key_arg(scope, args.get(2)), blob_arg(&args, 3)) else { return };
    match extract_key(scope, args.get(1), &key_path, false, blob) {
        Ok(Some(Some(found))) if found == key => {}
        Ok(_) => throw_named(
            scope,
            "DataError",
            "Failed to execute 'update' on 'IDBCursor': The effective object store of this cursor uses in-line keys and evaluating the key path of the value parameter results in a different value than the cursor's effective key.",
        ),
        Err(Thrown) => {}
    }
}

impl Store {
    // The record at `key` as it was before the transaction writing the store first wrote it, journaled.
    fn note(&mut self, key: &Key) {
        let Some(journal) = &mut self.journal else { return };
        if !journal.prior.contains_key(key) {
            journal.prior.insert(key.clone(), self.records.get(key).cloned());
        }
    }
    // A record put at `key`, and into its indexes.
    fn insert(&mut self, key: Key, record: Record) {
        for (index, keys) in &record.indexed {
            if let Some(i) = self.indexes.get_mut(index) {
                for k in keys {
                    i.entries.insert((k.clone(), key.clone()));
                }
            }
        }
        self.records.insert(key, record);
    }
    // What `journal` found put back.
    fn undo(&mut self, journal: Journal) {
        self.current = journal.current;
        for (key, prior) in journal.prior {
            self.remove(&key);
            if let Some(record) = prior {
                self.insert(key, record);
            }
        }
    }
    // The record at `key` taken out, and out of its indexes.
    fn remove(&mut self, key: &Key) {
        let Some(record) = self.records.remove(key) else { return };
        for (index, keys) in record.indexed {
            if let Some(index) = self.indexes.get_mut(&index) {
                for k in keys {
                    index.entries.remove(&(k, key.clone()));
                }
            }
        }
    }
    // Whether a unique index holds `k` for a record other than the one at `primary`.
    fn taken(&self, index: u32, k: &Key, primary: Option<&Key>) -> bool {
        let Some(index) = self.indexes.get(&index) else { return false };
        index
            .entries
            .range((Bound::Included((k.clone(), Key::Min)), Bound::Included((k.clone(), Key::Max))))
            .any(|(_, p)| primary.is_none_or(|primary| p != primary))
    }
}

// __dom.idbStoreRecord(store, tx, value, key, noOverwrite, blobMember) -> the key, converted to a value: "store a
// record into an object store", by transaction `tx` — its key the one given, or (undefined) the one the key generator
// is at, injected into the value where the store's keys are in line; the value serialized for storage and indexed under
// the keys it has in each index it goes into (those holding the store's records, a deleted one whose deletion has yet
// to run in the transaction's order among them — a write before the deletion still kept to a unique one). A
// ConstraintError thrown for a generator past 2^53 (its maximum: a double tells no larger number from it), an existing
// key with `noOverwrite`, or a unique index's key another record holds. Stored, the key generator moves past the key: a
// generated one, or a number given (2^53 and past it infinite).
fn store_record<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::FunctionCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (store, tx, value) = (id_arg(scope, &args, 0), id_arg(scope, &args, 1), args.get(2));
    let no_overwrite = args.get(4).is_true();
    let Some(blob) = blob_arg(&args, 5) else { return };
    journal(store, tx);
    let generated = args.get(3).is_undefined();
    let key = if generated {
        let Some(current) = with(|s| s.stores.get(&store).and_then(|st| st.current)) else { return };
        if current > MAX_GENERATED {
            return throw_named(scope, "ConstraintError", "The key generator has reached its maximum.");
        }
        let key = Key::Number(current);
        inject(scope, value, &store_key_path(store), &key);
        key
    } else {
        let Some(key) = key_arg(scope, args.get(3)) else { return };
        key
    };
    let Some(bytes) = crate::clone::storage_bytes(scope, value) else { return };
    let mut writes: Vec<(u32, KeyPath, bool)> = with(|s| {
        s.stores.get(&store).map(|st| st.indexes.iter().filter(|(_, i)| i.populated).map(|(id, i)| (*id, i.key_path.clone(), i.multi_entry)).collect()).unwrap_or_default()
    });
    writes.sort_by_key(|w| w.0);
    let mut indexed = Vec::with_capacity(writes.len());
    for (index, key_path, multi_entry) in writes {
        let Ok(keys) = index_keys(scope, value, &key_path, multi_entry, blob) else { return };
        indexed.push((index, keys));
    }
    let refused = with(|s| {
        let st = s.stores.get(&store)?;
        if no_overwrite && st.records.contains_key(&key) {
            return Some("A record with that key already exists.".to_owned());
        }
        indexed.iter().find_map(|(index, keys)| {
            let i = st.indexes.get(index).filter(|i| i.unique)?;
            let taken = keys.iter().any(|k| st.taken(*index, k, Some(&key)));
            taken.then(|| format!("Unable to add a key to the unique index '{}'.", String::from_utf16_lossy(&i.name)))
        })
    });
    if let Some(refused) = refused {
        return throw_named(scope, "ConstraintError", &refused);
    }
    let answer = key_to_value(scope, &key);
    with(|s| {
        let Some(st) = s.stores.get_mut(&store) else { return };
        if let Some(current) = st.current {
            let moved = if generated {
                Some(key_number(&key).unwrap_or(current))
            } else {
                key_number(&key).map(|n| n.min(MAX_GENERATED).floor()).filter(|&n| n >= current)
            };
            if let Some(n) = moved {
                st.current = Some(if n >= MAX_GENERATED { f64::INFINITY } else { n + 1.0 });
            }
        }
        st.note(&key);
        st.remove(&key);
        st.insert(key, Record { value: bytes.into(), indexed });
    });
    rv.set(answer);
}
fn key_number(key: &Key) -> Option<f64> {
    if let Key::Number(n) = key { Some(*n) } else { None }
}

// __dom.idbDelete(store, tx, range): the records in the range taken out, and out of their indexes, by transaction `tx`.
fn delete(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let store = id_arg(scope, &args, 0);
    let range = range_arg(scope, args.get(2));
    journal(store, id_arg(scope, &args, 1));
    with(|s| {
        let Some(st) = s.stores.get_mut(&store) else { return };
        let keys: Vec<Key> = Source::Store(st).in_range(&range).map(|(k, _)| k).collect();
        for k in keys {
            st.note(&k);
            st.remove(&k);
        }
    });
}

// ── Reading ─────────────────────────────────────────────────────────────────────────────────────────────────────────
// Bounds of (key, primary key) pairs: the greater of two lower bounds (an excluded one at the same pair), the lesser of
// two upper bounds — and whether a lower and an upper bound leave any pair between them.
type PairBound = Bound<(Key, Key)>;
fn tighter(a: PairBound, b: PairBound, lower: bool) -> PairBound {
    use Bound::*;
    let (av, bv) = match (&a, &b) {
        (Unbounded, _) => return b,
        (_, Unbounded) => return a,
        (Included(x) | Excluded(x), Included(y) | Excluded(y)) => (x.clone(), y.clone()),
    };
    match av.cmp(&bv) {
        Ordering::Equal => if matches!(a, Excluded(_)) { a } else { b },
        Ordering::Greater => if lower { a } else { b },
        Ordering::Less => if lower { b } else { a },
    }
}
fn nonempty(lower: &PairBound, upper: &PairBound) -> bool {
    use Bound::*;
    match (lower, upper) {
        (Unbounded, _) | (_, Unbounded) => true,
        (Included(l), Included(u)) => l <= u,
        (Included(l) | Excluded(l), Included(u) | Excluded(u)) => l < u,
    }
}
// …a bound of a store's own pairs — each record's key twice — as one of its keys: `(a, MIN)` and `(a, MAX)` fall
// either side of every pair of key `a`.
fn key_bound(b: &PairBound, lower: bool) -> Bound<Key> {
    use Bound::*;
    match b {
        Unbounded => Unbounded,
        Included((a, Key::Min)) | Excluded((a, Key::Min)) if lower => Included(a.clone()),
        Included((a, Key::Max)) | Excluded((a, Key::Max)) if !lower => Included(a.clone()),
        Included((a, _)) | Excluded((a, _)) => Excluded(a.clone()),
    }
}

// What a request or a cursor reads: a store's records — each its key twice, as (key, primary key) — or an index's.
enum Source<'a> {
    Store(&'a Store),
    Index(&'a Index),
}
impl<'a> Source<'a> {
    fn of(st: &'a Store, index: Option<u32>) -> Option<Source<'a>> {
        match index {
            None => Some(Source::Store(st)),
            Some(i) => st.indexes.get(&i).map(Source::Index),
        }
    }
    // Its pairs between two bounds, ascending.
    fn between(&self, lower: PairBound, upper: PairBound) -> Box<dyn DoubleEndedIterator<Item = (Key, Key)> + 'a> {
        if !nonempty(&lower, &upper) {
            return Box::new(std::iter::empty());
        }
        match self {
            Source::Index(i) => Box::new(i.entries.range((lower, upper)).cloned()),
            Source::Store(st) => {
                let (lo, hi) = (key_bound(&lower, true), key_bound(&upper, false));
                let empty = match (&lo, &hi) {
                    (Bound::Included(l), Bound::Included(u)) => l > u,
                    (Bound::Included(l) | Bound::Excluded(l), Bound::Included(u) | Bound::Excluded(u)) => l >= u,
                    _ => false,
                };
                if empty {
                    return Box::new(std::iter::empty());
                }
                Box::new(st.records.range((lo, hi)).map(|(k, _)| (k.clone(), k.clone())))
            }
        }
    }
    fn in_range(&self, range: &Range) -> Box<dyn DoubleEndedIterator<Item = (Key, Key)> + 'a> {
        self.between(range.lower_pair(), range.upper_pair())
    }
}

// A request's directions and what it reads of each record.
const NEXT: u32 = 0;
const NEXT_UNIQUE: u32 = 1;
const PREV: u32 = 2;
const PREV_UNIQUE: u32 = 3;
const READ_KEY: u32 = 0;
const READ_VALUE: u32 = 1;
const READ_RECORD: u32 = 2;

// A record's value read back in this realm, undefined for none: none where that threw.
fn stored_value<'s>(scope: &mut v8::PinScope<'s, '_>, value: Option<Arc<[u8]>>) -> Option<v8::Local<'s, v8::Value>> {
    match value {
        Some(bytes) => crate::clone::from_storage_bytes(scope, &bytes),
        None => Some(v8::undefined(scope).into()),
    }
}
// __dom.idbRetrieve(store, index, range, direction, count, type) -> a store's records — or an index's, each with the
// store record it references — in the range, in the direction, at most `count` (0: all), as `type` asks: each's primary
// key, converted to a value (`READ_KEY`), its value (`READ_VALUE`), or its key, its primary key and its value in turn
// (`READ_RECORD`); a unique direction one record of each key — `prevunique` the first of it. A value that cannot be
// read back throws.
fn retrieve(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let store = id_arg(scope, &args, 0);
    let index = index_arg(scope, &args, 1);
    let range = range_arg(scope, args.get(2));
    let direction = args.get(3).uint32_value(scope).unwrap_or(NEXT);
    let count = args.get(4).uint32_value(scope).unwrap_or(0) as usize;
    let read = args.get(5).uint32_value(scope).unwrap_or(READ_VALUE);
    let found = with(|s| {
        let st = s.stores.get(&store)?;
        let source = Source::of(st, index)?;
        let unique = matches!(direction, NEXT_UNIQUE | PREV_UNIQUE);
        // (…no more read than asked for, where a count bounds them and no key repeats need folding)
        let take = if count > 0 && !unique { count } else { usize::MAX };
        let mut pairs: Vec<(Key, Key)> = if direction >= PREV {
            source.in_range(&range).rev().take(take).collect()
        } else {
            source.in_range(&range).take(take).collect()
        };
        if unique {
            let mut kept: Vec<(Key, Key)> = Vec::new();
            for p in pairs {
                match kept.last_mut() {
                    Some(last) if last.0 == p.0 => {
                        if direction == PREV_UNIQUE {
                            *last = p;
                        }
                    }
                    _ => kept.push(p),
                }
            }
            pairs = kept;
        }
        if count > 0 {
            pairs.truncate(count);
        }
        let values: Vec<Option<Arc<[u8]>>> = pairs.iter().map(|(_, p)| (read != READ_KEY).then(|| st.records.get(p).map(|r| r.value.clone())).flatten()).collect();
        Some((pairs, values))
    });
    let Some((pairs, values)) = found else { return rv.set(v8::Array::new(scope, 0).into()) };
    let mut items: Vec<v8::Local<v8::Value>> = Vec::with_capacity(pairs.len());
    for ((key, primary), value) in pairs.iter().zip(values) {
        if read == READ_RECORD {
            items.push(key_to_value(scope, key));
        }
        if read != READ_VALUE {
            items.push(key_to_value(scope, primary));
        }
        if read != READ_KEY {
            let Some(value) = stored_value(scope, value) else { return };
            items.push(value);
        }
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.idbCount(store, index, range) -> how many records of it the range holds.
fn count(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let store = id_arg(scope, &args, 0);
    let index = index_arg(scope, &args, 1);
    let range = range_arg(scope, args.get(2));
    let n = with(|s| s.stores.get(&store).and_then(|st| Source::of(st, index)).map_or(0, |source| source.in_range(&range).count()));
    rv.set_uint32(n as u32);
}

// A cursor (§2.10, §4.8): its transaction, its source (a store, or an index of one), its range and direction, whether
// it reads keys only, its position (and an index cursor's object store position) — and whether it holds a record
// ("got value"), and where its iterations go, each as the `continue()` / `advance()` that queued it asked, in order
// (`pending`: a move a key's getter makes inside another's is a request of its own, which its own iteration reads).
#[derive(Clone)]
pub(crate) struct Cursor {
    pub(crate) tx: u32,
    store: u32,
    index: Option<u32>,
    range: Range,
    direction: u32,
    key_only: bool,
    position: Option<Key>,
    os_position: Option<Key>,
    got_value: bool,
    pending: VecDeque<(Option<Key>, Option<Key>, u32)>,
}

// "Iterate a cursor" over `source` `count` times from `position` (an index cursor's `os_position` too, in a direction
// that is no unique one), past `key` (and `primary`, continuing by primary key) where given: the record it lands on.
#[allow(clippy::too_many_arguments)]
fn iterate_source(
    source: &Source<'_>,
    indexed: bool,
    range: &Range,
    direction: u32,
    mut position: Option<Key>,
    mut os_position: Option<Key>,
    mut key: Option<Key>,
    mut primary: Option<Key>,
    count: u32,
) -> Option<(Key, Key)> {
    let forward = matches!(direction, NEXT | NEXT_UNIQUE);
    let unique = matches!(direction, NEXT_UNIQUE | PREV_UNIQUE);
    let mut found = None;
    for _ in 0..count.max(1) {
        let by_position = if unique || !indexed { None } else { os_position.clone() };
        found = if forward {
            // (…the first in the range at or past `key`, past the position)
            let mut lower = range.lower_pair();
            if let Some(k) = &key {
                lower = tighter(lower, Bound::Included((k.clone(), primary.clone().unwrap_or(Key::Min))), true);
            }
            if let Some(pos) = &position {
                lower = tighter(lower, Bound::Excluded((pos.clone(), by_position.clone().unwrap_or(Key::Max))), true);
            }
            source.between(lower, range.upper_pair()).next()
        } else {
            // (…the last in the range at or before `key`, before the position — `prevunique` the first of its key)
            let mut upper = range.upper_pair();
            if let Some(k) = &key {
                upper = tighter(upper, Bound::Included((k.clone(), primary.clone().unwrap_or(Key::Max))), false);
            }
            if let Some(pos) = &position {
                upper = tighter(upper, Bound::Excluded((pos.clone(), by_position.clone().unwrap_or(Key::Min))), false);
            }
            match source.between(range.lower_pair(), upper).next_back() {
                Some((k, _)) if direction == PREV_UNIQUE => {
                    let first = tighter(range.lower_pair(), Bound::Included((k, Key::Min)), true);
                    source.between(first, range.upper_pair()).next()
                }
                last => last,
            }
        };
        let (k, p) = found.clone()?;
        position = Some(k);
        os_position = Some(p);
        key = None;
        primary = None;
    }
    found
}

// __dom.idbCursorOpen(transaction, store, index, range, direction, keyOnly) -> a cursor's number: one of transaction
// `transaction`'s, over the store or the index (-1 none), holding no record yet — its first iteration is its request's.
fn cursor_open(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let tx = id_arg(scope, &args, 0);
    let store = id_arg(scope, &args, 1);
    let index = index_arg(scope, &args, 2);
    let range = range_arg(scope, args.get(3));
    let direction = args.get(4).uint32_value(scope).unwrap_or(NEXT);
    let key_only = args.get(5).is_true();
    let id = with(|s| {
        let id = s.next_id();
        let cursor = Cursor { tx, store, index, range, direction, key_only, position: None, os_position: None, got_value: false, pending: VecDeque::new() };
        s.cursors.insert(id, cursor);
        id
    });
    rv.set_uint32(id);
}

// What a `continue()`, a `continuePrimaryKey()` or an `advance()` of a cursor asks (`idbCursorMove`), and why one may
// not, in the order IDB §4.8 checks (after the transaction's activity and the source's deletion, the bindings').
const MOVE_ADVANCE: u32 = 0;
const MOVE_CONTINUE: u32 = 1;
const MOVE_CONTINUE_PRIMARY_KEY: u32 = 2;
const MOVE_OK: u32 = 0;
const REFUSED_NOT_HOLDING: u32 = 1; // InvalidStateError: being iterated, or past its end
const REFUSED_NOT_PAST: u32 = 2; // DataError: the key is not past the position
const REFUSED_NOT_INDEX: u32 = 3; // InvalidAccessError: continuePrimaryKey of a store's cursor
const REFUSED_DIRECTION: u32 = 4; // InvalidAccessError: continuePrimaryKey in a unique direction
const REFUSED_INVALID_KEY: u32 = 5; // DataError: no key
enum Converted {
    Key(Key),
    Absent,
    Invalid,
    Thrown,
}

// __dom.idbCursorMove(cursor, how, key, primaryKey | count) -> MOVE_OK, the cursor holding no record now and its next
// iteration set; else why not (`REFUSED_*`). The keys are the page's values, converted here in the steps' order;
// whatever a Get in their conversion throws is thrown.
fn cursor_move<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::FunctionCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = id_arg(scope, &args, 0);
    let how = args.get(1).uint32_value(scope).unwrap_or(MOVE_CONTINUE);
    let Some(c) = with(|s| s.cursors.get(&id).cloned()) else { return rv.set_uint32(REFUSED_NOT_HOLDING) };
    if how == MOVE_CONTINUE_PRIMARY_KEY {
        if c.index.is_none() {
            return rv.set_uint32(REFUSED_NOT_INDEX);
        }
        if !matches!(c.direction, NEXT | PREV) {
            return rv.set_uint32(REFUSED_DIRECTION);
        }
    }
    if !c.got_value {
        return rv.set_uint32(REFUSED_NOT_HOLDING);
    }
    // (…a key the page gave converted: absent where `continue()` was given none)
    let mut convert = |i: i32| -> Converted {
        let v = args.get(i);
        if v.is_undefined() && how == MOVE_CONTINUE {
            return Converted::Absent;
        }
        match value_to_key(scope, v, &mut Vec::new()) {
            Ok(Some(k)) => Converted::Key(k),
            Ok(None) => Converted::Invalid,
            Err(Thrown) => Converted::Thrown,
        }
    };
    let forward = matches!(c.direction, NEXT | NEXT_UNIQUE);
    let pending = match how {
        MOVE_ADVANCE => (None, None, args.get(2).uint32_value(scope).unwrap_or(1)),
        MOVE_CONTINUE => {
            let key = match convert(2) {
                Converted::Key(k) => Some(k),
                Converted::Absent => None,
                Converted::Invalid => return rv.set_uint32(REFUSED_INVALID_KEY),
                Converted::Thrown => return,
            };
            if let (Some(k), Some(pos)) = (&key, &c.position) {
                if if forward { k <= pos } else { k >= pos } {
                    return rv.set_uint32(REFUSED_NOT_PAST);
                }
            }
            (key, None, 1)
        }
        _ => {
            // (…the key, then the primary key: an invalid one refused before the other is read)
            let key = match convert(2) {
                Converted::Key(k) => k,
                Converted::Thrown => return,
                _ => return rv.set_uint32(REFUSED_INVALID_KEY),
            };
            let primary = match convert(3) {
                Converted::Key(p) => p,
                Converted::Thrown => return,
                _ => return rv.set_uint32(REFUSED_INVALID_KEY),
            };
            let (pos, os) = (c.position.clone().unwrap_or(Key::Min), c.os_position.clone().unwrap_or(Key::Min));
            let before = if forward { key < pos || (key == pos && primary <= os) } else { key > pos || (key == pos && primary >= os) };
            if before {
                return rv.set_uint32(REFUSED_NOT_PAST);
            }
            (Some(key), Some(primary), 1)
        }
    };
    with(|s| {
        if let Some(c) = s.cursors.get_mut(&id) {
            c.got_value = false;
            c.pending.push_back(pending);
        }
    });
    rv.set_uint32(MOVE_OK);
}

// __dom.idbCursorIterate(cursor) -> [key, primaryKey, value] or null: "iterate a cursor" as its last move asked (its
// first iteration once) — the record it lands on and holds, its value read back unless it reads keys only (undefined);
// null past the range's end, the cursor then holding none.
fn cursor_iterate(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = id_arg(scope, &args, 0);
    let found = with(|s| {
        // (…the move this iteration is of taken off first, whatever it finds: the queue keeps to its requests)
        let cursor = s.cursors.get_mut(&id)?;
        let (key, primary, count) = cursor.pending.pop_front().unwrap_or((None, None, 1));
        let c = cursor.clone();
        let st = s.stores.get(&c.store)?;
        let source = Source::of(st, c.index)?;
        let landed = iterate_source(&source, c.index.is_some(), &c.range, c.direction, c.position.clone(), c.os_position.clone(), key, primary, count);
        let value = landed.as_ref().and_then(|(_, p)| (!c.key_only).then(|| st.records.get(p).map(|r| r.value.clone())).flatten());
        let c = s.cursors.get_mut(&id)?;
        match &landed {
            Some((k, p)) => {
                c.position = Some(k.clone());
                c.os_position = Some(p.clone());
                c.got_value = true;
            }
            None => c.got_value = false,
        }
        landed.map(|(k, p)| (k, p, value))
    });
    let Some((k, p, value)) = found else { return rv.set_null() };
    let key = key_value(scope, &k);
    let primary = key_value(scope, &p);
    let Some(value) = stored_value(scope, value) else { return };
    rv.set(v8::Array::new_with_elements(scope, &[key, primary, value]).into());
}

// __dom.idbCursorHolds(cursor) -> whether it holds a record a write may change (`update()` / `delete()`): it holds
// one, and reads values.
fn cursor_holds(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = id_arg(scope, &args, 0);
    rv.set_bool(with(|s| s.cursors.get(&id).is_some_and(|c| c.got_value && !c.key_only)));
}

// __dom.idbPopulate(store, index, blobMember): a new index's records, each the keys a store record's value is indexed
// under, as the store stands — a ConstraintError thrown where a unique index would hold a key twice, and what reading a
// value back threw.
fn populate<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::FunctionCallbackArguments<'s>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (store, index) = (id_arg(scope, &args, 0), id_arg(scope, &args, 1));
    let Some(blob) = blob_arg(&args, 2) else { return };
    let found = with(|s| {
        let st = s.stores.get(&store)?;
        let i = st.indexes.get(&index)?;
        let records: Vec<(Key, Arc<[u8]>)> = st.records.iter().map(|(k, r)| (k.clone(), r.value.clone())).collect();
        Some((i.key_path.clone(), i.multi_entry, records))
    });
    let Some((key_path, multi_entry, records)) = found else { return };
    let mut entries = Vec::with_capacity(records.len());
    for (primary, bytes) in records {
        v8::scope!(let scope, scope);
        let Some(value) = crate::clone::from_storage_bytes(scope, &bytes) else { return };
        let Ok(keys) = index_keys(scope, value, &key_path, multi_entry, v8::Local::new(scope, blob)) else { return };
        entries.push((primary, keys));
    }
    let took = with(|s| {
        let Some(st) = s.stores.get_mut(&store) else { return false };
        for (primary, keys) in entries {
            let unique = st.indexes.get(&index).is_some_and(|i| i.unique);
            if unique && keys.iter().any(|k| st.taken(index, k, None)) {
                return false;
            }
            if let Some(i) = st.indexes.get_mut(&index) {
                for k in &keys {
                    i.entries.insert((k.clone(), primary.clone()));
                }
            }
            if let Some(record) = st.records.get_mut(&primary) {
                record.indexed.push((index, keys));
            }
        }
        if let Some(i) = st.indexes.get_mut(&index) {
            i.populated = true;
        }
        true
    });
    if !took {
        throw_named(scope, "ConstraintError", "Unable to create the unique index: the object store holds records that share a key in it.");
    }
}

// What transaction `tx` — the one transaction that may write the store — finds before its first write into it kept,
// which its abort puts back (`undo_transaction`) and its commit lets go (`keep_transaction`).
fn journal(store: u32, tx: u32) {
    with(|s| {
        // (…once a transaction: its first write into the store journaled, every later one already in it)
        if let Some(st) = s.stores.get_mut(&store).filter(|st| st.journal.as_ref().is_none_or(|j| j.tx != tx)) {
            st.journal = Some(Journal::of(st, tx));
        }
    });
}
// …and kept: its journals let go (it committed).
pub(crate) fn keep_transaction(reg: &mut Registry, tx: u32) {
    for st in reg.stores.values_mut() {
        st.journal.take_if(|j| j.tx == tx);
    }
}
// What transaction `tx` wrote, put back in every store it wrote (its agent gone mid-transaction, or aborted).
pub(crate) fn undo_transaction(reg: &mut Registry, tx: u32) {
    for st in reg.stores.values_mut() {
        if let Some(journal) = st.journal.take_if(|j| j.tx == tx) {
            st.undo(journal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // "A valid key path": identifiers by ID_Start / ID_Continue joined by dots, the empty string, a non-empty list.
    #[test]
    fn key_paths_are_identifiers_joined_by_dots() {
        let p = |t: &str| KeyPath::Path(t.encode_utf16().collect());
        for valid in ["", "a", "a.b", "$x._y", "é.ü1", "a\u{200C}b"] {
            assert!(p(valid).is_valid(), "{valid:?}");
        }
        for invalid in ["1a", "a.", ".a", "a..b", "a b", "a-b", "\u{200C}a"] {
            assert!(!p(invalid).is_valid(), "{invalid:?}");
        }
        assert!(!KeyPath::Path(vec![0xD800]).is_valid());
        assert!(KeyPath::List(vec!["a".encode_utf16().collect(), Vec::new()]).is_valid());
        assert!(!KeyPath::List(vec![]).is_valid() && !KeyPath::List(vec!["1".encode_utf16().collect()]).is_valid());
    }

    // "Compare two keys": array > binary > string > date > number, then by value.
    #[test]
    fn keys_order_by_type_then_value() {
        let s = |t: &str| Key::String(t.encode_utf16().collect());
        let mut keys = vec![Key::Array(vec![]), Key::Binary(vec![1]), s("a"), Key::Date(0.0), Key::Number(1.0), Key::Number(-1.0)];
        keys.sort();
        assert_eq!(keys, vec![Key::Number(-1.0), Key::Number(1.0), Key::Date(0.0), s("a"), Key::Binary(vec![1]), Key::Array(vec![])]);
        assert!(Key::Array(vec![Key::Number(1.0)]) > Key::Array(vec![]));
        assert_eq!(Key::Number(0.0), Key::Number(-0.0));
        assert!(Key::Min < Key::Number(f64::NEG_INFINITY) && Key::Max > Key::Array(vec![]));
    }

    // An abort puts back each record a transaction wrote, its index entries and the key generator — and only those.
    #[test]
    fn a_journal_puts_back_what_was_written() {
        let n = Key::Number;
        let record = |i: f64| Record { value: Arc::from(vec![i as u8]), indexed: vec![(7, vec![n(i * 10.0)])] };
        let mut st = Store::new(DbKey::default(), Vec::new(), KeyPath::None, true);
        st.current = Some(3.0);
        st.indexes.insert(7, Index { name: Vec::new(), key_path: KeyPath::None, unique: true, multi_entry: false, populated: true, entries: BTreeSet::new() });
        st.insert(n(1.0), record(1.0));
        st.insert(n(2.0), record(2.0));
        let before = (st.records.keys().cloned().collect::<Vec<_>>(), st.indexes[&7].entries.clone());
        st.journal = Some(Journal::of(&st, 1));
        // (…an overwrite, a delete, a new record twice written, a generator moved)
        for (key, value) in [(1.0, 5.0), (3.0, 6.0), (3.0, 8.0)] {
            st.note(&n(key));
            st.remove(&n(key));
            st.insert(n(key), record(value));
        }
        st.note(&n(2.0));
        st.remove(&n(2.0));
        st.current = Some(9.0);
        let journal = st.journal.take().expect("begun");
        assert_eq!(journal.prior.len(), 3);
        st.undo(journal);
        assert_eq!((st.records.keys().cloned().collect::<Vec<_>>(), st.indexes[&7].entries.clone()), before);
        assert_eq!(&*st.records[&n(1.0)].value, &[1u8]);
        assert_eq!(st.current, Some(3.0));
    }
}
