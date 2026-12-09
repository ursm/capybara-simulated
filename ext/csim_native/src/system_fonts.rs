// The SYSTEM face of a CSS family: the installed font a browser on this machine sets it in, where no `@font-face` of the
// document's does (font_resolve.rs asks, and an SVG image's text: image_decode.rs) — fontconfig asked as Chrome asks it.
// A family stack is tried family by family (CSS Fonts 4 §5.2): a generic family always resolves, to the face of the
// family the browser asks for on its behalf; a named one only where a font is installed under that name, or under one
// this machine's rules substitute for it; and a stack none of whose families resolves is set in the browser's standard
// font. The faces installed do not change under a running process, so each answer is kept for it.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::fontconfig::{first_family, font_match, strong_families};

// A browser's default for the proportional generics, NOT fontconfig's: Chrome asks for Arial / Times New Roman (which
// fontconfig substitutes with the metric-compatible Liberation faces), while a bare `fc-match sans-serif` here answers
// Noto Sans — measurably different advances (16 "i"s at 16px: Chrome 56.9, Liberation Sans 56.9, Noto Sans 66.0).
// `monospace` is deliberately not among them: Chrome's fixed-width default resolves through fontconfig, and the measured
// line boxes match fontconfig's answer, not Courier New's.
const GENERIC_DEFAULTS: [(&str, &str); 7] = [
    ("sans-serif", "Arial"),
    ("system-ui", "Arial"),
    ("ui-sans-serif", "Arial"),
    ("serif", STANDARD),
    ("ui-serif", STANDARD),
    ("cursive", "Comic Sans MS"),
    ("fantasy", "Impact"),
];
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
// The standard font: what a stack none of whose families resolves is set in (Chrome's).
const STANDARD: &str = "Times New Roman";

