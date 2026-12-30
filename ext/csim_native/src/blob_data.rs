// A Blob's bytes (File API §3): an immutable run of a byte buffer only the engine holds, on a handle the bindings' Blob
// keeps in its slots (blob.js) — made of its parts once, sliced without a copy (a slice is the same buffer, another run
// of it), and read as a script asks for them. The buffer is an ArrayBuffer no script is handed, so the collector counts
// it as any array, and it lives while some blob's handle does. A File the user picked from disk (§4: one "backed by a
// file on the user's file system") is a run of that file instead, read from it when its bytes are asked for — whichever
// input it was picked for, whichever realm reads it, and whatever that input was given since — as the file was when it
// was picked (§4's snapshot state): a read of one changed since fails with a NotReadableError, of one gone with a
// NotFoundError (§3.3 "read operation" on a file that "has been modified on disk since the File object reference is
// created" / "cannot be found"; Chrome does so, Firefox reads what is there now), and so does every use of its bytes —
// a body it is sent as, a blob it is made part of.

use std::cell::UnsafeCell;
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use v8::cppgc::{GarbageCollected, Visitor};

// The wrapper tag `Object::wrap` / `unwrap` file the handle under (webcrypto.rs' KEY_TAG 17).
const TAG: u16 = 18;

// What marks an object as a blob's bytes (its internal field 0).
static BRAND: u8 = 0;

// What a blob's bytes are a run of: the engine's buffer, or a picked file — its path, and the size and modification
// time it was picked with.
enum Source {
    Buffer(UnsafeCell<v8::TracedReference<v8::Object>>),
    File(Picked),
}
#[derive(Clone)]
#[cfg_attr(test, derive(Default))]
pub(crate) struct Picked {
    path: PathBuf,
    size: usize,
    modified: Option<std::time::SystemTime>,
}
// Why a picked file's bytes cannot be read: it is not there, or is no longer the file that was picked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Unreadable {
    NotFound,
    Changed,
}

impl Unreadable {
    // The DOMException a read fails with (File API §7.1).
    pub(crate) fn name(self) -> &'static str {
        match self {
            Unreadable::NotFound => "NotFoundError",
            Unreadable::Changed => "NotReadableError",
        }
    }
    fn of(error: &std::io::Error) -> Unreadable {
        if error.kind() == std::io::ErrorKind::NotFound { Unreadable::NotFound } else { Unreadable::Changed }
    }
    // …thrown, in this realm.
    fn throw(self, scope: &mut v8::PinScope<'_, '_>) {
        let words = match self {
            Unreadable::NotFound => "A requested file or directory could not be found at the time an operation was processed.",
            Unreadable::Changed => "The requested file could not be read, typically due to permission problems that have occurred after a reference to a file was acquired.",
        };
        if let Some(message) = v8::String::new(scope, words) {
            crate::clone::throw_dom_exception(scope, message, self.name());
        }
    }
}

