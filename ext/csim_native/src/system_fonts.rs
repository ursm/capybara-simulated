// The SYSTEM face of a CSS family: the installed font a browser on this machine sets it in, where no `@font-face` of the
// document's does (font_resolve.rs asks, and an SVG image's text: image_decode.rs) — fontconfig asked as Chrome asks it.
// A family stack is tried family by family (CSS Fonts 4 §5.2): a generic family resolves to the face of the family the
// browser asks for on its behalf, where it has one; a named one only where fontconfig's answer for the name is the
// name's own; and a stack none of whose families resolves is set in the browser's standard font. The faces installed do
// not change under a running process, so each answer is kept for it — the process's, no session's: a `reset!` asks
// nothing again.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::fontconfig::{first_family, font_listed, font_match};

// The standard font: what a stack none of whose families resolves is set in (Chrome's).
const STANDARD: &str = "Times New Roman";
// A browser's default for the proportional generics, NOT fontconfig's: Chrome asks for Arial / Times New Roman (which
// fontconfig substitutes with the metric-compatible Liberation faces), while a bare `fc-match sans-serif` here answers
// Noto Sans — measurably different advances (16 "i"s at 16px: Chrome 56.9, Liberation Sans 56.9, Noto Sans 66.0).
// `monospace` is its own name: Chrome's fixed-width default resolves through fontconfig, and the measured line boxes
// match fontconfig's answer, not Courier New's. Each of these three always resolves, to whatever fontconfig answers.
const DEFAULTS: [(&str, &str); 3] = [("sans-serif", "Arial"), ("serif", STANDARD), ("monospace", "monospace")];
// …and for the generics that are set in a family only where it is installed (Chrome's settings name Comic Sans MS and
// Impact; its `emoji` is the platform's colour emoji font), and are otherwise passed over as a name no font has is: a
// stack ending in `cursive` on a machine without Comic Sans MS is set in the standard font. The CSS Fonts mapping of a
// generic is the user agent's and the browsers split here — Firefox sets `cursive` / `fantasy` in fontconfig's own
// fallback — so Chrome's is taken, whose Skia-over-fontconfig model this file follows. Measured 2026-12-09, Chrome 158 /
// Firefox 162, 40 characters at 16px: `"Brush Script MT", cursive` 299.66x17 (Times New Roman's) / 327.48x22.
const WHERE_INSTALLED: [(&str, &str); 3] = [("cursive", "Comic Sans MS"), ("fantasy", "Impact"), ("emoji", "Noto Color Emoji")];
// The remaining generics — `ui-sans-serif`, `ui-serif`, `ui-monospace`, `ui-rounded`, `math`, `fangsong` — name nothing
// on Linux in Chrome or Firefox, and are passed over: Tailwind's `ui-monospace, SFMono-Regular, …, "Liberation Mono",
// monospace` is set in Liberation Mono (384x18 in both), no proportional fallback.
//
// `system-ui` is the system's UI font, which Blink knows by that NAME, a string of it too: fontconfig's own sans-serif
// here (Noto Sans: `system-ui` and `"system-ui"` 327.4x22 in Chrome and Firefox, against `sans-serif`'s Arial 313.86x17).
const SYSTEM_UI: &str = "system-ui";
// Blink retries a family it could not resolve under an ALTERNATE NAME — three pairs, both ways (`font_cache.cc`'s
// `AlternateFamilyName`). It is why `font-family: Helvetica` still renders in Arial's face on a Linux box that has
// neither: Chrome asks again for Arial, which fontconfig aliases to Liberation Sans.
const ALTERNATES: [(&str, &str); 6] = [
    ("arial", "Helvetica"),
    ("helvetica", "Arial"),
    ("courier", "Courier New"),
    ("courier new", "Courier"),
    ("times", STANDARD),
    ("times new roman", "Times"),
];
// The families Skia takes for one another whatever fontconfig's rules say of them: the metric-compatible replacements
// of the fonts the web names — `kFontEquivMap`, src/ports/SkFontConfigInterface_direct.cpp, as at the Skia revision
// Chromium pins (google/skia ee9a4efe0f33, read 2026-12-09), its classes in its order. A family the table has under
// two classes is of the first (`GetFontEquivClass` returns at its first row of the name), so Noto Serif CJK JP stands
// in for MS PMincho and not for MS Mincho.
const METRIC_COMPATIBLE: [&[&str]; 17] = [
    &["Arial", "Arimo", "Liberation Sans"],
    &["Times New Roman", "Tinos", "Liberation Serif"],
    &["Courier New", "Cousine", "Liberation Mono"],
    &["Symbol", "Symbol Neu"],
    &["MS PGothic", "ＭＳ Ｐゴシック", "Noto Sans CJK JP", "IPAPGothic", "MotoyaG04Gothic"],
    &["MS Gothic", "ＭＳ ゴシック", "Noto Sans Mono CJK JP", "IPAGothic", "MotoyaG04GothicMono"],
    &["MS PMincho", "ＭＳ Ｐ明朝", "Noto Serif CJK JP", "IPAPMincho", "MotoyaG04Mincho"],
    &["MS Mincho", "ＭＳ 明朝", "Noto Serif CJK JP", "IPAMincho", "MotoyaG04MinchoMono"],
    &["Simsun", "宋体", "Noto Serif CJK SC", "MSung GB18030", "Song ASC"],
    &["NSimsun", "新宋体", "Noto Serif CJK SC", "MSung GB18030", "N Song ASC"],
    &["Simhei", "黑体", "Noto Sans CJK SC", "MYingHeiGB18030", "MYingHeiB5HK"],
    &["PMingLiU", "新細明體", "Noto Serif CJK TC", "MSung B5HK"],
    &["MingLiU", "細明體", "Noto Serif CJK TC", "MSung B5HK"],
    &["PMingLiU_HKSCS", "新細明體_HKSCS", "Noto Serif CJK TC", "MSung B5HK"],
    &["MingLiU_HKSCS", "細明體_HKSCS", "Noto Serif CJK TC", "MSung B5HK"],
    &["Cambria", "Caladea"],
    &["Calibri", "Carlito"],
];
// …and the names a match is taken for whatever it is (`IsFallbackFontAllowed`, the same file: "the basic font names").
const FALLBACK_ALLOWED: [&str; 3] = ["sans", "serif", "monospace"];
fn metric_compatible(a: &str, b: &str) -> bool {
    let class = |name: &str| METRIC_COMPATIBLE.iter().position(|class| class.iter().any(|n| n.eq_ignore_ascii_case(name)));
    class(a).is_some_and(|of_a| class(b) == Some(of_a))
}

