// The document's `@font-face`s (CSS Fonts 4 §4) and the face a family takes from them (§5.2, font matching): each
// face's descriptors parsed by the engine — its sources in order, its weight, stretch and slant ranges, its
// `unicode-range`, its `size-adjust` and metric overrides — and, for a family stack and the weight, slant and stretch a
// style asks for (`Styling`), the faces of each family that match (`family_match`). Which of a
// face's sources loads is the page side's to find out (it fetches); everything about WHICH face is native's.

use crate::dom::RealmArena;
use crate::font::Axis;

// A face's source, in `src` order: a downloaded file's absolute URL, or the name of an installed font.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FaceSource {
    Url(String),
    Local(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FaceRecord {
    // The family it is a face of, ASCII-lowercased.
    family: String,
    pub(crate) sources: Vec<FaceSource>,
    // Its `font-weight` range, its `font-stretch` one, in percent, and its slant — None for each that is `auto`: matched as
    // `normal`, and no bound on a variable font's axis (§4.4).
    weight: Option<(f64, f64)>,
    stretch: Option<(f64, f64)>,
    slant: Option<FaceSlant>,
    // Its `font-variation-settings`.
    variations: Vec<Axis>,
    // The code points it covers, None for every one.
    pub(crate) ranges: Option<Vec<(u32, u32)>>,
    // Its `size-adjust` (1 for none) and its `ascent-override` / `descent-override` / `line-gap-override`, em fractions.
    pub(crate) size_adjust: f64,
    pub(crate) overrides: [Option<f64>; 3],
    // A buffer face's file, its own bytes' (font_face_state.rs): what it is read from, sources or none.
    pub(crate) file: Option<String>,
    // The referrer its downloads are requested with — a rule's, its style resource base URL (CSS Values 4 "fetch a style
    // resource": a font is a `cors` fetch, referred by its sheet's location, or by the base URL of the document an inline
    // sheet is in: style.rs `font_faces`); none for a script's face, which its client refers.
    pub(crate) referrer: Option<String>,
    // How long after its load began its file may still come in and be used (CSS Fonts 4 §4.9, `font-display`: its block
    // period and its swap period together), in ms: past it the face is in its failure period, and text is laid out with
    // the fallback for the document's lifetime, loaded or not.
    pub(crate) usable_for: f64,
}

// How far a face is from a style, each of §5.2's steps in turn: stretch, slant, weight — compared in that order.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Distance([f64; 3]);
impl Distance {
    pub(crate) fn cmp(&self, other: &Distance) -> std::cmp::Ordering {
        self.0.iter().zip(&other.0).map(|(a, b)| a.total_cmp(b)).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal)
    }
}

// The slant a style asks for: `italic`, or `oblique` by an angle in degrees — `normal` an oblique of none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Slant {
    Italic,
    Oblique(f64),
}
impl Slant {
    pub(crate) const NORMAL: Slant = Slant::Oblique(0.0);
    // The angle of an `oblique` that names none (CSS Fonts 4 §2.4).
    pub(crate) const DEFAULT_OBLIQUE: f64 = 14.0;
    // The angle it slopes text by where the slant is synthesized, in degrees clockwise: an `italic` by the default
    // oblique's, as Chrome and Firefox slope one.
    pub(crate) fn degrees(self) -> f64 {
        match self {
            Slant::Italic => Slant::DEFAULT_OBLIQUE,
            Slant::Oblique(degrees) => degrees,
        }
    }
    // A computed `font-style`'s.
    pub(crate) fn of(style: style::values::computed::font::FontStyle) -> Slant {
        if style == style::values::computed::font::FontStyle::ITALIC { Slant::Italic } else { Slant::Oblique(f64::from(style.oblique_degrees())) }
    }
}
// …and the slant a face has: italic, or a range of oblique angles — an upright face's, of 0 alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FaceSlant {
    Italic,
    Oblique(f64, f64),
}
impl FaceSlant {
    pub(crate) const UPRIGHT: FaceSlant = FaceSlant::Oblique(0.0, 0.0);
    // Whether it leans at all: what an oblique is not synthesized over.
    pub(crate) fn slanted(self) -> bool {
        self != FaceSlant::UPRIGHT
    }
}

// What a face is resolved and measured for — the weight, the slant and the `font-stretch` (in percent) of a computed
// style, which CSS Fonts 4 §5.2 matches a family's faces by, a page's text, a canvas's and a `local()` name alike. Kept
// as bits (the oblique's angle; none for `italic`), so it is a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Styling {
    weight: u32,
    oblique: Option<u32>,
    stretch: u32,
}

impl Styling {
    pub(crate) fn of(weight: f64, slant: Slant, stretch: f64) -> Styling {
        let oblique = match slant {
            Slant::Italic => None,
            // (…`-0deg` the angle `0deg` is)
            Slant::Oblique(degrees) => Some((degrees as f32 + 0.0).to_bits()),
        };
        Styling { weight: (weight as f32).to_bits(), oblique, stretch: (stretch as f32).to_bits() }
    }
    // The regular face's: 400, upright, normal width.
    pub(crate) const REGULAR: Styling = Styling { weight: 0x43c8_0000, oblique: Some(0), stretch: 0x42c8_0000 };
    pub(crate) fn weight(self) -> f64 {
        f64::from(f32::from_bits(self.weight))
    }
    pub(crate) fn slant(self) -> Slant {
        self.oblique.map_or(Slant::Italic, |degrees| Slant::Oblique(f64::from(f32::from_bits(degrees))))
    }
    pub(crate) fn stretch(self) -> f64 {
        f64::from(f32::from_bits(self.stretch))
    }
    // …with an oblique style's slant asked as an italic one's (system_fonts.rs `plain`).
    pub(crate) fn italic_for_oblique(self) -> Styling {
        match self.slant() {
            Slant::Oblique(degrees) if degrees != 0.0 => Styling::of(self.weight(), Slant::Italic, self.stretch()),
            _ => self,
        }
    }
    // How far a face of these ranges is from it (CSS Fonts 4 §5.2 step 4): the nearest stretch first, then the nearest
    // slant, then the nearest weight.
    pub(crate) fn distance(self, stretch: (f64, f64), slant: FaceSlant, weight: (f64, f64)) -> Distance {
        Distance([stretch_distance(self.stretch(), stretch), slant_distance(self.slant(), slant), weight_distance(self.weight(), weight)])
    }
}

// A face of no family: what a block that names none holds its place in a list with.
impl Default for FaceRecord {
    fn default() -> FaceRecord {
        FaceRecord::of(String::new())
    }
}

