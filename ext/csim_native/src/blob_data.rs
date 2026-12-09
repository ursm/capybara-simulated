// A Blob's bytes (File API §3): an immutable run of a byte buffer only the engine holds, on a handle the bindings' Blob
// keeps in its slots (blob.js) — made of its parts once, sliced without a copy (a slice is the same buffer, another run
// of it), and read as a script asks for them. The buffer is an ArrayBuffer no script is handed, so the collector counts
// it as any array, and it lives while some blob's handle does. A File the user picked from disk (§4: one "backed by a
// file on the user's file system") is a run of that file instead, read from it when its bytes are asked for — whichever
// input it was picked for, whichever realm reads it, and whatever that input was given since.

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

// What a blob's bytes are a run of: the engine's buffer, or a picked file — its path, and the size it was picked with.
enum Source {
    Buffer(UnsafeCell<v8::TracedReference<v8::Object>>),
    File { path: PathBuf, size: usize },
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
    // Its bytes, copied out — none where they cannot be read: a picked file gone from the disk (what is left of one
    // that shrank since, as far as its run reaches).
    fn bytes(&self, scope: &mut v8::PinScope<'_, '_>) -> Option<Vec<u8>> {
        match &self.source {
            Source::Buffer(buffer) => {
                // SAFETY: the main thread reads the reference; nothing else writes it meanwhile.
                let buffer = unsafe { (*buffer.get()).get(scope) }.and_then(|b| v8::Local::<v8::ArrayBuffer>::try_from(b).ok());
                let Some(buffer) = buffer else { return Some(Vec::new()) };
                let store = buffer.get_backing_store();
                Some(store.get(self.start..self.start + self.len).map_or_else(Vec::new, |run| run.iter().map(std::cell::Cell::get).collect()))
            }
            Source::File { path, .. } => {
                let mut file = std::fs::File::open(path).ok()?;
                let mut run = Vec::with_capacity(self.len);
                if self.len > 0 {
                    file.seek(SeekFrom::Start(self.start as u64)).ok()?;
                    file.take(self.len as u64).read_to_end(&mut run).ok()?;
                }
                Some(run)
            }
        }
    }

    // The same source, for another run of it.
    fn source(&self, scope: &mut v8::PinScope<'_, '_>) -> Option<Source> {
        match &self.source {
            Source::Buffer(buffer) => {
                // SAFETY: the main thread reads the reference; nothing else writes it meanwhile.
                let buffer = unsafe { (*buffer.get()).get(scope) }?;
                Some(buffer_source(scope, buffer))
            }
            Source::File { path, size } => Some(Source::File { path: path.clone(), size: *size }),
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

// The bytes `value` gives an op that takes a blob's: a blob's bytes object's (none of a picked file's that cannot be
// read), or a view's — none for anything else.
pub(crate) fn bytes_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Vec<u8> {
    if let Some(h) = handle(scope, value) {
        return h.bytes(scope).unwrap_or_default();
    }
    let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) else { return Vec::new() };
    let mut run = vec![0; view.byte_length()];
    let copied = view.copy_contents(&mut run);
    run.truncate(copied);
    run
}

// The bytes of the blob's bytes object `value`, copied out — none for anything else: what an op that also takes a view
// asks first (a body's bytes, fetch.js).
pub(crate) fn handle_bytes(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<Vec<u8>> {
    handle(scope, value).map(|h| h.bytes(scope).unwrap_or_default())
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

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    crate::dom::register(scope, ns, "blobMake", make_op, context_id);
    crate::dom::register(scope, ns, "blobSlice", slice_op, context_id);
    crate::dom::register(scope, ns, "blobSize", size_op, context_id);
    crate::dom::register(scope, ns, "blobBytes", bytes_op, context_id);
    crate::dom::register(scope, ns, "blobFile", file_op, context_id);
    crate::dom::register(scope, ns, "blobFilePath", file_path_op, context_id);
}

// __dom.blobMake(parts, native) -> a blob's bytes, its parts' (§3.1 "process blob parts") in order: a string's UTF-8
// (blob_rules.rs `blob_text`, its line endings the native ones where `native`), another blob's bytes object's as they
// are, a buffer's or a view's — none of a detached one's. One blob's bytes alone are that blob's, its buffer shared.
fn make_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(parts) = v8::Local::<v8::Array>::try_from(args.get(0)) else { return };
    let native = args.get(1).is_true();
    if parts.length() == 1 {
        if let Some(part) = parts.get_index(scope, 0).filter(|p| handle(scope, *p).is_some()) {
            return rv.set(part);
        }
    }
    let mut bytes = Vec::new();
    for i in 0..parts.length() {
        let Some(part) = parts.get_index(scope, i) else { continue };
        if part.is_string() {
            bytes.extend(crate::blob_rules::blob_text(&crate::dom::utf16_arg(scope, part), native));
        } else if handle(scope, part).is_some() || part.is_array_buffer_view() {
            bytes.extend(bytes_arg(scope, part));
        } else if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(part) {
            let store = buffer.get_backing_store();
            bytes.extend(store.iter().take(buffer.byte_length()).map(std::cell::Cell::get));
        }
    }
    rv.set(owning(scope, bytes));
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

// __dom.blobBytes(bytes) -> a Uint8Array of a copy of them, a script's to keep — null where they cannot be read (a picked
// file gone from the disk: a read of it fails with a NotReadableError).
fn bytes_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    match handle(scope, args.get(0)).map_or_else(|| Some(Vec::new()), |h| h.bytes(scope)) {
        Some(bytes) => rv.set(byte_array(scope, bytes)),
        None => rv.set_null(),
    }
}

// __dom.blobFile(path, size) -> the bytes of a file the user picked (`attach_file`'s, a `drop`'s): the `size` bytes of
// the file at `path` — the path's own bytes, a Uint8Array: a file system names a file in bytes, which are no text — as
// the host found it when it was picked.
fn file_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(path) = v8::Local::<v8::ArrayBufferView>::try_from(args.get(0)) else { return };
    let mut bytes = vec![0; path.byte_length()];
    let copied = path.copy_contents(&mut bytes);
    bytes.truncate(copied);
    let size = args.get(1).number_value(scope).unwrap_or(0.0).max(0.0) as usize;
    rv.set(blob_object(scope, Source::File { path: PathBuf::from(OsString::from_vec(bytes)), size }, 0, size));
}

// __dom.blobFilePath(bytes) -> the path (its bytes, a Uint8Array) of the picked file `bytes` are the whole of, null for
// any other blob's: what a form submission names to the host rather than read (form-fields.js `serializeEntryList`).
fn file_path_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(h) = handle(scope, args.get(0)) else { return };
    if let Source::File { path, size } = &h.source {
        if h.start == 0 && h.len == *size {
            rv.set(byte_array(scope, path.as_os_str().as_bytes().to_vec()));
        }
    }
}