impl Picked {
    fn at(path: PathBuf) -> Picked {
        let found = std::fs::metadata(&path).ok();
        Picked { size: found.as_ref().map_or(0, |m| m.len() as usize), modified: found.and_then(|m| m.modified().ok()), path }
    }
    // The run `start..start + len` of the file, where it is the file that was picked still.
    fn read(&self, start: usize, len: usize) -> Result<Vec<u8>, Unreadable> {
        let mut file = std::fs::File::open(&self.path).map_err(|e| Unreadable::of(&e))?;
        let now = file.metadata().map_err(|e| Unreadable::of(&e))?;
        if now.len() as usize != self.size || now.modified().ok() != self.modified {
            return Err(Unreadable::Changed);
        }
        let mut run = Vec::with_capacity(len);
        if len > 0 {
            file.seek(SeekFrom::Start(start as u64)).map_err(|e| Unreadable::of(&e))?;
            file.take(len as u64).read_to_end(&mut run).map_err(|e| Unreadable::of(&e))?;
        }
        Ok(run)
    }
    pub(crate) fn read_whole(&self) -> Result<Vec<u8>, Unreadable> {
        self.read(0, self.size)
    }
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }
    // What names it to the host, which reads it where a form's submission carries it (`from_reference`'s argument): its
    // path's bytes, then its size and its modification time — seconds and nanoseconds since the epoch, -1 for none —
    // as three little-endian 64-bit numbers.
    fn reference(&self) -> Vec<u8> {
        let since = self.modified.and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok());
        let mut out = self.path.as_os_str().as_bytes().to_vec();
        out.extend((self.size as u64).to_le_bytes());
        out.extend(since.map_or(-1, |d| d.as_secs() as i64).to_le_bytes());
        out.extend(since.map_or(0, |d| u64::from(d.subsec_nanos())).to_le_bytes());
        out
    }
    pub(crate) fn from_reference(reference: &[u8]) -> Option<Picked> {
        let at = reference.len().checked_sub(24)?;
        let number = |k: usize| u64::from_le_bytes(reference[at + k * 8..at + k * 8 + 8].try_into().unwrap_or_default());
        let secs = number(1) as i64;
        let modified = (secs >= 0).then(|| std::time::UNIX_EPOCH + std::time::Duration::new(secs as u64, number(2) as u32));
        Some(Picked { path: PathBuf::from(OsString::from_vec(reference[..at].to_vec())), size: number(0) as usize, modified })
    }
}

pub(crate) struct BlobHandle {
    source: Source,
    start: usize,
    len: usize,
}

unsafe impl GarbageCollected for BlobHandle {
    fn trace(&self, visitor: &mut Visitor) {
        if let Source::Buffer(buffer) = &self.source {
            // SAFETY: the collector reads the reference as TracedReference's barriers allow; nothing here hands one out.
            visitor.trace(unsafe { &*buffer.get() });
        }
    }
    fn get_name(&self) -> &'static std::ffi::CStr {
        c"BlobHandle"
    }
}

impl BlobHandle {
    // Its bytes, copied out — or why they cannot be read: a picked file gone from the disk, or changed there.
    fn bytes(&self, scope: &mut v8::PinScope<'_, '_>) -> Result<Vec<u8>, Unreadable> {
        match &self.source {
            Source::Buffer(buffer) => {
                // SAFETY: the main thread reads the reference; nothing else writes it meanwhile.
                let buffer = unsafe { (*buffer.get()).get(scope) }.and_then(|b| v8::Local::<v8::ArrayBuffer>::try_from(b).ok());
                let Some(buffer) = buffer else { return Ok(Vec::new()) };
                let store = buffer.get_backing_store();
                Ok(store.get(self.start..self.start + self.len).map_or_else(Vec::new, |run| run.iter().map(std::cell::Cell::get).collect()))
            }
            Source::File(picked) => picked.read(self.start, self.len),
        }
    }
    // …or None, the DOMException that says why thrown.
    fn bytes_or_throw(&self, scope: &mut v8::PinScope<'_, '_>) -> Option<Vec<u8>> {
        self.bytes(scope).map_err(|unreadable| unreadable.throw(scope)).ok()
    }

    // The same source, for another run of it.
    fn source(&self, scope: &mut v8::PinScope<'_, '_>) -> Option<Source> {
        match &self.source {
            Source::Buffer(buffer) => {
                // SAFETY: the main thread reads the reference; nothing else writes it meanwhile.
                let buffer = unsafe { (*buffer.get()).get(scope) }?;
                Some(buffer_source(scope, buffer))
            }
            Source::File(picked) => Some(Source::File(picked.clone())),
        }
    }
}

// A buffer as a blob's source: a reference of its own to it.
fn buffer_source(scope: &mut v8::PinScope<'_, '_>, buffer: v8::Local<'_, v8::Object>) -> Source {
    let reference = UnsafeCell::new(v8::TracedReference::empty());
    // SAFETY: the reference is the source's own, written before anything else can read it.
    unsafe { (*reference.get()).reset(scope, Some(buffer)) };
    Source::Buffer(reference)
}