impl FaceRecord {
    // A face of `family` with every descriptor at its initial value.
    fn of(family: String) -> FaceRecord {
        FaceRecord { family, sources: Vec::new(), weight: None, stretch: None, slant: None, variations: Vec::new(), ranges: None, size_adjust: 1.0, overrides: [None; 3], file: None, referrer: None, usable_for: f64::INFINITY }
    }
    // Its file's face (font.rs `handle`) as the rule sets it for `styling`: at its `size-adjust`, where it is a variable font
    // at the instance they come to, and of the weight and the slant its descriptors give it — the most of its weight range
    // — which decide what is synthesized for it, as Chrome and Firefox decide a web font's.
    pub(crate) fn set(&self, handle: i32, styling: Styling) -> i32 {
        use crate::font::{Varying, ITALIC, OPTICAL_SIZE, SLANT, WEIGHT};
        let scaled = crate::font::register_scaled(crate::font::register_family(handle, &self.family), self.size_adjust);
        let (weight, slanted) = (self.weight.map(|w| w.1), self.slant.map(FaceSlant::slanted));
        let variable = crate::font::with_font(scaled, |fm| fm.variable().then(|| fm.source().0)).flatten();
        let Some(path) = variable else {
            return crate::font::register_described(scaled, weight.unwrap_or(400.0), slanted.unwrap_or(false));
        };
        let axes = crate::text::axes(&path);
        let most = |tag| axes.iter().find(|&&(axis, _)| axis == tag).map(|&(_, most)| f64::from(most));
        let mut set = self.styled_axes(styling, most(ITALIC).is_some());
        set.extend(&self.variations);
        let optical = most(OPTICAL_SIZE).is_some() && !self.variations.iter().any(|&(tag, _)| tag == OPTICAL_SIZE);
        let varying = crate::font::register_varying(scaled, Varying { axes: set, optical, overrides: self.overrides });
        // (…nothing is synthesized for an `auto` descriptor the font has an axis for, though it end short of what is asked:
        // §4.4 has it only "where the font descriptors imply this is needed" — Chrome's; Firefox goes by the axis's end)
        let weight = weight.unwrap_or(if most(WEIGHT).is_some() { f64::INFINITY } else { 400.0 });
        let slanted = slanted.unwrap_or_else(|| most(SLANT).is_some() || most(ITALIC).is_some());
        crate::font::register_described(varying, weight, slanted)
    }
    // What `styling` sets the axes of its variable font to (CSS Fonts 4 §7.2), each value within the range its descriptor
    // gives: the weight, the width, and either `ital`, for an italic style of an italic face — or of one that says nothing
    // and `has_italic`, the axis — or `slnt`, for any other: an italic style of an oblique face slants by the 14° of
    // `oblique`, as one of no angle does, and so does every other style of an italic face (Chrome and Firefox). Firefox's,
    // as the text has it ("the slnt variation is used to implement oblique values, and the ital variation … the italic
    // values", "the ital axis is not used to satisfy an oblique request"); Chrome takes `oblique` for `italic`, and sets
    // either axis for it, the one the font has.
    fn styled_axes(&self, styling: Styling, has_italic: bool) -> Vec<Axis> {
        let within = |value: f64, range: Option<(f64, f64)>| range.map_or(value, |(lo, hi)| value.clamp(lo, hi)) as f32;
        let italic = self.slant.map_or(has_italic, |slant| slant == FaceSlant::Italic);
        let leaning = if italic && styling.slant() == Slant::Italic {
            (crate::font::ITALIC, 1.0)
        } else {
            let range = self.slant.map(|slant| match slant {
                FaceSlant::Italic => (Slant::DEFAULT_OBLIQUE, Slant::DEFAULT_OBLIQUE),
                FaceSlant::Oblique(lo, hi) => (lo, hi),
            });
            // (…OpenType's angle counter-clockwise)
            (crate::font::SLANT, -within(styling.slant().degrees(), range))
        };
        vec![(crate::font::WEIGHT, within(styling.weight(), self.weight)), (crate::font::WIDTH, within(styling.stretch(), self.stretch)), leaning]
    }
    // How far it is from what a style asks for.
    fn distance(&self, styling: Styling) -> Distance {
        styling.distance(self.stretch.unwrap_or((100.0, 100.0)), self.slant.unwrap_or(FaceSlant::UPRIGHT), self.weight.unwrap_or((400.0, 400.0)))
    }
    // Whether its `unicode-range` covers `c`.
    pub(crate) fn covers(&self, c: u32) -> bool {
        self.ranges.as_ref().is_none_or(|r| r.iter().any(|&(lo, hi)| (lo..=hi).contains(&c)))
    }
}