// fontconfig's pattern syntax escaped out of a name: `-`, `:` and `,` are pattern syntax — a family called
// "Helvetica-Light" would parse as the family "Helvetica" at a size.
fn escaped(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '-' | ':' | ',' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// The face fontconfig matches `family` to with `traits` (a pattern's properties — a bucket's `bold:italic`, an SVG
// font's `weight=200:slant=100`, none for the regular face), as fc-match answers it: the face (`font::face_name`), and
// the names it declares.
// (…asked once for each: a generic keyword's and the standard font's come here on every resolution of a family no
// stack's memo answers — a page's first available font, a canvas's — and a match is fontconfig's whole sort)
fn matched(family: &str, traits: &str) -> Option<(String, Vec<String>)> {
    kept(&MATCHED, family, traits, || {
        let mut pattern = escaped(family);
        if !traits.is_empty() {
            pattern.push(':');
            pattern.push_str(traits);
        }
        font_match(&pattern)
    })
}

// The face of the font fontconfig answers the name `family` with — none where it has no font for that name and merely
// answered with its fallback. The distinction is the whole problem: a fontconfig match NEVER fails, so a name it
// SUBSTITUTED looks exactly like a name it ignored. Chrome tells them apart as Skia's fontconfig interface does
// (`SkFontConfigInterfaceDirect::matchFamilyName`): the match is taken where one of its family names is the name asked
// for, or the family this machine's rules put FIRST for that name once substituted, or a metric-compatible replacement
// of the name. So `Arial` and `Arimo` are Liberation Sans's face where that is what is installed; `sans`, and
// `"sans-serif"` written as a string — a family's name then, no generic keyword (CSS Fonts 4 §4.1.1) — are the Noto Sans
// the rules here put ahead of them; and `Georgia`, `Segoe UI` and `Inter` are no font's. Measured 2026-12-09, Chrome
// 158, 25 characters at 20px: `"sans-serif"` 267.73 and `"serif"` 275.17 — fontconfig's own sans and serif — against the
// keywords' Arial 251.22 and Times New Roman 237.03. (Firefox sets a quoted generic as the keyword's.)
pub(crate) fn installed(family: &str, traits: &str) -> Option<String> {
    kept(&INSTALLED, family, traits, || {
        let (face, names) = matched(family, traits)?;
        let first = first_family(&escaped(family));
        let taken = |name: &String| name.eq_ignore_ascii_case(family) || first.as_deref().is_some_and(|f| name.eq_ignore_ascii_case(f)) || metric_compatible(family, name);
        (FALLBACK_ALLOWED.iter().any(|basic| family.eq_ignore_ascii_case(basic)) || names.iter().any(taken)).then_some(face)
    })
}

// The face of the font a `local()` source names: the one whose PostScript name or full name it is — a FACE's name, no
// family's (CSS Fonts 4 §4.3.3: `local(Noto Sans Bold)` is the bold face, `local(Noto Sans)` no font where the regular
// one is named "Noto Sans Regular", and `local(Arial)` none where Arial is only what the rules substitute Liberation
// Sans for; Chrome and Firefox agree). The name alone decides: a face's descriptors choose among `@font-face` rules,
// not among the fonts a `local()` may be.
pub(crate) fn local(name: &str) -> Option<String> {
    kept(&LOCAL, name, "", || {
        let name = escaped(name);
        font_listed(&format!(":postscriptname={name}")).or_else(|| font_listed(&format!(":fullname={name}")))
    })
}

// The face a generic family (its keyword, in any case) is set in — none for one that names nothing here.
pub(crate) fn generic(keyword: &str, traits: &str) -> Option<String> {
    let of = |table: &[(&str, &'static str)]| table.iter().find(|(generic, _)| keyword.eq_ignore_ascii_case(generic)).map(|&(_, family)| family);
    if keyword.eq_ignore_ascii_case(SYSTEM_UI) {
        system_ui(traits)
    } else if let Some(family) = of(&DEFAULTS) {
        matched(family, traits).map(|(face, _)| face)
    } else {
        named(of(&WHERE_INSTALLED)?, traits)
    }
}

// The system UI font's face: fontconfig's sans-serif.
fn system_ui(traits: &str) -> Option<String> {
    matched("sans-serif", traits).map(|(face, _)| face)
}

// The face a named family is set in: the font fontconfig answers its name with, else its alternate name.
pub(crate) fn named(family: &str, traits: &str) -> Option<String> {
    if family.eq_ignore_ascii_case(SYSTEM_UI) {
        return system_ui(traits);
    }
    let alternate = || {
        let lower = family.to_lowercase();
        let &(_, alternate) = ALTERNATES.iter().find(|(name, _)| *name == lower)?;
        installed(alternate, traits)
    };
    installed(family, traits).or_else(alternate)
}

// The face ONE family of a stack is set in: a generic's where it is a generic keyword written as an identifier, a
// string of the same letters a family's name (CSS Fonts 4 §4.1.1) — none where the stack goes on to its next family.
pub(crate) fn family(name: &str, quoted: bool, traits: &str) -> Option<String> {
    if !quoted && crate::font_faces::is_generic(name) { generic(name, traits) } else { named(name, traits) }
}

// The standard font's face.
pub(crate) fn standard(traits: &str) -> Option<String> {
    matched(STANDARD, traits).map(|(face, _)| face)
}

// The face a family stack (a `font-family` value) is set in at `traits`: its first family that resolves, the standard
// font's where none does — an empty stack's too.
pub(crate) fn stack(stack: &str, traits: &str) -> Option<String> {
    kept(&STACKS, stack, traits, || {
        crate::font_faces::family_list(stack).iter().find_map(|(name, quoted)| family(name, *quoted, traits)).or_else(|| standard(traits))
    })
}

// What was asked before, by (name, traits) — a miss kept as a hit is, so fontconfig is asked once for each.
// The tables are the process's: the machine's fonts are the same for every session, so a `reset!` asks nothing again.
type Kept<T = String> = OnceLock<Mutex<HashMap<(String, String), Option<T>>>>;
static MATCHED: Kept<(String, Vec<String>)> = OnceLock::new();
static INSTALLED: Kept = OnceLock::new();
static LOCAL: Kept = OnceLock::new();
static STACKS: Kept = OnceLock::new();

// (…fontconfig asked with the table let go of: an ask of one name holds up none of another)
fn kept<T: Clone>(table: &'static Kept<T>, name: &str, traits: &str, ask: impl FnOnce() -> Option<T>) -> Option<T> {
    let table = table.get_or_init(Default::default);
    let key = (name.to_owned(), traits.to_owned());
    if let Some(known) = table.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
        return known.clone();
    }
    let answer = ask();
    table.lock().unwrap_or_else(PoisonError::into_inner).insert(key, answer.clone());
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_s_syntax_is_escaped_out_of_a_family_name() {
        assert_eq!(escaped(r"Helvetica-Light: a,b\c"), r"Helvetica\-Light\: a\,b\\c");
    }

    #[test]
    fn a_stack_is_set_in_its_first_family_that_resolves() {
        let sans = generic("sans-serif", "").expect("a sans-serif face");
        assert_eq!(installed("No Such Family Anywhere", ""), None);
        assert_eq!(stack("No Such Family Anywhere, sans-serif", ""), Some(sans.clone()));
        assert_eq!(stack("SANS-SERIF, serif", ""), Some(sans.clone()));
        // (…none of them resolving, and none there, the standard font's)
        assert_eq!(stack("No Such Family Anywhere", ""), standard(""));
        assert_eq!(stack("", ""), standard(""));
        // (…a quoted generic keyword is a family's name)
        assert_eq!(stack(r#""sans-serif""#, ""), named("sans-serif", "").or_else(|| standard("")));
        // (…a family asked for again under its alternate name)
        assert_eq!(named("Helvetica", ""), installed("Helvetica", "").or_else(|| installed("Arial", "")));
    }

    #[test]
    fn a_generic_that_names_nothing_here_is_passed_over() {
        let mono = generic("monospace", "").expect("a monospace face");
        for keyword in ["ui-sans-serif", "ui-serif", "ui-monospace", "ui-rounded", "math", "fangsong"] {
            assert_eq!(generic(keyword, ""), None, "{keyword}");
            assert_eq!(stack(&format!("{keyword}, monospace"), ""), Some(mono.clone()), "{keyword}");
        }
        // (…one set in a family only where that is installed is that family's, as its name is)
        assert_eq!(generic("cursive", ""), named("Comic Sans MS", ""));
        assert_eq!(generic("emoji", "bold"), named("Noto Color Emoji", "bold"));
        assert_eq!(stack("No Such Family Anywhere, fantasy", ""), named("Impact", "").or_else(|| standard("")));
    }

    #[test]
    fn the_system_ui_font_is_fontconfig_s_sans_serif_by_keyword_or_by_name() {
        let system = matched("sans-serif", "bold").map(|(face, _)| face);
        assert_eq!(generic("system-ui", "bold"), system);
        assert_eq!(family("System-UI", true, "bold"), system);
        assert_eq!(stack("system-ui, serif", "bold"), system);
    }

    #[test]
    fn a_name_is_answered_by_the_family_the_rules_put_first_or_a_metric_compatible_one() {
        // (…a name no rule knows is first of its own substitution, and no font's)
        assert_eq!(installed("No Such Family Anywhere", ""), None);
        // (…a generic's name as a family's: fontconfig's own answer for it where its first preference is installed —
        // which is then no other than a bare match's — and no face where it is not)
        let (bare, names) = matched("sans-serif", "").expect("a sans-serif face");
        let first = first_family(&escaped("sans-serif")).expect("a substituted family");
        assert_eq!(installed("sans-serif", ""), names.iter().any(|n| n.eq_ignore_ascii_case(&first)).then_some(bare));
        // (…the metric-compatible classes, each way and none across)
        assert!(metric_compatible("Arimo", "Liberation Sans") && metric_compatible("liberation mono", "Courier New"));
        assert!(!metric_compatible("Arial", "Liberation Serif") && !metric_compatible("Georgia", "Georgia"));
        let (liberation, names) = matched("Arimo", "").expect("a face");
        if names.iter().any(|n| n == "Liberation Sans") {
            assert_eq!(installed("Arimo", ""), Some(liberation));
        }
    }

    #[test]
    fn a_local_source_names_a_face_not_a_family() {
        assert_eq!(local("No Such Font Anywhere"), None);
        // (…a name the rules merely substitute a font for is no font's own: a match answers it, a listing does not)
        let (_, names) = matched("Arial", "").expect("a face");
        if !names.iter().any(|n| n.eq_ignore_ascii_case("Arial")) {
            assert_eq!(local("Arial"), None);
        }
        // (…and a face found is one of a file that is there)
        if let Some(face) = local("Liberation Sans Bold") {
            assert!(std::path::Path::new(crate::font::face_file(&face).0).exists());
            assert_eq!(local("liberationsans-bold"), Some(face));
        }
    }
}
