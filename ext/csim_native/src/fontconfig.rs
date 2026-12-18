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
// (`font::face_name`). None where the file is not there. A named INSTANCE of a variable font — fontconfig's answer for
// its bold — is indexed past its face, in the index's high half: the face it is an instance of is the low half's, set at
// its default instance, the font's axes not being applied. (Read as a collection's member, the whole index named no
// face of the file, and the family's bold text fell to the standard font.)
fn face_of(fc: &Fc, p: *const Pattern) -> Option<String> {
    let file = strings(fc, p, c"file").into_iter().next().filter(|f| std::path::Path::new(f).exists())?;
    let index = integer(fc, p, c"index").unwrap_or(0);
    Some(crate::font::face_name(&file, (index.max(0) & 0xffff) as u32))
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
// A named instance of a variable font is none: its face at its default instance is not the font the name is, and a
// `local()` that names it goes on to the source after it.
pub(crate) fn font_listed(pattern: &str) -> Option<String> {
    let fc = fc().ok()?;
    let face = |&font: &*mut Pattern| integer(fc, font, c"index").is_none_or(|index| index >> 16 == 0).then(|| face_of(fc, font)).flatten();
    listing(fc, pattern, &[c"file", c"index"], |fonts| fonts.iter().find_map(face))?
}

// The families a face (`font::face_name`) is listed under, its first family first.
pub(crate) fn face_families(face: &str) -> Option<Vec<String>> {
    let fc = fc().ok()?;
    let (file, index) = crate::font::face_file(face);
    listing(fc, &format!(":file={}:index={index}", escaped(file)), &[c"family"], |fonts| Some(strings(fc, *fonts.first()?, c"family")).filter(|families| !families.is_empty()))?
}

// A face of a family as fontconfig lists it: the face (`font::face_name`) and its width, slant and weight, fontconfig's
// (`percent_of_width`, `SLANT_*`, `css_weight`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listed {
    pub(crate) face: String,
    pub(crate) width: i32,
    pub(crate) slant: i32,
    pub(crate) weight: i32,
}
pub(crate) const SLANT_ROMAN: i32 = 0;
pub(crate) const SLANT_ITALIC: i32 = 100;
pub(crate) const SLANT_OBLIQUE: i32 = 110;

// The faces of the family `family` a browser sets text in — the scalable ones of an SFNT's outlines — each with the
// width, the slant and the weight it has ONE of. A variable font's file lists none: fontconfig has it as the face with
// its ranges, as each named instance (indexed past the face, in the index's high half) and as its default instance
// besides — a row like a static face's, of one weight, which is no face of that weight alone. Such a font is what
// fontconfig matches it as: the second list, the variable fonts' files.
pub(crate) fn family_faces(family: &str) -> (Vec<Listed>, Vec<String>) {
    let Ok(fc) = fc() else { return Default::default() };
    let objects = [c"file", c"index", c"width", c"slant", c"weight", c"fontformat"];
    let read = |fonts: &[*mut Pattern]| {
        let file = |font: *mut Pattern| strings(fc, font, c"file").into_iter().next();
        let fixed = |font: *mut Pattern| Some((integer(fc, font, c"width")?, integer(fc, font, c"slant")?, integer(fc, font, c"weight")?));
        let varies = |&font: &*mut Pattern| fixed(font).is_none() || integer(fc, font, c"index").is_some_and(|index| index >> 16 != 0);
        let variable: std::collections::HashSet<String> = fonts.iter().filter(|font| varies(font)).filter_map(|&font| file(font)).collect();
        let listed = |&font: &*mut Pattern| {
            strings(fc, font, c"fontformat").iter().any(|format| format == "TrueType" || format == "CFF").then_some(())?;
            (!variable.contains(&file(font)?)).then_some(())?;
            let (width, slant, weight) = fixed(font)?;
            Some(Listed { face: face_of(fc, font)?, width, slant, weight })
        };
        let faces = fonts.iter().filter_map(listed).collect();
        (faces, variable.into_iter().collect())
    };
    listing(fc, &format!(":family={}:scalable=True", escaped(family)), &objects, read).unwrap_or_default()
}

// fontconfig's weights and the CSS (OpenType) weights they stand for, ascending — `FcWeightFromOpenTypeDouble`'s table,
// a weight between two of its entries as far between theirs.
const WEIGHTS: [(f64, f64); 12] = [
    (0.0, 100.0),
    (40.0, 200.0),
    (50.0, 300.0),
    (55.0, 350.0),
    (75.0, 380.0),
    (80.0, 400.0),
    (100.0, 500.0),
    (180.0, 600.0),
    (200.0, 700.0),
    (205.0, 800.0),
    (210.0, 900.0),
    (215.0, 1000.0),
];
// The CSS weight a fontconfig weight stands for…
pub(crate) fn css_weight(weight: f64) -> f64 {
    interpolated(weight, WEIGHTS)
}
// …and the fontconfig weight a CSS one is asked as.
pub(crate) fn weight_of_css(weight: f64) -> f64 {
    interpolated(weight, WEIGHTS.map(|(fc, css)| (css, fc)))
}
fn interpolated(x: f64, table: [(f64, f64); 12]) -> f64 {
    let x = x.clamp(table[0].0, table[11].0);
    let above = table.iter().position(|&(from, _)| from >= x).unwrap_or(11).max(1);
    let ((x0, y0), (x1, y1)) = (table[above - 1], table[above]);
    y0 + (x - x0) * (y1 - y0) / (x1 - x0)
}
// A fontconfig width as the CSS percentage it stands for (fontconfig rounds the half ones down: 62.5% is its 63).
pub(crate) fn percent_of_width(width: i32) -> f64 {
    match width {
        63 => 62.5,
        87 => 87.5,
        113 => 112.5,
        w => f64::from(w),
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
    let c = CString::new(pattern).ok()?;
    // SAFETY: a NUL-terminated pattern parsed into one we own; an object set we own, naming what is read; the listing's
    // set ours, its patterns live until it is destroyed, read before that.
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
        if set.is_null() {
            return None;
        }
        let fonts = if (*set).fonts.is_null() { &[][..] } else { std::slice::from_raw_parts((*set).fonts, (*set).count.max(0) as usize) };
        let out = read(fonts);
        (fc.font_set_destroy)(set);
        Some(out)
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
        assert_eq!(family_faces("No Such Family Anywhere"), Default::default());
    }

    #[test]
    fn a_weight_is_fontconfig_s_or_css_s_as_its_own_table_maps_them() {
        assert_eq!([0.0, 80.0, 100.0, 180.0, 200.0, 210.0].map(css_weight), [100.0, 400.0, 500.0, 600.0, 700.0, 900.0]);
        assert_eq!([1.0, 100.0, 400.0, 450.0, 500.0, 550.0, 700.0, 1000.0].map(weight_of_css), [0.0, 0.0, 80.0, 90.0, 100.0, 140.0, 200.0, 215.0]);
        assert_eq!(css_weight(weight_of_css(375.0)), 375.0);
    }
}