// fontconfig's pattern syntax escaped out of a family name: `-`, `:` and `,` are pattern syntax — a family called
// "Helvetica-Light" would parse as the family "Helvetica" at a size.
fn escaped(family: &str) -> String {
    let mut out = String::with_capacity(family.len());
    for c in family.chars() {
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
fn matched(family: &str, traits: &str) -> Option<(String, Vec<String>)> {
    let mut pattern = escaped(family);
    if !traits.is_empty() {
        pattern.push(':');
        pattern.push_str(traits);
    }
    font_match(&pattern)
}

// The face of the font INSTALLED under the name `family` — none where fontconfig has no rule for that name and merely
// answered with its fallback. The distinction is the whole problem: a fontconfig match NEVER fails, so a name it
// SUBSTITUTED looks exactly like a name it ignored. Chrome tells them apart the way Skia does — it expands the request
// through `FcConfigSubstitute`, drops the WEAKLY bound families (the generic fallback chain every request ends with),
// and accepts the match only if it is one of what is left. That set is the metric-alias list: `Arial` expands to Arial /
// Arimo / Liberation Sans / Albany, `Times New Roman` to Tinos / Liberation Serif, while `Georgia`, `Segoe UI` and
// `Inter` expand to nothing but themselves — so a substituted family is accepted and an unknown one is not, which is
// what Chrome measures in each case. fontconfig prefers a strong family over a weak one, so the single match already
// answers a strong family whenever one is installed. What a `local()` source of the name reads (CSS Fonts 4 §4.3.3).
pub(crate) fn installed(family: &str, traits: &str) -> Option<String> {
    kept(&INSTALLED, family, traits, || {
        let (face, names) = matched(family, traits)?;
        // (…the matched face's own names hold more than one for a face that declares aliases — "Noto Sans", "Noto Sans
        // Regular" — but never the names fontconfig substituted THROUGH to get there: asking for Arial answers
        // "Liberation Sans")
        let is = |name: &str| names.iter().any(|n| n.trim().to_lowercase() == name.to_lowercase());
        (is(family) || strong_families(&escaped(family)).iter().any(|strong| is(strong))).then_some(face)
    })
}

// The face a generic family (its keyword, in any case) is set in: fontconfig's answer for the family the browser asks
// for on its behalf — that keyword itself, where it has no default of its own.
pub(crate) fn generic(keyword: &str, traits: &str) -> Option<String> {
    let asked = GENERIC_DEFAULTS.iter().find(|(generic, _)| keyword.eq_ignore_ascii_case(generic)).map_or(keyword, |&(_, default)| default);
    matched(asked, traits).map(|(face, _)| face)
}

// The face of the family this machine's rules PREFER for the name `family`, where it is the one matched: a name that
// is no font's but a rule's — `"sans-serif"` written as a string is a family's name, no generic keyword (CSS Fonts 4
// §4.1.1), and the rules here answer it with Noto Sans ahead of it. Skia's test of a family name, which Chrome's is: the
// family the configuration's substitutions put first is the family matched. Measured 2026-12-09, Chrome 158, 25
// characters at 20px: `"sans-serif"` 267.73 and `"serif"` 275.17 — fontconfig's own sans and serif — against the
// keywords' Arial 251.22 and Times New Roman 237.03; `"cursive"`, whose preferred Comic Neue is not installed, 237.03,
// the standard font. (Firefox sets a quoted generic as the keyword's.)
fn preferred(family: &str, traits: &str) -> Option<String> {
    kept(&PREFERRED, family, traits, || {
        let (face, names) = matched(family, traits)?;
        let first = first_family(&escaped(family))?.to_lowercase();
        names.iter().any(|n| n.trim().to_lowercase() == first).then_some(face)
    })
}

// The face a named family is set in: the font installed under its name, else under its alternate name, else the one the
// rules prefer for it.
pub(crate) fn named(family: &str, traits: &str) -> Option<String> {
    let alternate = || {
        let lower = family.to_lowercase();
        let &(_, alternate) = ALTERNATES.iter().find(|(name, _)| *name == lower)?;
        installed(alternate, traits)
    };
    installed(family, traits).or_else(alternate).or_else(|| preferred(family, traits))
}

// The standard font's face.
pub(crate) fn standard(traits: &str) -> Option<String> {
    matched(STANDARD, traits).map(|(face, _)| face)
}

// The face a family stack (a `font-family` value) is set in at `traits`: its first family that resolves — a generic
// keyword one only as an identifier, a string of the same letters a family's name (CSS Fonts 4 §4.1.1) — an empty stack
// the default sans-serif's, and the standard font's where none does.
pub(crate) fn stack(stack: &str, traits: &str) -> Option<String> {
    kept(&STACKS, stack, traits, || {
        let mut families = crate::font_faces::family_list(stack);
        if families.is_empty() {
            families.push(("sans-serif".to_owned(), false));
        }
        families
            .iter()
            .find_map(|(family, quoted)| if !quoted && crate::font_faces::is_generic(family) { generic(family, traits) } else { named(family, traits) })
            .or_else(|| standard(traits))
    })
}

// What was asked before, by (name, traits) — a miss kept as a hit is, so fontconfig is asked once for each.
type Kept = OnceLock<Mutex<HashMap<(String, String), Option<String>>>>;
static INSTALLED: Kept = OnceLock::new();
static PREFERRED: Kept = OnceLock::new();
static STACKS: Kept = OnceLock::new();

// (…fontconfig asked with the table let go of: an ask of one name holds up none of another)
fn kept(table: &'static Kept, name: &str, traits: &str, ask: impl FnOnce() -> Option<String>) -> Option<String> {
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
        // (…a generic family always resolves, and ends the stack; a name no font is installed under does not)
        let sans = generic("sans-serif", "").expect("a sans-serif face");
        assert_eq!(installed("No Such Family Anywhere", ""), None);
        assert_eq!(stack("No Such Family Anywhere, sans-serif", ""), Some(sans.clone()));
        assert_eq!(stack("", ""), Some(sans.clone()));
        assert_eq!(stack("SANS-SERIF, serif", ""), Some(sans.clone()));
        // (…none of them resolving, the standard font's; a quoted generic keyword is a family's name)
        assert_eq!(stack("No Such Family Anywhere", ""), standard(""));
        assert_eq!(stack(r#""sans-serif""#, ""), named("sans-serif", "").or_else(|| standard("")));
        // (…a family asked for again under its alternate name)
        assert_eq!(named("Helvetica", ""), installed("Helvetica", "").or_else(|| installed("Arial", "")));
    }

    #[test]
    fn a_name_is_answered_by_the_family_the_rules_put_first_where_that_is_the_match() {
        // (…a name no rule knows is first of its own substitution, and no font's)
        assert_eq!(preferred("No Such Family Anywhere", ""), None);
        // (…a generic's name as a family's: fontconfig's own answer for it where its first preference is installed —
        // which is then no other than a bare match's — and no face where it is not)
        let (bare, names) = matched("sans-serif", "").expect("a sans-serif face");
        let first = first_family(&escaped("sans-serif")).expect("a substituted family").to_lowercase();
        let preferred_installed = names.iter().any(|n| n.to_lowercase() == first);
        assert_eq!(preferred("sans-serif", ""), preferred_installed.then_some(bare));
    }
}
