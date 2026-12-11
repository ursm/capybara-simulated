// fontconfig, the library Chrome resolves a font family through on Linux, opened at load (`require`): a pattern matched
// as fc-match matches it — parsed, substituted by this machine's rules and the defaults, matched against its fonts —
// the family a pattern's substitution puts first, which is how Skia tells a family fontconfig answered from one it
// ignored for its fallback, and the font listed under a name of its own (a `local()` source's).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::OnceLock;

type Pattern = c_void;

// An FcFontSet: the patterns a listing answers with.
#[repr(C)]
struct FontSet {
    count: c_int,
    _capacity: c_int,
    fonts: *mut *mut Pattern,
}
const RESULT_MATCH: c_int = 0;
const MATCH_PATTERN: c_int = 0;

struct Fc {
    _lib: libloading::Library,
    name_parse: unsafe extern "C" fn(*const c_char) -> *mut Pattern,
    config_substitute: unsafe extern "C" fn(*mut c_void, *mut Pattern, c_int) -> c_int,
    default_substitute: unsafe extern "C" fn(*mut Pattern),
    font_match: unsafe extern "C" fn(*mut c_void, *mut Pattern, *mut c_int) -> *mut Pattern,
    get_string: unsafe extern "C" fn(*const Pattern, *const c_char, c_int, *mut *const c_char) -> c_int,
    get_integer: unsafe extern "C" fn(*const Pattern, *const c_char, c_int, *mut c_int) -> c_int,
    object_set_create: unsafe extern "C" fn() -> *mut c_void,
    object_set_add: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,
    object_set_destroy: unsafe extern "C" fn(*mut c_void),
    font_list: unsafe extern "C" fn(*mut c_void, *mut Pattern, *mut c_void) -> *mut FontSet,
    font_set_match: unsafe extern "C" fn(*mut c_void, *mut *mut FontSet, c_int, *mut Pattern, *mut c_int) -> *mut Pattern,
    font_set_destroy: unsafe extern "C" fn(*mut FontSet),
    destroy: unsafe extern "C" fn(*mut Pattern),
}
// SAFETY: fontconfig's matching entry points are thread-safe (its configuration is reference-counted and locked, since
// 2.10); the struct holds only the library and function pointers into it.
unsafe impl Send for Fc {}
unsafe impl Sync for Fc {}

impl Fc {
    fn open() -> Result<Fc, String> {
        // (…on macOS, where Homebrew's prefix is on no loader path: its two prefixes, then MacPorts')
        let names: &[&str] = if cfg!(target_vendor = "apple") {
            &["libfontconfig.1.dylib", "/opt/homebrew/lib/libfontconfig.1.dylib", "/usr/local/lib/libfontconfig.1.dylib", "/opt/local/lib/libfontconfig.1.dylib"]
        } else {
            &["libfontconfig.so.1"]
        };
        // SAFETY: loading fontconfig runs its constructors, which do nothing but set up the library.
        let lib = names.iter().find_map(|name| unsafe { libloading::Library::new(name) }.ok()).ok_or_else(|| format!("{} not found", names[0]))?;
        // SAFETY: each symbol is fontconfig's, with the signature fontconfig.h gives it.
        unsafe {
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get(concat!($name, "\0").as_bytes()).map_err(|e| format!("{}: {e}", $name))?
                };
            }
            let init: unsafe extern "C" fn() -> c_int = sym!("FcInit");
            if init() == 0 {
                return Err("FcInit failed: fontconfig could not load its configuration".into());
            }
            Ok(Fc {
                name_parse: sym!("FcNameParse"),
                config_substitute: sym!("FcConfigSubstitute"),
                default_substitute: sym!("FcDefaultSubstitute"),
                font_match: sym!("FcFontMatch"),
                get_string: sym!("FcPatternGetString"),
                get_integer: sym!("FcPatternGetInteger"),
                object_set_create: sym!("FcObjectSetCreate"),
                object_set_add: sym!("FcObjectSetAdd"),
                object_set_destroy: sym!("FcObjectSetDestroy"),
                font_list: sym!("FcFontList"),
                font_set_match: sym!("FcFontSetMatch"),
                font_set_destroy: sym!("FcFontSetDestroy"),
                destroy: sym!("FcPatternDestroy"),
                _lib: lib,
            })
        }
    }
}

fn fc() -> Result<&'static Fc, &'static String> {
    static FC: OnceLock<Result<Fc, String>> = OnceLock::new();
    FC.get_or_init(Fc::open).as_ref()
}

// Open fontconfig now, or say why it cannot be — the error `require` raises.
pub(crate) fn require() -> Result<(), String> {
    fc().map(|_| ()).map_err(|e| format!("capybara-simulated needs the fontconfig library ({e}); install fontconfig"))
}