// A face of the descriptor block `text` (`font-family: …; src: …; …`), its `url()`s resolved against `base` — None
// where it names no family. A face with no source (one script built of a buffer) has none, and the page side knows its
// file.
pub(crate) fn parse(text: &str, base: &str) -> Option<FaceRecord> {
    use style::stylesheets::CssRuleType;
    let url = crate::cssom_decl::url_data(base);
    let context = crate::cssom_decl::rule_context(&url, CssRuleType::FontFace, false);
    let mut input = cssparser::ParserInput::new(text);
    let mut parser = cssparser::Parser::new(&mut input);
    record(&style::font_face::parse_font_face_block(&context, &mut parser, cssparser::SourceLocation { line: 0, column: 0 }).descriptors, None)
}
// …and of the descriptors an `@font-face` rule of the page's declares, as the style engine parsed them (style.rs
// `font_faces`), its downloads requested with `referrer`.
pub(crate) fn record(d: &style::properties::font_face::Descriptors, referrer: Option<&str>) -> Option<FaceRecord> {
    use style::font_face::FontStyleRange;
    let family = d.font_family.as_ref()?.name.to_string().to_ascii_lowercase();
    let sources = source_list(d.src.as_ref());
    let stretch = d
        .font_width
        .as_ref()
        .and_then(|s| s.compute())
        .map(|s| (f64::from(s.0.to_percentage().0) * 100.0, f64::from(s.1.to_percentage().0) * 100.0));
    let weight = d
        .font_weight
        .as_ref()
        .and_then(|w| w.compute())
        .map(|w| (f64::from(w.0.value()), f64::from(w.1.value())));
    let slant = d.font_style.as_ref().map(|style| match style {
        FontStyleRange::Italic => FaceSlant::Italic,
        FontStyleRange::Oblique(a, b) => {
            // (…a NaN is 0: CSS Values 4 §10.9)
            let [a, b] = [a, b].map(|angle| angle.degrees().filter(|v| !v.is_nan()).map_or(0.0, f64::from));
            FaceSlant::Oblique(a.min(b), a.max(b))
        }
    });
    let ranges = d.unicode_range.as_ref().map(|r| r.iter().map(|u| (u.start, u.end)).collect::<Vec<_>>());
    let ranges = ranges.filter(|r| !r.iter().any(|&(lo, hi)| lo == 0 && hi >= 0x10ffff));
    let size_adjust = d.size_adjust.as_ref().and_then(|p| p.compute()).map_or(1.0, |p| decimal(p.0));
    let over = |o: &Option<style::values::specified::font::MetricsOverride>| {
        o.as_ref().and_then(|o| o.compute()).map(|p| decimal(p.0)).filter(|&p| p >= 0.0)
    };
    Some(FaceRecord {
        sources,
        weight,
        stretch,
        slant,
        variations: d.font_variation_settings.as_ref().map_or_else(Vec::new, variations),
        ranges,
        size_adjust,
        overrides: [over(&d.ascent_override), over(&d.descent_override), over(&d.line_gap_override)],
        referrer: referrer.map(str::to_owned),
        usable_for: usable_for(d.font_display),
        ..FaceRecord::of(family)
    })
}
// The axes a parsed `font-variation-settings` descriptor sets.
fn variations(settings: &style::values::specified::font::FontVariationSettings) -> Vec<Axis> {
    settings.0.iter().filter_map(|v| Some((skrifa::Tag::from_u32(v.tag.0), v.value.get()?))).collect()
}
// How long a face's file may take to come in and still be used, by its `font-display` (CSS Fonts 4 §4.9.2): `auto` and
// `block` a short block period (3 s) and an infinite swap period, `swap` an infinite swap period, `fallback` an extremely
// small block period (100 ms) and a short swap period (3 s), `optional` the extremely small block period alone. What a
// face lays out with until then is the fallback's, as Chrome and Firefox both measure it whichever the value (csim-bench
// font7 `f3*`, `g_*`): the block period's text is invisible, not unmeasured.
fn usable_for(display: Option<style::font_face::FontDisplay>) -> f64 {
    use style::font_face::FontDisplay;
    match display {
        Some(FontDisplay::Fallback) => 3100.0,
        Some(FontDisplay::Optional) => 100.0,
        _ => f64::INFINITY,
    }
}
// The sources of a parsed `src` a browser would try, in order.
fn source_list(src: Option<&style::font_face::SourceList>) -> Vec<FaceSource> {
    use style::font_face::Source;
    let mut sources = Vec::new();
    for source in src.map_or(&[][..], |s| &s.0[..]) {
        match source {
            Source::Url(u) => {
                if !supported(u) {
                    continue;
                }
                // (…one its base cannot resolve — a blob: worker's — as written, which the host resolves against the page)
                sources.push(FaceSource::Url(u.url.url().map_or_else(|| u.url.original().unwrap_or_default().to_owned(), |url| url.as_str().to_owned())));
            }
            Source::Local(name) => sources.push(FaceSource::Local(name.name.to_string())),
        }
    }
    sources
}
// An f32 the engine holds a percentage in, as the decimal it was written as: `90%` is 0.9, not 0.8999999761581421.
fn decimal(x: f32) -> f64 {
    x.to_string().parse().unwrap_or(f64::from(x))
}
// Whether a `url()` source is of a format and a technology supported, as a browser tells before it asks for the file — of an
// EOT or an SVG font, which no decoder here reads, by its extension where it has no `format()`.
fn supported(u: &style::font_face::UrlSource) -> bool {
    let unreadable = |path: String| path.ends_with(".eot") || path.ends_with(".svg");
    u.is_supported() && (u.format_hint.is_some() || !u.url.url().is_some_and(|url| unreadable(url.path().to_ascii_lowercase())))
}