// A blob's bytes object over the run `start..start + len` of `source`.
fn blob_object<'s>(scope: &mut v8::PinScope<'s, '_>, source: Source, start: usize, len: usize) -> v8::Local<'s, v8::Value> {
    let kept = crate::dom::dom(scope).blob_data_template.clone();
    let template = match kept {
        Some(t) => v8::Local::new(scope, t),
        None => {
            let t = v8::ObjectTemplate::new(scope);
            t.set_internal_field_count(1);
            let global = v8::Global::new(scope, t);
            crate::dom::dom(scope).blob_data_template = Some(global);
            t
        }
    };
    let Some(obj) = template.new_instance(scope) else { return v8::undefined(scope).into() };
    let brand = v8::External::new(scope, std::ptr::addr_of!(BRAND) as *mut std::ffi::c_void);
    obj.set_internal_field(0, brand.into());
    let handle = BlobHandle { source, start, len };
    let heap = scope.get_cpp_heap().expect("a blob's bytes are made only on an isolate with a C++ heap");
    // SAFETY: the handle is moved onto the cppgc heap and its pointer straight into the wrapper, which traces it.
    unsafe {
        let ptr = v8::cppgc::make_garbage_collected(heap, handle);
        v8::Object::wrap::<TAG, BlobHandle>(scope, obj, &ptr);
    }
    obj.into()
}

// The handle `value` wraps, or None for anything that is no blob's bytes object (the brand first: `unwrap` reads garbage
// from an object it never wrapped).
fn handle<'h>(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<&'h BlobHandle> {
    let obj = v8::Local::<v8::Object>::try_from(value).ok().filter(|o| o.internal_field_count() == 1)?;
    let field = obj.get_internal_field(scope, 0)?;
    let brand = v8::Local::<v8::Value>::try_from(field).ok().and_then(|v| v8::Local::<v8::External>::try_from(v).ok())?;
    if brand.value() as *const u8 != std::ptr::addr_of!(BRAND) {
        return None;
    }
    // SAFETY: a branded object was made by `blob_object`, which wrapped a BlobHandle under TAG; the handle lives while its
    // object, the argument, does — through this op.
    let ptr = unsafe { v8::Object::unwrap::<TAG, BlobHandle>(scope, obj)? };
    Some(unsafe { &*(ptr.as_ref() as *const BlobHandle) })
}

// The bytes `value` gives an op that takes a blob's: a blob's bytes object's, or a view's, and no bytes for anything
// else — or None, after throwing the DOMException a read of them fails with, for a picked file's that cannot be read:
// the op makes nothing of bytes it does not have.
pub(crate) fn bytes_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<Vec<u8>> {
    if let Some(h) = handle(scope, value) {
        return h.bytes_or_throw(scope);
    }
    let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) else { return Some(Vec::new()) };
    let mut run = vec![0; view.byte_length()];
    let copied = view.copy_contents(&mut run);
    run.truncate(copied);
    Some(run)
}

// …or, read by the engine for itself (a blob URL's blob a navigation takes: blob_urls.rs `navigation_blob`,
// `carry_navigation_blob`), None for no blob's bytes object or bytes that cannot be read — a picked file's gone from the disk —
// nothing thrown.
pub(crate) fn readable(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<Vec<u8>> {
    handle(scope, value)?.bytes(scope).ok()
}

// The bytes of the blob's bytes object `value`, copied out, as `bytes_arg` gives them — `Err` for anything else: what
// an op that also takes a view asks first (a body's bytes, fetch.js).
pub(crate) fn handle_bytes(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Result<Option<Vec<u8>>, ()> {
    handle(scope, value).map(|h| h.bytes_or_throw(scope)).ok_or(())
}

// A Uint8Array of `bytes`, a script's to keep.
pub(crate) fn byte_array<'s>(scope: &mut v8::PinScope<'s, '_>, bytes: Vec<u8>) -> v8::Local<'s, v8::Value> {
    let len = bytes.len();
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, len).map_or_else(|| v8::undefined(scope).into(), Into::into)
}

// A blob's bytes object holding `bytes`, in a buffer of their own.
fn owning<'s>(scope: &mut v8::PinScope<'s, '_>, bytes: Vec<u8>) -> v8::Local<'s, v8::Value> {
    let len = bytes.len();
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    let source = buffer_source(scope, buffer.into());
    blob_object(scope, source, 0, len)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "blobMake", make_op);
    crate::dom::register(scope, ns, "blobSlice", slice_op);
    crate::dom::register(scope, ns, "blobSize", size_op);
    crate::dom::register(scope, ns, "blobBytes", bytes_op);
    crate::dom::register(scope, ns, "blobFile", file_op);
    crate::dom::register(scope, ns, "blobFileReference", file_reference_op);
    crate::dom::register(scope, ns, "blobFileOf", file_of_op);
}