// fontconfig's pattern syntax escaped out of a name: `-`, `:` and `,` are pattern syntax — a family called
// "Helvetica-Light" would parse as the family "Helvetica" at a size.
pub(crate) fn escaped(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '-' | ':' | ',' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// A parsed pattern, destroyed when dropped.
struct Owned(*mut Pattern);
impl Drop for Owned {
    fn drop(&mut self) {
        if let Ok(fc) = fc() {
            // SAFETY: a pattern fontconfig handed over, destroyed once.
            unsafe { (fc.destroy)(self.0) };
        }
    }
}

// `pattern` (fontconfig's syntax: `Arial:weight=200`) parsed and substituted by this machine's rules.
fn substituted(fc: &Fc, pattern: &str) -> Option<Owned> {
    let c = CString::new(pattern).ok()?;
    // SAFETY: a NUL-terminated pattern; the result is owned by the caller.
    let p = unsafe { (fc.name_parse)(c.as_ptr()) };
    if p.is_null() {
        return None;
    }
    // SAFETY: the current configuration (null) on a pattern we own.
    unsafe { (fc.config_substitute)(std::ptr::null_mut(), p, MATCH_PATTERN) };
    Some(Owned(p))
}
// The strings an object of `p` holds, in order.
fn strings(fc: &Fc, p: *const Pattern, object: &CStr) -> Vec<String> {
    let mut out = Vec::new();
    for id in 0.. {
        let mut s: *const c_char = std::ptr::null();
        // SAFETY: `p` is a live pattern; a string it returns lives as long as it does, and is copied out here.
        if unsafe { (fc.get_string)(p, object.as_ptr(), id, &mut s) } != RESULT_MATCH || s.is_null() {
            break;
        }
        out.push(unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned());
    }
    out
}

// The face a pattern fontconfig answered with is: its file, and its index there where the file is a collection
// (`font::face_name`). None where the file is not there.
fn face_of(fc: &Fc, p: *const Pattern) -> Option<String> {
    let file = strings(fc, p, c"file").into_iter().next().filter(|f| std::path::Path::new(f).exists())?;
    let index = integer(fc, p, c"index").unwrap_or(0);
    Some(crate::font::face_name(&file, index.max(0) as u32))
}

// The face `pattern` matches, as fc-match answers it, and its family names (a face may declare several).
pub(crate) fn font_match(pattern: &str) -> Option<(String, Vec<String>)> {
    let fc = fc().ok()?;
    let p = substituted(fc, pattern)?;
    let mut result = 0;
    // SAFETY: a pattern we own, defaults added, then matched against the current configuration's fonts.
    let matched = unsafe {
        (fc.default_substitute)(p.0);
        Owned((fc.font_match)(std::ptr::null_mut(), p.0, &mut result))
    };
    if matched.0.is_null() || result != RESULT_MATCH {
        return None;
    }
    Some((face_of(fc, matched.0)?, strings(fc, matched.0, c"family")))
}

// The family this machine's rules put first for `pattern`: what Skia calls the post-config family.
pub(crate) fn first_family(pattern: &str) -> Option<String> {
    let fc = fc().ok()?;
    strings(fc, substituted(fc, pattern)?.0, c"family").into_iter().next()
}

// The first face fontconfig LISTS for `pattern` (fc-list's question, no substitution and no fallback: `:fullname=Noto
// Sans Bold` is the fonts of that full name, none where there is none — a listing compares a name without its case).
pub(crate) fn font_listed(pattern: &str) -> Option<String> {
    let fc = fc().ok()?;
    listing(fc, pattern, &[c"file", c"index"], |fonts| fonts.iter().find_map(|&font| face_of(fc, font)))?
}

// The families a face (`font::face_name`) is listed under, its first family first, and its width.
pub(crate) fn face_family(face: &str) -> Option<(Vec<String>, i32)> {
    let fc = fc().ok()?;
    let (file, index) = crate::font::face_file(face);
    listing(fc, &format!(":file={}:index={index}", escaped(file)), &[c"family", c"width"], |fonts| {
        let font = *fonts.first()?;
        let families = strings(fc, font, c"family");
        (!families.is_empty()).then_some(())?;
        Some((families, integer(fc, font, c"width")?))
    })?
}

// The widths (fontconfig's: CSS Fonts' percentages, `87` for 87.5%) of the faces of the family `family`.
pub(crate) fn family_widths(family: &str) -> Vec<i32> {
    let Ok(fc) = fc() else { return Vec::new() };
    let mut widths: Vec<i32> = listing(fc, &format!(":family={}", escaped(family)), &[c"width"], |fonts| fonts.iter().filter_map(|&font| integer(fc, font, c"width")).collect()).unwrap_or_default();
    widths.sort_unstable();
    widths.dedup();
    widths
}

// The face fontconfig matches `pattern` to among the faces of `family` that are `width` wide alone — its weight and slant
// chosen there, as fc-match chooses them, where a match among all of the family's faces would cross to another width for
// a nearer one.
pub(crate) fn match_of_width(family: &str, width: i32, pattern: &str) -> Option<String> {
    let fc = fc().ok()?;
    let p = substituted(fc, pattern)?;
    let objects = [c"family", c"style", c"weight", c"slant", c"width", c"fontformat", c"scalable", c"file", c"index"];
    let set = list(fc, &format!(":family={}:width={width}", escaped(family)), &objects)?;
    // SAFETY: the pattern we own, its defaults added, matched against the listing's set — ours, destroyed once — whose
    // answer we then own.
    unsafe {
        (fc.default_substitute)(p.0);
        let mut sets = [set];
        let mut result = 0;
        let matched = Owned((fc.font_set_match)(std::ptr::null_mut(), sets.as_mut_ptr(), 1, p.0, &mut result));
        (fc.font_set_destroy)(set);
        if matched.0.is_null() || result != RESULT_MATCH {
            return None;
        }
        face_of(fc, matched.0)
    }
}

// The integer an object of `p` holds first.
fn integer(fc: &Fc, p: *const Pattern, object: &CStr) -> Option<i32> {
    let mut value = 0;
    // SAFETY: a live pattern; the integer is written where it holds one.
    (unsafe { (fc.get_integer)(p, object.as_ptr(), 0, &mut value) } == RESULT_MATCH).then_some(value)
}

// The fonts fontconfig lists for `pattern` with the `objects` named, read by `read` — None where the pattern does not
// parse.
fn listing<R>(fc: &Fc, pattern: &str, objects: &[&CStr], read: impl FnOnce(&[*mut Pattern]) -> R) -> Option<R> {
    // SAFETY: the set is ours, its patterns live until it is destroyed, read before that.
    unsafe {
        let set = list(fc, pattern, objects)?;
        let fonts = if (*set).fonts.is_null() { &[][..] } else { std::slice::from_raw_parts((*set).fonts, (*set).count.max(0) as usize) };
        let out = read(fonts);
        (fc.font_set_destroy)(set);
        Some(out)
    }
}
// …the listing's set itself, which the caller destroys.
fn list(fc: &Fc, pattern: &str, objects: &[&CStr]) -> Option<*mut FontSet> {
    let c = CString::new(pattern).ok()?;
    // SAFETY: a NUL-terminated pattern parsed into one we own; an object set we own, naming what is read; the listing's
    // set handed to the caller.
    unsafe {
        let p = (fc.name_parse)(c.as_ptr());
        if p.is_null() {
            return None;
        }
        let p = Owned(p);
        let set_of = (fc.object_set_create)();
        if set_of.is_null() {
            return None;
        }
        for object in objects {
            (fc.object_set_add)(set_of, object.as_ptr());
        }
        let set = (fc.font_list)(std::ptr::null_mut(), p.0, set_of);
        (fc.object_set_destroy)(set_of);
        (!set.is_null()).then_some(set)
    }
}

// Capybara::Simulated::Native.font_match(pattern) -> `[face, families]`, or nil where fontconfig matches nothing.
pub(crate) fn font_match_for_ruby(pattern: String) -> Option<(String, Vec<String>)> {
    font_match(&pattern)
}
// Capybara::Simulated::Native.font_listed(pattern) -> the first face fontconfig lists for it (`font_listed`), or nil.
pub(crate) fn font_listed_for_ruby(pattern: String) -> Option<String> {
    font_listed(&pattern)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_s_syntax_is_escaped_out_of_a_family_name() {
        assert_eq!(escaped(r"Helvetica-Light: a,b\c"), r"Helvetica\-Light\: a\,b\\c");
    }

    #[test]
    fn matches_as_fc_match_does() {
        let (face, families) = font_match("sans-serif").expect("a sans-serif face");
        assert!(std::path::Path::new(crate::font::face_file(&face).0).exists() && !families.is_empty());
        // (…a family fontconfig has no rule for is first of its own substitution)
        assert_eq!(first_family("No Such Family Anywhere").as_deref(), Some("No Such Family Anywhere"));
        // (…and a listing answers nothing for a name no font has, where a match never fails)
        assert_eq!(font_listed(":fullname=No Such Font Anywhere"), None);
        assert_eq!(font_listed(":family=No Such Family Anywhere"), None);
    }
}