// The faces of one family of a stack (a computed `font-family`, lowercased) for a `styling`, as indices into `faces`, in
// the order a character picks from them: best match first (a tie to the later rule). CSS Fonts 4 §5.2: the nearest
// stretch first, then the nearest slant, then the nearest weight.
fn family_pick(faces: &[FaceRecord], family: &str, styling: Styling) -> Vec<usize> {
    let mut scored: Vec<(Distance, usize)> = faces.iter().enumerate().filter(|(_, f)| f.family == family).map(|(i, f)| (f.distance(styling), i)).collect();
    // (…best first, and of equal ones the LATER rule)
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    scored.into_iter().map(|(_, i)| i).collect()
}
// …the faces of one family (as written) font matching takes for a character: those of its best match (CSS Fonts 4 §5.2), the
// faces of a `unicode-range` composite among them, the later rule first — "glyphs from other faces in the family are not
// considered" (§5) — and `own` too where it is one of the family's: the stack's first available font, which may be a worse
// match of it (`first_available`).
pub(crate) fn family_match(faces: &[FaceRecord], family: &str, styling: Styling, own: Option<usize>) -> Vec<usize> {
    let picked = family_pick(faces, &family.to_ascii_lowercase(), styling);
    let best = picked.first().map(|&i| faces[i].distance(styling));
    picked.into_iter().filter(|&i| Some(faces[i].distance(styling)) == best || Some(i) == own).collect()
}
// The stack's first available font where it is one of `faces` (CSS Fonts 4 §5.2: "the first font for which the
// character U+0020 (space) is not excluded by a unicode-range, given the font families in the font-family list"): family
// by family, the best match whose range does not exclude the space — a family all of whose faces exclude it passed over
// (WPT fontface-descriptor-updates: a face scoped to U+0000 is no line's metrics; Chrome and Firefox lay a split scoped
// to letters alone out by the next family, csim-bench font7 `sp1`) — and none where a family of no faces comes first that
// is `installed` — a system font's, a generic family's or a named one's (§5.2: an installed font covers all of Unicode;
// Chrome and Firefox `fa1`: `U, serif, B` lays its lines out by `serif`, `U, NoSuchFont, B` by B, and a generic that
// names nothing on the machine is passed over as that name is: system_fonts.rs). `installed` is asked of a family's
// name as written, and whether it was written as a string, for a family of no faces.
pub(crate) fn first_available(faces: &[FaceRecord], stack: &str, styling: Styling, mut installed: impl FnMut(&str, bool) -> bool) -> Option<usize> {
    for (family, quoted) in family_list(stack) {
        let picked = family_pick(faces, &family.to_ascii_lowercase(), styling);
        if picked.is_empty() {
            if installed(&family, quoted) {
                return None;
            }
            continue;
        }
        if let Some(&i) = picked.iter().find(|&&i| faces[i].covers(0x20)) {
            return Some(i);
        }
    }
    None
}
// …the families it would ask `installed` about: of no faces, before the first family that has a face not excluding the
// space.
pub(crate) fn unknown_families(faces: &[FaceRecord], stack: &str, styling: Styling) -> Vec<(String, bool)> {
    let mut asked = Vec::new();
    first_available(faces, stack, styling, |f, quoted| {
        asked.push((f.to_owned(), quoted));
        false
    });
    asked
}
// The generic font families (CSS Fonts 4 §4.1.1), as an identifier names them.
const GENERIC_FAMILIES: [&str; 13] = [
    "serif", "sans-serif", "cursive", "fantasy", "monospace", "system-ui", "emoji", "math", "fangsong", "ui-serif",
    "ui-sans-serif", "ui-monospace", "ui-rounded",
];
pub(crate) fn is_generic(family: &str) -> bool {
    GENERIC_FAMILIES.iter().any(|g| family.eq_ignore_ascii_case(g))
}
// CSS Font Loading's "find the matching font faces" (§2.4) among `faces`: for each family the `font` shorthand names,
// the faces font matching picks (CSS Fonts 4 §5.2) — its stretch, slant and weight decide among ALL the family's faces first
// (`distance`), and only of the faces that match best, a `unicode-range` split, are the ones covering a character of
// `text` taken (a character none of them covers is the next family's) — each once, in the order picked. None where
// `font` is no `font` value.
pub(crate) fn matching(faces: &[FaceRecord], font: &str, text: &str) -> Option<Vec<usize>> {
    let (families, styling) = crate::cssom_decl::font_shorthand_match(font)?;
    let mut out = Vec::new();
    for family in families.iter().map(|f| f.to_ascii_lowercase()) {
        let of_family: Vec<(Distance, usize)> = faces.iter().enumerate().filter(|(_, f)| f.family == family).map(|(i, f)| (f.distance(styling), i)).collect();
        let Some(best) = of_family.iter().map(|&(d, _)| d).min_by(Distance::cmp) else { continue };
        for c in text.chars().map(u32::from) {
            // (…of the best ones covering it, the later rule)
            let picked = of_family.iter().rev().find(|&&(d, i)| d == best && faces[i].covers(c));
            if let Some(&(_, i)) = picked.filter(|(_, i)| !out.contains(i)) {
                out.push(i);
            }
        }
    }
    Some(out)
}
// The families of a `font-family` value as written: CSS Fonts 4 §2.1's `<family-name>#` — each a string, or identifiers
// joined by single spaces (a comma inside a string no separator: `"Foo, Bar"` is one family), and whether it was the
// string — a family that is neither skipped.
pub(crate) fn family_list(stack: &str) -> Vec<(String, bool)> {
    let mut input = cssparser::ParserInput::new(stack);
    let mut parser = cssparser::Parser::new(&mut input);
    let mut out = Vec::new();
    loop {
        let item: Result<(String, bool), cssparser::ParseError<'_, ()>> = parser.parse_until_before(cssparser::Delimiter::Comma, |p| {
            if let Ok(s) = p.try_parse(|p| p.expect_string().map(|s| s.as_ref().to_owned())) {
                p.expect_exhausted()?;
                return Ok((s, true));
            }
            let mut words = vec![p.expect_ident()?.as_ref().to_owned()];
            while let Ok(w) = p.try_parse(|p| p.expect_ident().map(|w| w.as_ref().to_owned())) {
                words.push(w);
            }
            p.expect_exhausted()?;
            Ok((words.join(" "), false))
        });
        if let Ok(family) = item {
            out.push(family);
        }
        if parser.next().is_err() {
            return out;
        }
    }
}
// The descriptors a FontFace's attributes reflect (CSS Font Loading §2.1), in the order its bindings name them
// (font-face.js `FONT_DESCRIPTORS`): what a CSS-connected face's attributes read of its rule.
pub(crate) const FACE_ATTRIBUTE_DESCRIPTORS: [&str; 11] = [
    "font-style",
    "font-weight",
    "font-width",
    "unicode-range",
    "font-feature-settings",
    "font-variation-settings",
    "font-display",
    "ascent-override",
    "descent-override",
    "line-gap-override",
    "size-adjust",
];

// What the FontFaceSet makes of an `@font-face` rule (CSS Font Loading §2.3, a CSS-connected face): the family its face says
// it is of (`family_as_identifiers`), its `src` as declared, whether it is a face at all — one names a family and a source
// this UA would try (a rule of only `format("embedded-opentype")` sources is none: Chrome) — what makes it the same face
// from one read to the next (its family's name and its sources, resolved: not its text, which a descriptor rewritten
// changes), and each attribute's descriptor as declared, empty where it declares none.
#[derive(Clone, PartialEq)]
pub(crate) struct RuleFace {
    pub(crate) family: String,
    pub(crate) src: String,
    pub(crate) is_face: bool,
    pub(crate) identity: String,
    pub(crate) attributes: [String; 11],
}
pub(crate) fn rule_face(declared: &[(&str, String)]) -> RuleFace {
    let of = |name: &str| declared.iter().find(|(n, _)| *n == name).map_or_else(String::new, |(_, v)| v.clone());
    let (family, src) = (of("font-family"), of("src"));
    let sources = face_sources(&src, "about:blank").unwrap_or_default();
    let name = family_descriptor(&family).map_or_else(|| family.trim().to_owned(), |(name, _)| name);
    let connected_family = family_as_identifiers(&name);
    let mut identity = name;
    for source in &sources {
        identity.push('\n');
        identity.push_str(&match source {
            FaceSource::Url(u) => format!("url:{u}"),
            FaceSource::Local(n) => format!("local:{n}"),
        });
    }
    RuleFace {
        is_face: !family.is_empty() && !sources.is_empty(),
        attributes: FACE_ATTRIBUTE_DESCRIPTORS.map(of),
        family: connected_family,
        src,
        identity,
    }
}