// __dom.blobMake(parts, native) -> a blob's bytes, its parts' (§3.1 "process blob parts") in order: a string's UTF-8
// (blob_rules.rs `blob_text`, its line endings the native ones where `native`), another blob's bytes object's as they
// are, a buffer's or a view's — none of a detached one's. One blob's bytes alone are that blob's, its buffer shared. A
// RangeError for more than a buffer holds, asked before a part is copied.
fn make_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(parts) = v8::Local::<v8::Array>::try_from(args.get(0)) else { return };
    let native = args.get(1).is_true();
    if parts.length() == 1 {
        if let Some(part) = parts.get_index(scope, 0).filter(|p| handle(scope, *p).is_some()) {
            return rv.set(part);
        }
    }
    // (…a string's UTF-8 no shorter than its UTF-16 is in units)
    let least = (0..parts.length()).filter_map(|i| {
        let part = parts.get_index(scope, i)?;
        let text = v8::Local::<v8::String>::try_from(part).map(|text| text.length());
        text.or_else(|_| v8::Local::<v8::ArrayBufferView>::try_from(part).map(|view| view.byte_length()))
            .or_else(|_| v8::Local::<v8::ArrayBuffer>::try_from(part).map(|buffer| buffer.byte_length()))
            .ok()
            .or_else(|| handle(scope, part).map(|h| h.len))
    });
    let least = least.fold(0, usize::saturating_add);
    if exceeds_buffer(scope, least) {
        return;
    }
    let mut bytes = Vec::new();
    for i in 0..parts.length() {
        let Some(part) = parts.get_index(scope, i) else { continue };
        if let Ok(text) = v8::Local::<v8::String>::try_from(part) {
            // (…its UTF-8 straight off the engine's string, a lone surrogate U+FFFD: the USVString's)
            let text = crate::blob_rules::blob_text(text.to_rust_string_lossy(scope), native);
            // (…a blob of one string, a worker's source, its bytes as they are)
            if bytes.is_empty() { bytes = text } else { bytes.extend(text) }
        } else if handle(scope, part).is_some() || part.is_array_buffer_view() {
            // (…a picked file's that cannot be read: no blob is made of it)
            let Some(part) = bytes_arg(scope, part) else { return };
            bytes.extend(part);
        } else if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(part) {
            let store = buffer.get_backing_store();
            bytes.extend(store.iter().take(buffer.byte_length()).map(std::cell::Cell::get));
        }
        if exceeds_buffer(scope, bytes.len()) {
            return;
        }
    }
    rv.set(owning(scope, bytes));
}
// Whether `len` bytes are more than one buffer holds, the RangeError an ArrayBuffer of that size is refused with thrown.
fn exceeds_buffer(scope: &mut v8::PinScope<'_, '_>, len: usize) -> bool {
    let exceeds = i32::try_from(len).is_err();
    if exceeds {
        let message = v8::String::new(scope, "Array buffer allocation failed").unwrap();
        let error = v8::Exception::range_error(scope, message);
        scope.throw_exception(error);
    }
    exceeds
}

