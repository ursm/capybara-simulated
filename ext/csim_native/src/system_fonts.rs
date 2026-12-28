// The SYSTEM face of a CSS family: the installed font a browser on this machine sets it in, where no `@font-face` of the
// document's does (font_resolve.rs asks, and an SVG image's text: image_decode.rs) — which FAMILY a name is, fontconfig
// asked as Chrome asks it; which of the family's faces, as CSS Fonts 4 orders them (`styled`), which is Firefox's pick.
// A family stack is tried family by family (CSS Fonts 4 §5.2): a generic family resolves to the face of the family the
// browser asks for on its behalf, where it has one; a named one only where fontconfig's answer for the name is the
// name's own; and a stack none of whose families resolves is set in the browser's standard font. Of the family's faces,
// the one is taken that the font matching algorithm picks for the weight, slant and stretch asked for (`styled`). The
// faces installed do not change under a running process, so each answer is kept for it — the process's, no session's: a
// `reset!` asks nothing again.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::font_faces::{FaceSlant, Slant, Styling};
use crate::fontconfig::{escaped, first_family, font_listed, font_match, Listed};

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
// fallback — so Chrome's is taken, whose Skia-over-fontconfig model the families here follow. Measured 2026-12-09, Chrome 158 /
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

// The face fontconfig matches `family` to for `styling`, as fc-match answers it: the face (`font::face_name`), and the
// names it declares.
// (…asked once for each: a generic keyword's and the standard font's come here on every resolution of a family no
// stack's memo answers — a page's first available font, a canvas's — and a match is fontconfig's whole sort)
// (…and by the pattern, which a styling's every weight and angle does not change: a weight that animates asks nothing
// again past the fontconfig weights it rounds to)
fn matched(family: &str, styling: Styling) -> Option<(String, Vec<String>)> {
    let mut pattern = escaped(family);
    pattern.push_str(&traits(styling));
    kept(&MATCHED, pattern.clone(), || font_match(&pattern))
}
// A styling's weight and slant as a fontconfig pattern's properties (`:weight=200:slant=100`), none for the regular
// face's. Its stretch is no part of them: `styled` matches it.
fn traits(styling: Styling) -> String {
    let slant = match styling.slant() {
        Slant::Italic => crate::fontconfig::SLANT_ITALIC,
        Slant::Oblique(degrees) if degrees > 0.0 => crate::fontconfig::SLANT_OBLIQUE,
        Slant::Oblique(_) => crate::fontconfig::SLANT_ROMAN,
    };
    if styling.weight() == 400.0 && slant == crate::fontconfig::SLANT_ROMAN {
        return String::new();
    }
    format!(":weight={}:slant={slant}", crate::fontconfig::weight_of_css(styling.weight()).round())
}