// A `@font-face` rule's `font-family` descriptor — what a FontFace's `family` is parsed as (CSS Font Loading §2.1, CSS
// Fonts 4 §4.1): its one `<family-name>`, a string or identifiers (no generic family nor CSS-wide keyword among them
// unquoted, nothing more), as (the name, unquoted and unescaped; its serialization: a string quoted, identifiers as
// identifiers) — None for a value that is none.
pub(crate) fn family_descriptor(value: &str) -> Option<(String, String)> {
    let mut input = cssparser::ParserInput::new(value);
    let mut parser = cssparser::Parser::new(&mut input);
    let parsed: Result<(String, String), cssparser::ParseError<'_, ()>> = parser.parse_entirely(|p| {
        if let Ok(s) = p.try_parse(|p| p.expect_string().map(|s| s.as_ref().to_owned())) {
            let mut out = String::new();
            let _ = cssparser::serialize_string(&s, &mut out);
            return Ok((s, out));
        }
        let mut words = vec![p.expect_ident()?.as_ref().to_owned()];
        while let Ok(w) = p.try_parse(|p| p.expect_ident().map(|w| w.as_ref().to_owned())) {
            words.push(w);
        }
        const RESERVED: [&str; 6] = ["initial", "inherit", "unset", "revert", "revert-layer", "default"];
        let keyword = |w: &String| RESERVED.iter().any(|k| w.eq_ignore_ascii_case(k)) || is_generic(w);
        if words.iter().any(|w| RESERVED.iter().any(|k| w.eq_ignore_ascii_case(k))) || (words.len() == 1 && keyword(&words[0])) {
            return Err(p.new_custom_error(()));
        }
        let mut out = String::new();
        for (k, word) in words.iter().enumerate() {
            if k > 0 {
                out.push(' ');
            }
            let _ = cssparser::serialize_identifier(word, &mut out);
        }
        Ok((words.join(" "), out))
    });
    parsed.ok()
}
// …the family `name` as identifiers wherever it can be written so with no escape, else a string: a CSS-connected FontFace's
// `family`, whichever its rule has it as (`"Lato Medium"` is `Lato Medium`: Chrome and Firefox. Of a name no identifiers make,
// Firefox's, which parses as that family again; Chrome has it bare).
fn family_as_identifiers(name: &str) -> String {
    family_descriptor(name).map(|(_, serialized)| serialized).filter(|serialized| serialized == name).unwrap_or_else(|| {
        let mut out = String::new();
        let _ = cssparser::serialize_string(name, &mut out);
        out
    })
}
// …and the family a FontFace is constructed with (csswg-drafts#6236, RESOLVED 2026-03-11: "If a FontFace is constructed
// with an invalid font-family name, treat it as a quoted string rather than throwing" — the draft's SyntaxError step
// overturned; Chrome and Firefox both): the descriptor where its serialization is `value` as written, else `value`
// itself, literally, as a quoted string (`a, b` the name `a, b`; `a  b` too, which writes back as `a b`).
pub(crate) fn constructed_family(value: &str) -> (String, String) {
    family_descriptor(value).filter(|(_, serialized)| serialized == value).unwrap_or_else(|| {
        let mut out = String::new();
        let _ = cssparser::serialize_string(value, &mut out);
        (value.to_owned(), out)
    })
}

// …each written back as a stack of that one family: a string quoted (its escapes kept), identifiers as identifiers — so
// a family handed on as a stack is the family it was (`"x, A"` stays one; `serif` stays the generic).
pub(crate) fn serialized_family_list(stack: &str) -> Vec<String> {
    family_list(stack)
        .into_iter()
        .map(|(f, string)| {
            let mut out = String::new();
            if string {
                let _ = cssparser::serialize_string(&f, &mut out);
                return out;
            }
            for (k, word) in f.split(' ').enumerate() {
                if k > 0 {
                    out.push(' ');
                }
                let _ = cssparser::serialize_identifier(word, &mut out);
            }
            out
        })
        .collect()
}
// How far a stretch range is from the stretch asked for (CSS Fonts 4 §5.2 step 4a): at or below 100%, the narrower ones
// first, nearest first, then the wider; above it, the wider first.
pub(crate) fn stretch_distance(want: f64, (lo, hi): (f64, f64)) -> f64 {
    if (lo..=hi).contains(&want) {
        return 0.0;
    }
    let (narrower, wider) = (want - hi, lo - want);
    match want <= 100.0 {
        true if narrower > 0.0 => narrower,
        true => 1000.0 + wider,
        false if wider > 0.0 => wider,
        false => 1000.0 + narrower,
    }
}
// How far a face's weight range is from the weight wanted, in the order CSS Fonts 4 §5.2 prefers them: 0 inside it;
// for a wanted 400 or 500, heavier faces up to 500 ascending, then lighter ones descending, then heavier past 500; for
// less, lighter descending then heavier; for more, heavier ascending then lighter.
fn weight_distance(want: f64, (lo, hi): (f64, f64)) -> f64 {
    if (lo..=hi).contains(&want) {
        return 0.0;
    }
    let (below, above) = (want - hi, lo - want);
    if want < 400.0 {
        if below > 0.0 { below } else { 100_000.0 + above }
    } else if want <= 500.0 {
        if above > 0.0 {
            if above <= 500.0 - want { above } else { 100_000.0 + above }
        } else {
            50_000.0 + below
        }
    } else if above > 0.0 {
        above
    } else {
        50_000.0 + below
    }
}
// How far a face's slant is from the slant wanted, in the order CSS Fonts 4 §5.2 prefers them, an upright face an oblique
// one of 0deg and `normal` an oblique of 0deg asked for. For `italic`: an italic face, then the oblique ones of 11deg or
// more, the least first, then the ones under it, the most first — down through the upright and the ones leaning
// backwards. For an oblique angle: a face whose range holds it; then, for one of 11deg or more, the steeper ones
// ascending and the shallower descending, through the upright to the backward ones; for one under 11deg, the shallower
// forward ones descending, the steeper ascending, then the upright and the backward ones; a backward angle likewise,
// mirrored; and an italic face last of all — no oblique, and no `normal`, is answered by an italic while any oblique or
// upright face is there (the CSSWG's resolution of w3c/csswg-drafts#9389, which the draft's steps 4 and 6, and its
// `normal` steps, predate: WPT at-font-face-font-matching.html expects it and Firefox does it, Chrome 159 the draft's —
// the file's rows are this file's tests).
fn slant_distance(want: Slant, face: FaceSlant) -> f64 {
    const THRESHOLD: f64 = 11.0;
    match (want, face) {
        (Slant::Italic, FaceSlant::Italic) => 0.0,
        (Slant::Italic, FaceSlant::Oblique(lo, hi)) => {
            if hi >= THRESHOLD { 1000.0 + (lo.max(THRESHOLD) - THRESHOLD) } else { 2000.0 + (THRESHOLD - hi) }
        }
        (Slant::Oblique(_), FaceSlant::Italic) => 4000.0,
        (Slant::Oblique(want), FaceSlant::Oblique(lo, hi)) => {
            // (…a backward angle mirrored)
            let (want, lo, hi) = if want < 0.0 { (-want, -hi, -lo) } else { (want, lo, hi) };
            if (lo..=hi).contains(&want) {
                0.0
            } else if want >= THRESHOLD {
                if lo > want { 1000.0 + (lo - want) } else { 2000.0 + (want - hi) }
            } else if hi < want && hi > 0.0 {
                1000.0 + (want - hi)
            } else if lo > want {
                2000.0 + (lo - want)
            } else {
                3000.0 - hi
            }
        }
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "fontFacesMatching", font_faces_matching);
}