// __dom.blobSlice(bytes, start, len) -> the run `start..start + len` of a blob's bytes (blob_rules.rs `slice_range`'s,
// within them), its buffer shared — a picked file's its file's still, unread.
fn slice_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let start = (args.get(1).number_value(scope).unwrap_or(0.0) as usize).min(h.len);
    let len = (args.get(2).number_value(scope).unwrap_or(0.0) as usize).min(h.len - start);
    let Some(source) = h.source(scope) else { return };
    rv.set(blob_object(scope, source, h.start + start, len));
}

// __dom.blobSize(bytes) -> how many there are.
fn size_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_double(handle(scope, args.get(0)).map_or(0.0, |h| h.len as f64));
}

// __dom.blobBytes(bytes) -> a Uint8Array of a copy of them, a script's to keep — the DOMException a read fails with
// thrown where they cannot be read (a picked file gone from the disk, or changed there).
fn bytes_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(bytes) = handle(scope, args.get(0)).map_or_else(|| Some(Vec::new()), |h| h.bytes_or_throw(scope)) {
        rv.set(byte_array(scope, bytes));
    }
}

// __dom.blobFile(path) -> the bytes of a file the user picked (`attach_file`'s, a `drop`'s): the file at `path` — the
// path's own bytes, a Uint8Array: a file system names a file in bytes, which are no text — as it is now, being picked:
// its size and its modification time, which a later read holds it to.
fn file_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(path) = v8::Local::<v8::ArrayBufferView>::try_from(args.get(0)) else { return };
    let mut bytes = vec![0; path.byte_length()];
    let copied = path.copy_contents(&mut bytes);
    bytes.truncate(copied);
    let picked = Picked::at(PathBuf::from(OsString::from_vec(bytes)));
    let size = picked.size;
    rv.set(blob_object(scope, Source::File(picked), 0, size));
}

// __dom.blobFileReference(bytes) -> what names the picked file `bytes` are the whole of to the host (`Picked::reference`,
// a Uint8Array), null for any other blob's: what a form submission hands the host rather than read (form-fields.js
// `serializeEntryList`), and a structured clone carries rather than copy (structured-clone.js).
fn file_reference_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(h) = handle(scope, args.get(0)) else { return };
    if let Source::File(picked) = &h.source {
        if h.start == 0 && h.len == picked.size {
            rv.set(byte_array(scope, picked.reference()));
        }
    }
}
// __dom.blobFileOf(reference) -> the bytes of the picked file `reference` names, as it was picked: another realm's File
// of the same file (a structured clone's).
fn file_of_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(args.get(0)) else { return };
    let mut bytes = vec![0; view.byte_length()];
    let copied = view.copy_contents(&mut bytes);
    bytes.truncate(copied);
    let Some(picked) = Picked::from_reference(&bytes) else { return };
    let size = picked.size;
    rv.set(blob_object(scope, Source::File(picked), 0, size));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_file_reads_as_it_was_picked_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("csim-picked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f.bin");
        std::fs::write(&path, b"0123456789").unwrap();
        let picked = Picked::at(path.clone());
        assert_eq!(picked.read(2, 3).as_deref(), Ok(&b"234"[..]));
        // (…named to the host and back, the same snapshot)
        let again = Picked::from_reference(&picked.reference()).unwrap();
        assert_eq!((again.path.clone(), again.size, again.modified), (picked.path.clone(), picked.size, picked.modified));
        assert_eq!(again.read(0, 10).as_deref(), Ok(&b"0123456789"[..]));
        // (…grown, or written again at the same size at another time: no longer the file picked)
        std::fs::write(&path, b"0123456789ABCDEF").unwrap();
        assert_eq!(picked.read(0, 10), Err(Unreadable::Changed));
        std::fs::write(&path, b"abcdefghij").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        assert_eq!(picked.read(0, 10), Err(Unreadable::Changed));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(picked.read(0, 10), Err(Unreadable::NotFound));
        assert_eq!((Unreadable::NotFound.name(), Unreadable::Changed.name()), ("NotFoundError", "NotReadableError"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