// A family's face `face`, fontconfig's match for the styling's weight and slant, as CSS Fonts 4 §5.2 picks one of the
// family's faces: the nearest stretch FIRST, as the step orders the widths — then the nearest slant, then the nearest
// weight, a `500` the medium face's where the family has one and a `600` the bold one's where it has no semi-bold. It is
// Firefox's pick; Chrome hands the three to fontconfig, whose match ranks a nearer weight above the width and takes
// the nearest weight either way (so every `condensed` value of a family with semi-condensed, condensed and
// extra-condensed faces is set in the semi-condensed one). The faces are the family's the stack ASKED for (`asked`),
// where the face is listed under that name — a face of `Noto Serif` listed as `Noto Serif ExtraCondensed` too is that
// name's only width, as Chrome and Firefox set it — else its first family's (a generic's, which names none of them).
// fontconfig's own face where it is as near as any (of two files of one face, the one it prefers) — but not where it is a
// file no text is set in, a Type 1 twin of a face that fontconfig has at another weight than the SFNT one. A variable
// font's faces are its named instances (fontconfig.rs `family_faces`), and nothing between them: Chrome and Firefox set an
// installed one by none of its axes, `font-variation-settings` and optical sizing included (CSS Fonts 4 §7.2 would).
fn styled(face: String, asked: Option<&str>, styling: Styling) -> String {
    let Some(families) = face_families(&face) else { return face };
    let family = asked.and_then(|a| families.iter().find(|f| f.eq_ignore_ascii_case(a))).unwrap_or(&families[0]);
    let faces = &*family_faces(family);
    let styling = if plain(faces) { styling.italic_for_oblique() } else { styling };
    let distance = |listed: &Listed| {
        let stretch = crate::fontconfig::percent_of_width(listed.width);
        let weight = crate::fontconfig::css_weight(f64::from(listed.weight));
        styling.distance((stretch, stretch), face_slant(listed), (weight, weight))
    };
    let Some(nearest) = faces.iter().min_by(|a, b| distance(a).cmp(&distance(b))) else { return face };
    if faces.iter().any(|listed| listed.face == face && distance(listed) == distance(nearest)) { face } else { nearest.face.clone() }
}
fn face_slant(listed: &Listed) -> FaceSlant {
    match listed.slant {
        crate::fontconfig::SLANT_ROMAN => FaceSlant::UPRIGHT,
        crate::fontconfig::SLANT_ITALIC => FaceSlant::Italic,
        _ => FaceSlant::Oblique(Slant::DEFAULT_OBLIQUE, Slant::DEFAULT_OBLIQUE),
    }
}
// Whether a family is of the plain shape: a regular face and at most its bold, its italic and its bold italic, of one
// width — Arial's, Times New Roman's, Courier New's and the Liberation faces that stand in for them. An oblique style
// of such a family is set in its ITALIC face, as an italic one is: Firefox's rule for what it calls a simple family,
// and what Chrome's fontconfig match answers, there being no oblique face to be nearer — where font matching alone
// (w3c/csswg-drafts#9389: no italic face for an oblique style) would slant the upright one. Measured 2026-12-18, Chrome
// 159 / Firefox 162, `Liberation Serif` at 20px, "pmnhb Hamburgefonstiv": `oblique`, `oblique 10deg` and `oblique 5deg`
// 197.58 in both, the italic face's, against the upright's 200.17. (A backward angle: Firefox the italic, Chrome the
// upright.) A family of more faces follows the matching, as Firefox sets it: `Noto Serif`'s oblique is its upright face.
fn plain(faces: &[Listed]) -> bool {
    let slot = |listed: &Listed| (listed.weight >= crate::fontconfig::weight_of_css(600.0) as i32, listed.slant == crate::fontconfig::SLANT_ITALIC);
    let slots: std::collections::HashSet<_> = faces.iter().map(slot).collect();
    let upright_or_italic = |listed: &Listed| [crate::fontconfig::SLANT_ROMAN, crate::fontconfig::SLANT_ITALIC].contains(&listed.slant);
    slots.contains(&(false, false)) && slots.len() == faces.len() && faces.iter().all(|listed| upright_or_italic(listed) && listed.width == faces[0].width)
}
// …the family's faces, listed once, and the families a face is listed under.
fn family_faces(family: &str) -> std::sync::Arc<[Listed]> {
    kept(&FAMILIES, family.to_lowercase(), || Some(crate::fontconfig::family_faces(family).into())).unwrap_or_default()
}
fn face_families(face: &str) -> Option<std::sync::Arc<[String]>> {
    kept(&FACE_FAMILIES, face.to_owned(), || crate::fontconfig::face_families(face).map(Into::into))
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
// keywords' Arial 251.22 and Times New Roman 237.03. (Firefox sets a quoted generic as the keyword's.) A blank name is no
// font's, which fontconfig takes for a pattern of none.
pub(crate) fn installed(family: &str, styling: Styling) -> Option<String> {
    if family.trim().is_empty() {
        return None;
    }
    kept(&INSTALLED, (family.to_owned(), styling), || {
        let (face, names) = matched(family, styling)?;
        let first = kept(&FIRST, family.to_owned(), || first_family(&escaped(family)));
        let taken = |name: &String| name.eq_ignore_ascii_case(family) || first.as_deref().is_some_and(|f| name.eq_ignore_ascii_case(f)) || metric_compatible(family, name);
        (FALLBACK_ALLOWED.iter().any(|basic| family.eq_ignore_ascii_case(basic)) || names.iter().any(taken)).then(|| styled(face, Some(family), styling))
    })
}

// The face of the font a `local()` source names: the one whose PostScript name or full name it is — a FACE's name, no
// family's (CSS Fonts 4 §4.3.3: `local(Noto Sans Bold)` is the bold face, `local(Noto Sans)` no font where the regular
// one is named "Noto Sans Regular", and `local(Arial)` none where Arial is only what the rules substitute Liberation
// Sans for; Chrome and Firefox agree). The name alone decides: a face's descriptors choose among `@font-face` rules,
// not among the fonts a `local()` may be.
pub(crate) fn local(name: &str) -> Option<String> {
    kept(&LOCAL, name.to_owned(), || {
        let name = escaped(name);
        font_listed(&format!(":postscriptname={name}")).or_else(|| font_listed(&format!(":fullname={name}")))
    })
}

// The face a generic family (its keyword, in any case) is set in — none for one that names nothing here.
pub(crate) fn generic(keyword: &str, styling: Styling) -> Option<String> {
    let of = |table: &[(&str, &'static str)]| table.iter().find(|(generic, _)| keyword.eq_ignore_ascii_case(generic)).map(|&(_, family)| family);
    if keyword.eq_ignore_ascii_case(SYSTEM_UI) {
        system_ui(styling)
    } else if let Some(family) = of(&DEFAULTS) {
        answered(family, styling)
    } else {
        named(of(&WHERE_INSTALLED)?, styling)
    }
}
// The face fontconfig answers `family` with, whatever font it is: a default's, which always resolves.
fn answered(family: &str, styling: Styling) -> Option<String> {
    matched(family, styling).map(|(face, _)| styled(face, None, styling))
}

// The system UI font's face: fontconfig's sans-serif.
fn system_ui(styling: Styling) -> Option<String> {
    answered("sans-serif", styling)
}

// The face a named family is set in: the font fontconfig answers its name with, else its alternate name.
pub(crate) fn named(family: &str, styling: Styling) -> Option<String> {
    if family.eq_ignore_ascii_case(SYSTEM_UI) {
        return system_ui(styling);
    }
    let alternate = || {
        let lower = family.to_lowercase();
        let &(_, alternate) = ALTERNATES.iter().find(|(name, _)| *name == lower)?;
        installed(alternate, styling)
    };
    installed(family, styling).or_else(alternate)
}

// The face ONE family of a stack is set in: a generic's where it is a generic keyword written as an identifier, a
// string of the same letters a family's name (CSS Fonts 4 §4.1.1) — none where the stack goes on to its next family.
pub(crate) fn family(name: &str, quoted: bool, styling: Styling) -> Option<String> {
    if !quoted && crate::font_faces::is_generic(name) { generic(name, styling) } else { named(name, styling) }
}

// The standard font's face.
pub(crate) fn standard(styling: Styling) -> Option<String> {
    answered(STANDARD, styling)
}

// What was asked before, by name and styling — a miss kept as a hit is, so fontconfig is asked once for each.
// The tables are the process's: the machine's fonts are the same for every session, so a `reset!` asks nothing again.
type Kept<T = String, K = (String, Styling)> = OnceLock<Mutex<HashMap<K, Option<T>>>>;
static MATCHED: Kept<(String, Vec<String>), String> = OnceLock::new();
static INSTALLED: Kept = OnceLock::new();
static LOCAL: Kept<String, String> = OnceLock::new();
static FAMILIES: Kept<std::sync::Arc<[Listed]>, String> = OnceLock::new();
static FACE_FAMILIES: Kept<std::sync::Arc<[String]>, String> = OnceLock::new();
static FIRST: Kept<String, String> = OnceLock::new();

// (…fontconfig asked with the table let go of: an ask of one name holds up none of another)
fn kept<T: Clone, K: Clone + Eq + std::hash::Hash>(table: &'static Kept<T, K>, key: K, ask: impl FnOnce() -> Option<T>) -> Option<T> {
    let table = table.get_or_init(Default::default);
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

    // The face a family stack (a `font-family` value) is set in for `styling` where it has no `@font-face`: its first family
    // that resolves, the standard font's where none does — an empty stack's too (font_resolve.rs `family_face`).
    fn stack(stack: &str, styling: Styling) -> Option<String> {
        crate::font_faces::family_list(stack).iter().find_map(|(name, quoted)| family(name, *quoted, styling)).or_else(|| standard(styling))
    }

    fn bold() -> Styling {
        Styling::of(700.0, Slant::NORMAL, 100.0)
    }

    #[test]
    fn a_stack_is_set_in_its_first_family_that_resolves() {
        let sans = generic("sans-serif", Styling::REGULAR).expect("a sans-serif face");
        assert_eq!(installed("No Such Family Anywhere", Styling::REGULAR), None);
        assert_eq!(stack("No Such Family Anywhere, sans-serif", Styling::REGULAR), Some(sans.clone()));
        assert_eq!(stack("SANS-SERIF, serif", Styling::REGULAR), Some(sans.clone()));
        // (…none of them resolving, and none there, the standard font's)
        assert_eq!(stack("No Such Family Anywhere", Styling::REGULAR), standard(Styling::REGULAR));
        assert_eq!(stack("", Styling::REGULAR), standard(Styling::REGULAR));
        // (…a quoted generic keyword is a family's name)
        assert_eq!(stack(r#""sans-serif""#, Styling::REGULAR), named("sans-serif", Styling::REGULAR).or_else(|| standard(Styling::REGULAR)));
        // (…a family asked for again under its alternate name)
        assert_eq!(named("Helvetica", Styling::REGULAR), installed("Helvetica", Styling::REGULAR).or_else(|| installed("Arial", Styling::REGULAR)));
    }

    #[test]
    fn a_generic_that_names_nothing_here_is_passed_over() {
        let mono = generic("monospace", Styling::REGULAR).expect("a monospace face");
        for keyword in ["ui-sans-serif", "ui-serif", "ui-monospace", "ui-rounded", "math", "fangsong"] {
            assert_eq!(generic(keyword, Styling::REGULAR), None, "{keyword}");
            assert_eq!(stack(&format!("{keyword}, monospace"), Styling::REGULAR), Some(mono.clone()), "{keyword}");
        }
        // (…one set in a family only where that is installed is that family's, as its name is)
        assert_eq!(generic("cursive", Styling::REGULAR), named("Comic Sans MS", Styling::REGULAR));
        assert_eq!(generic("emoji", bold()), named("Noto Color Emoji", bold()));
        assert_eq!(stack("No Such Family Anywhere, fantasy", Styling::REGULAR), named("Impact", Styling::REGULAR).or_else(|| standard(Styling::REGULAR)));
    }

    // The listing of the face `face` among its first family's.
    fn listed(face: &str) -> Option<crate::fontconfig::Listed> {
        let families = crate::fontconfig::face_families(face)?;
        family_faces(&families[0]).iter().find(|listed| listed.face == face).cloned()
    }
    fn widths(family: &str) -> Vec<i32> {
        family_faces(family).iter().map(|listed| listed.width).collect()
    }

    #[test]
    fn a_stretch_is_matched_before_the_weight_and_slant() {
        // (…of a family with condensed faces, the nearest narrower width for a condensed stretch — none narrower, the
        // nearest wider — and the same width's bold for a bold one; one width alone, its own face)
        let width = |face: &str| listed(face).map(|listed| listed.width);
        // (…and a family named by a name only one width's faces are listed under, that width's face whatever the
        // stretch: Chrome and Firefox set `"Noto Serif ExtraCondensed"` extra-condensed)
        if widths("Noto Serif ExtraCondensed").iter().all(|&w| w == 63) && !widths("Noto Serif ExtraCondensed").is_empty() {
            assert_eq!(stack("Noto Serif ExtraCondensed", Styling::REGULAR).and_then(|f| width(&f)), Some(63));
        }
        if [63, 75, 87, 100].iter().all(|w| widths("Noto Serif").contains(w)) {
            let at = |stretch: f64, weight: f64| stack("Noto Serif", Styling::of(weight, Slant::NORMAL, stretch)).and_then(|f| width(&f));
            assert_eq!([at(75.0, 400.0), at(80.0, 400.0), at(62.5, 700.0), at(50.0, 400.0), at(125.0, 400.0)], [75, 75, 63, 63, 100].map(Some));
            let bold = stack("Noto Serif", Styling::of(700.0, Slant::NORMAL, 75.0)).unwrap();
            assert_ne!(bold, stack("Noto Serif", Styling::of(400.0, Slant::NORMAL, 75.0)).unwrap());
        }
        let mono = stack("monospace", Styling::REGULAR);
        if mono.as_deref().and_then(listed).is_some_and(|l| widths(&crate::fontconfig::face_families(&l.face).unwrap()[0]).iter().all(|&w| w == l.width)) {
            assert_eq!(stack("monospace", Styling::of(400.0, Slant::NORMAL, 50.0)), mono);
        }
    }

    #[test]
    fn a_weight_is_matched_as_font_matching_orders_the_family_s() {
        // (…among the upright faces of normal width a family has: one of the weight asked for where there is one; a 400
        // or 500 the other of the two before any lighter; a lighter one the next lighter, a heavier one the next heavier)
        let family = "Noto Sans";
        let upright: Vec<f64> = {
            let mut weights: Vec<f64> = family_faces(family).iter().filter(|l| l.width == 100 && l.slant == 0).map(|l| crate::fontconfig::css_weight(f64::from(l.weight))).collect();
            weights.sort_by(f64::total_cmp);
            weights.dedup();
            weights
        };
        if !upright.contains(&400.0) || installed(family, Styling::REGULAR).is_none() {
            return;
        }
        let at = |weight: f64| stack(family, Styling::of(weight, Slant::NORMAL, 100.0)).and_then(|f| listed(&f)).map(|l| crate::fontconfig::css_weight(f64::from(l.weight)));
        let has = |weight: f64| upright.contains(&weight);
        let above = |weight: f64| upright.iter().copied().find(|&w| w >= weight);
        let below = |weight: f64| upright.iter().copied().rev().find(|&w| w <= weight);
        assert_eq!(at(400.0), Some(400.0));
        assert_eq!(at(500.0), Some(if has(500.0) { 500.0 } else { 400.0 }));
        assert_eq!(at(450.0), Some(if has(500.0) { 500.0 } else { 400.0 }));
        assert_eq!(at(600.0), above(600.0).or(below(600.0)));
        assert_eq!(at(300.0), below(300.0).or(above(300.0)));
        assert_eq!(at(950.0), above(950.0).or(below(950.0)));
        // (…and the slant before it: an italic of any weight is an italic face where the family has one)
        if family_faces(family).iter().any(|l| l.width == 100 && l.slant == crate::fontconfig::SLANT_ITALIC) {
            let italic = stack(family, Styling::of(600.0, Slant::Italic, 100.0)).and_then(|f| listed(&f));
            assert_eq!(italic.map(|l| l.slant), Some(crate::fontconfig::SLANT_ITALIC));
        }
    }

    #[test]
    fn the_system_ui_font_is_fontconfig_s_sans_serif_by_keyword_or_by_name() {
        let system = answered("sans-serif", bold());
        assert_eq!(generic("system-ui", bold()), system);
        assert_eq!(family("System-UI", true, bold()), system);
        assert_eq!(stack("system-ui, serif", bold()), system);
    }

    #[test]
    fn a_name_is_answered_by_the_family_the_rules_put_first_or_a_metric_compatible_one() {
        // (…a name no rule knows is first of its own substitution, and no font's)
        assert_eq!(installed("No Such Family Anywhere", Styling::REGULAR), None);
        // (…a generic's name as a family's: fontconfig's own answer for it where its first preference is installed —
        // which is then no other than a bare match's — and no face where it is not)
        let (bare, names) = matched("sans-serif", Styling::REGULAR).expect("a sans-serif face");
        let first = first_family(&escaped("sans-serif")).expect("a substituted family");
        assert_eq!(installed("sans-serif", Styling::REGULAR), names.iter().any(|n| n.eq_ignore_ascii_case(&first)).then_some(bare));
        // (…the metric-compatible classes, each way and none across)
        assert!(metric_compatible("Arimo", "Liberation Sans") && metric_compatible("liberation mono", "Courier New"));
        assert!(!metric_compatible("Arial", "Liberation Serif") && !metric_compatible("Georgia", "Georgia"));
        let (liberation, names) = matched("Arimo", Styling::REGULAR).expect("a face");
        if names.iter().any(|n| n == "Liberation Sans") {
            assert_eq!(installed("Arimo", Styling::REGULAR), Some(liberation));
        }
    }

    #[test]
    fn a_local_source_names_a_face_not_a_family() {
        assert_eq!(local("No Such Font Anywhere"), None);
        // (…a name the rules merely substitute a font for is no font's own: a match answers it, a listing does not)
        let (_, names) = matched("Arial", Styling::REGULAR).expect("a face");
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