// A `@font-face` descriptor's value as the engine parses and serializes it (CSS Fonts 4 §4, CSS Font Loading's FontFace
// attributes): `name` its CSS name (`font-weight`, `unicode-range`, `size-adjust`, …) — none where the value is no value
// of its grammar, or the name no descriptor's. (OPEN: a `@font-face` rule's own `font-weight: auto` the style system still
// drops — its range grammars have no `auto`; a change for the ursm/stylo fork.)
pub(crate) fn descriptor(name: &str, value: &str) -> Option<String> {
    // (…`auto` for `font-weight`, `font-style` and `font-width` — CSS Fonts 4's grammar, Chrome's too — which the
    // style system's descriptor grammar does not have)
    if matches!(name, "font-weight" | "font-style" | "font-width") {
        let mut input = cssparser::ParserInput::new(value);
        if cssparser::Parser::new(&mut input).parse_entirely(|i| i.expect_ident_matching("auto").map_err(cssparser::ParseError::<()>::from)).is_ok() {
            return Some("auto".to_owned());
        }
    }
    let id = descriptor_id(name)?;
    let mut out = String::new();
    parsed_descriptor(name, value, "about:blank")?.get(id, &mut out).ok()?;
    Some(out)
}
fn descriptor_id(name: &str) -> Option<style::properties::font_face::DescriptorId> {
    let mut input = cssparser::ParserInput::new(name);
    cssparser::Parser::new(&mut input).parse_entirely(style::properties::font_face::DescriptorId::parse).ok()
}
// …the descriptors holding `value` for `name` alone, as the style system parses it, its `url()`s resolved against `base`.
fn parsed_descriptor(name: &str, value: &str, base: &str) -> Option<style::properties::font_face::Descriptors> {
    let url = crate::cssom_decl::url_data(base);
    let context = crate::cssom_decl::rule_context(&url, style::stylesheets::CssRuleType::FontFace, false);
    let mut input = cssparser::ParserInput::new(value);
    let mut descriptors = style::properties::font_face::Descriptors::default();
    descriptors.set(descriptor_id(name)?, &context, &mut cssparser::Parser::new(&mut input)).ok()?;
    Some(descriptors)
}
// …and the value a FontFace attribute takes for the descriptor `name` where none is given (CSS Font Loading's FontFace
// attributes, the descriptors' initial values) — none for no FontFace attribute's.
pub(crate) fn descriptor_default(name: &str) -> Option<&'static str> {
    Some(match name {
        "font-style" | "font-weight" | "font-width" | "font-feature-settings" | "font-variation-settings" => "normal",
        "ascent-override" | "descent-override" | "line-gap-override" => "normal",
        "unicode-range" => "U+0-10FFFF",
        "font-display" => "auto",
        "size-adjust" => "100%",
        _ => return None,
    })
}

// The realm's face list (font_resolve.rs reads it) made of its document's faces as they are now — what it read of them
// before forgotten — where they are other than it was last made of: first the faces of the `@font-face` rules its sheets
// hold (dom.rs `current_rule_faces`) — none for a document no engine styles; then the faces script added to its
// FontFaceSet (font_face_set.rs `added_records`) — none for a realm none was made for. A face with nothing to read holds a
// place all the same. Kept while the rules' generation, the set and its generation hold (`RealmArena::faces_handed`).
pub(crate) fn hand(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let styled = crate::dom::current_rule_faces(scope, cid);
    let set = crate::font_resolve::realm_set(scope, cid);
    let handle = set.and_then(|s| crate::font_face_set::set(scope, s.into()));
    let key = (styled.then(|| crate::dom::realm(scope, cid).rule_rows_gen), handle.map_or(0, |s| s as *const _ as usize), handle.map_or(0, crate::font_face_set::SetHandle::generation));
    if crate::dom::realm(scope, cid).faces_handed == Some(key) {
        return;
    }
    let added = set.map_or_else(Vec::new, |s| crate::font_face_set::added_records(scope, s.into()));
    let arena: &mut RealmArena = crate::dom::realm(scope, cid);
    let (ruled, rules) = if styled { (arena.rule_faces.clone(), arena.rule_rows.iter().map(|r| r.0).collect()) } else { (Vec::new(), Vec::new()) };
    let faces: Vec<FaceRecord> = ruled.into_iter().chain(added).collect();
    // (…what a face of the list as it was came to, kept for the same face in it now: a download under way lands for it
    // still, `fontFetchLand`)
    let (was, came) = (std::mem::take(&mut arena.font_faces), std::mem::take(&mut arena.face_files));
    arena.face_files = faces.iter().map(|f| was.iter().position(|w| w == f).and_then(|j| came.get(j).cloned().flatten())).collect();
    arena.font_faces = faces;
    arena.face_rules = rules;
    arena.family_faces.clear();
    arena.face_list_gen = arena.face_list_gen.wrapping_add(1);
    arena.own_tentative.clear();
    arena.own_refused.clear();
    arena.faces_handed = Some(key);
}

// __dom.fontFacesMatching(font, text, states) -> the indices of the faces `font` and `text` match among a font face
// set's (`matching`), by their states — or null where `font` is no `font` value.
fn font_faces_matching(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (font, text) = (args.get(0).to_rust_string_lossy(scope), args.get(1).to_rust_string_lossy(scope));
    let faces = crate::font_face_state::records(scope, args.get(2));
    match matching(&faces, &font, &text) {
        Some(picked) => rv.set(crate::dom::f64_array(scope, &picked.into_iter().map(|i| i as f64).collect::<Vec<_>>()).into()),
        None => rv.set_null(),
    }
}

// The sources a `src` value names that a browser would try, in order, each `url()` resolved against `base` — the value
// parsed as the descriptor, whole (CSS Font Loading §2.1, "parse source as a <font-src-list>"), each of its items that
// does not parse dropped (CSS Fonts 4 §4.3: `local(A), url(b); font-weight: 900` is `local(A)` alone); none where none
// is left.
pub(crate) fn face_sources(src: &str, base: &str) -> Option<Vec<FaceSource>> {
    let d = parsed_descriptor("src", src, base)?;
    Some(source_list(d.src.as_ref())).filter(|s| !s.is_empty())
}
#[cfg(test)]
mod tests {
    use super::*;

    // The orders WPT's css/css-fonts/variations/at-font-face-font-matching.html holds a style's value to: each face of a
    // row nearer than the next. (The file itself tells its faces apart by a kerning pair, which the layout, unshaped,
    // does not see: it passes whatever is matched.)
    #[test]
    fn a_weight_orders_the_faces_as_font_matching_does() {
        let rows: [(f64, &[(f64, f64)]); 5] = [
            (400.0, &[(400.0, 400.0), (450.0, 460.0), (500.0, 500.0), (350.0, 399.0), (351.0, 398.0), (501.0, 550.0), (502.0, 560.0)]),
            (430.0, &[(420.0, 440.0), (450.0, 460.0), (500.0, 500.0), (400.0, 425.0), (350.0, 399.0), (340.0, 398.0), (501.0, 550.0), (502.0, 560.0)]),
            (500.0, &[(500.0, 500.0), (450.0, 460.0), (400.0, 400.0), (350.0, 399.0), (351.0, 398.0), (501.0, 550.0), (502.0, 560.0)]),
            (501.0, &[(501.0, 501.0), (502.0, 510.0), (503.0, 520.0), (500.0, 500.0), (450.0, 460.0), (390.0, 410.0), (300.0, 350.0)]),
            (399.0, &[(350.0, 399.0), (340.0, 360.0), (200.0, 300.0), (400.0, 400.0), (450.0, 460.0), (500.0, 501.0), (502.0, 510.0)]),
        ];
        for (want, faces) in rows {
            for pair in faces.windows(2) {
                assert!(weight_distance(want, pair[0]) < weight_distance(want, pair[1]), "{want}: {:?} before {:?}", pair[0], pair[1]);
            }
        }
    }
    #[test]
    fn a_stretch_orders_the_faces_as_font_matching_does() {
        let rows: [(f64, &[(f64, f64)]); 3] = [
            (100.0, &[(100.0, 100.0), (110.0, 120.0), (115.0, 116.0)]),
            (110.0, &[(110.0, 120.0), (115.0, 116.0), (105.0, 105.0), (100.0, 100.0), (50.0, 80.0), (60.0, 70.0)]),
            (90.0, &[(90.0, 100.0), (50.0, 80.0), (60.0, 70.0), (110.0, 140.0), (120.0, 130.0)]),
        ];
        for (want, faces) in rows {
            for pair in faces.windows(2) {
                assert!(stretch_distance(want, pair[0]) < stretch_distance(want, pair[1]), "{want}: {:?} before {:?}", pair[0], pair[1]);
            }
        }
    }
    #[test]
    fn a_slant_orders_the_faces_as_font_matching_does() {
        const ITALIC: FaceSlant = FaceSlant::Italic;
        let o = FaceSlant::Oblique;
        let rows: [(Slant, &[FaceSlant]); 9] = [
            (Slant::NORMAL, &[FaceSlant::UPRIGHT, o(10.0, 40.0), o(20.0, 30.0), o(-50.0, -20.0), o(-40.0, -30.0)]),
            (Slant::Italic, &[ITALIC, o(20.0, 20.0), o(30.0, 60.0), o(40.0, 50.0), o(5.0, 10.0), o(5.0, 5.0), FaceSlant::UPRIGHT, o(-60.0, -30.0), o(-50.0, -40.0)]),
            (Slant::Oblique(20.0), &[o(20.0, 20.0), o(30.0, 60.0), o(40.0, 50.0), o(10.0, 10.0), o(0.0, 0.0), o(-50.0, -20.0), o(-40.0, -30.0), ITALIC]),
            (Slant::Oblique(21.0), &[o(21.0, 21.0), o(30.0, 60.0), o(40.0, 50.0), o(20.0, 20.0), o(10.0, 10.0), o(0.0, 0.0), o(-50.0, -20.0), o(-40.0, -30.0), ITALIC]),
            (Slant::Oblique(10.0), &[o(10.0, 10.0), o(5.0, 5.0), o(15.0, 20.0), o(30.0, 60.0), o(40.0, 50.0), o(0.0, 0.0), o(-50.0, -20.0), o(-40.0, -30.0), ITALIC]),
            (Slant::Oblique(0.0), &[o(0.0, 0.0), o(5.0, 5.0), o(15.0, 20.0), o(30.0, 60.0), o(40.0, 50.0), o(-50.0, -20.0), o(-40.0, -30.0), ITALIC]),
            (Slant::Oblique(-10.0), &[o(-10.0, -10.0), o(-5.0, -5.0), o(-1.0, 0.0), o(-20.0, -15.0), o(-60.0, -30.0), o(-50.0, -40.0), o(0.0, 10.0), o(40.0, 50.0), ITALIC]),
            (Slant::Oblique(-20.0), &[o(-20.0, -20.0), o(-60.0, -40.0), o(-10.0, -10.0), o(0.0, 0.0), o(30.0, 60.0), o(40.0, 50.0), ITALIC]),
            (Slant::Oblique(-21.0), &[o(-21.0, -21.0), o(-60.0, -40.0), o(-10.0, -10.0), o(0.0, 0.0), o(30.0, 60.0), o(40.0, 50.0), ITALIC]),
        ];
        for (want, faces) in rows {
            for pair in faces.windows(2) {
                assert!(slant_distance(want, pair[0]) < slant_distance(want, pair[1]), "{want:?}: {:?} before {:?}", pair[0], pair[1]);
            }
        }
    }
    #[test]
    fn a_face_source_list_is_one_src_value() {
        assert_eq!(face_sources("url(a.woff), local(B)", "http://x/").map(|s| s.len()), Some(2));
        assert_eq!(face_sources("url(a.woff); font-weight: 900", "http://x/"), None);
        assert_eq!(face_sources("url(a.woff); unicode-range: U+0", "http://x/"), None);
        assert_eq!(face_sources("local(B), url(a.woff); font-weight: 900", "http://x/"), Some(vec![FaceSource::Local("B".to_owned())]));
        assert_eq!(face_sources("url(a.woff)", "http://x/"), Some(vec![FaceSource::Url("http://x/a.woff".to_owned())]));
        assert_eq!(face_sources("", "http://x/"), None);
    }

    #[test]
    fn weight_and_slant_read_the_descriptors() {
        let style_of = |weight: &str, style: &str| parse(&format!("font-family: a; font-weight: {weight}; font-style: {style}"), "about:blank").map(|f| (f.weight, f.slant.map(FaceSlant::slanted)));
        assert_eq!(style_of("bold", "normal"), Some((Some((700.0, 700.0)), Some(false))));
        assert_eq!(style_of("700 400", "normal"), Some((Some((400.0, 700.0)), Some(false))));
        assert_eq!(style_of("650.5", "italic"), Some((Some((650.5, 650.5)), Some(true))));
        assert_eq!(style_of("normal", "oblique 0deg"), Some((Some((400.0, 400.0)), Some(false))));
        assert_eq!(style_of("normal", "oblique -10deg"), Some((Some((400.0, 400.0)), Some(true))));
        assert_eq!(style_of("auto", "auto"), Some((None, None)));
    }

    #[test]
    fn a_font_face_set_matches_by_style_before_unicode_range() {
        let face = |block: &str| parse(block, "about:blank").unwrap();
        let faces = [
            face("font-family: Fa; font-weight: 400; unicode-range: U+0400-04FF"),
            face("font-family: Fa; font-weight: 700; unicode-range: U+0000-00FF"),
            face("font-family: Cn; font-stretch: condensed"),
            face("font-family: Cn"),
        ];
        assert_eq!(matching(&faces, "bold 16px Fa", "\u{416}"), Some(vec![]));
        assert_eq!(matching(&faces, "16px Fa", "\u{416}a"), Some(vec![0]));
        assert_eq!(matching(&faces, "bold 16px Fa", " "), Some(vec![1]));
        assert_eq!(matching(&faces, "condensed 16px Cn", " "), Some(vec![2]));
        assert_eq!(matching(&faces, "16px Cn", " "), Some(vec![3]));
        assert_eq!(matching(&faces, "Cn", " "), None);
    }

    #[test]
    fn a_family_list_parses_as_css_fonts_says() {
        let names = |s: &str| family_list(s).into_iter().map(|(f, _)| f).collect::<Vec<_>>();
        assert_eq!(names(r#""Foo, Bar", Times  New Roman,serif"#), ["Foo, Bar", "Times New Roman", "serif"]);
        assert_eq!(names("'A', , 1x, B"), ["A", "B"]);
        assert_eq!(serialized_family_list(r#"emoji, "x, A", "serif", Times New Roman"#), ["emoji", r#""x, A""#, r#""serif""#, "Times New Roman"]);
    }

    #[test]
    fn descriptors_parse_and_serialize_as_the_engine_does() {
        assert_eq!(descriptor("font-weight", "bold"), Some("bold".into()));
        assert_eq!(descriptor("font-display", "SWAP"), Some("swap".into()));
        assert_eq!(descriptor("size-adjust", "+50%"), Some("50%".into()));
        assert_eq!(descriptor("size-adjust", "-5%"), None);
        assert_eq!(descriptor("ascent-override", "normal"), Some("normal".into()));
        assert_eq!(descriptor("unicode-range", "U+0-7F, U+4??"), Some("U+0-7F, U+400-4FF".into()));
        assert_eq!(descriptor("font-weight", "heavy"), None);
        assert_eq!(descriptor("no-such", "x"), None);
        assert_eq!(descriptor("font-weight", " AUTO/**/"), Some("auto".into()));
        assert_eq!(descriptor("font-weight", "\u{a0}auto"), None);
        assert_eq!(descriptor("font-display", "auto"), Some("auto".into()));
        assert_eq!(descriptor_default("unicode-range"), Some("U+0-10FFFF"));
        assert_eq!(descriptor_default("size-adjust"), Some("100%"));
        assert_eq!(descriptor_default("src"), None);
    }

    fn face(family: &str, weight: (f64, f64), slanted: bool) -> FaceRecord {
        FaceRecord { weight: Some(weight), slant: slanted.then_some(FaceSlant::Italic), ..FaceRecord::of(family.to_owned()) }
    }

    #[test]
    fn picks_by_style_then_weight() {
        let faces = [face("a", (400.0, 400.0), false), face("a", (700.0, 700.0), false), face("a", (400.0, 400.0), true), face("b", (300.0, 300.0), false)];
        let first = |faces: &[FaceRecord], stack: &str, styling: Styling| first_available(faces, stack, styling, |f, quoted| f == "Installed" || !quoted && is_generic(f));
        let [regular, bold, italic] = [(400.0, Slant::NORMAL), (700.0, Slant::NORMAL), (400.0, Slant::Italic)].map(|(w, s)| Styling::of(w, s, 100.0));
        assert_eq!(first(&faces, "A, b", regular), Some(0));
        assert_eq!(first(&faces, "\"A\"", bold), Some(1));
        assert_eq!(first(&faces, "a", italic), Some(2));
        assert_eq!(first(&faces, "x, B", bold), Some(3));
        // (…a family's best match alone, and the first available font beside it where it is a worse one)
        assert_eq!(family_match(&faces, "A", regular, None), vec![0]);
        assert_eq!(family_match(&faces, "a", bold, Some(0)), vec![1, 0]);
        assert_eq!(family_match(&faces, "b", regular, Some(0)), vec![3]);
        // (…the first available font is one whose range does not exclude the space: the later rule scoped away from it
        // is no primary, the earlier one is — a family every face of which excludes it is passed over, to the next
        // family's — and a generic family or an installed one before any is the first available font itself, a missing
        // one passed over)
        let scoped = |range: Option<Vec<(u32, u32)>>| FaceRecord { ranges: range, ..face("u", (400.0, 400.0), false) };
        let split = [scoped(Some(vec![(0, 0xff)])), scoped(Some(vec![(0, 0)])), face("b", (400.0, 400.0), false)];
        assert_eq!(first(&split, "u", regular), Some(0));
        assert_eq!(first(&split[1..], "u, b", regular), Some(1));
        assert_eq!(first(&split[1..2], "u", regular), None);
        assert_eq!(first(&split[1..], "u, serif, b", regular), None);
        assert_eq!(first(&split[1..], "u, Installed, b", regular), None);
        assert_eq!(first(&split[1..], "u, NoSuchFont, b", regular), Some(1));
        assert_eq!(first(&split[1..], "u, \"serif\", b", regular), Some(1));
        assert!(first(&faces, "serif", regular).is_none());
    }

    #[test]
    fn parses_descriptors() {
        let f = parse(
            "font-family: \"My Face\"; src: url(a.eot) format('embedded-opentype'), local(Foo), url(b.woff2) format('woff2'); \
             font-weight: 300 600; font-style: oblique 10deg; unicode-range: U+41-5A; size-adjust: 150%; ascent-override: 90%",
            "https://example.com/css/x.css",
        )
        .unwrap();
        assert_eq!(f.family, "my face");
        assert_eq!(f.sources, vec![FaceSource::Local("Foo".to_owned()), FaceSource::Url("https://example.com/css/b.woff2".to_owned())]);
        assert_eq!(f.weight, Some((300.0, 600.0)));
        assert_eq!(f.slant, Some(FaceSlant::Oblique(10.0, 10.0)));
        assert_eq!(f.ranges, Some(vec![(0x41, 0x5a)]));
        assert_eq!(f.size_adjust, 1.5);
        assert_eq!(f.overrides[0], Some(0.9));
        assert_eq!(f.overrides[1], None);
    }
}
