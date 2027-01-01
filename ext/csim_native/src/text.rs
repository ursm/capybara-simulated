// A canvas's text (HTML §4.12.5.1.4, "text preparation algorithm", and measureText's TextMetrics): a line shaped as
// HarfBuzz shapes it (harfrust) in the face its family resolved to — the very file the layout measures with — kerned
// unless `fontKerning` says none, a character the face does not map set in the face fontconfig finds for it; its
// glyphs' outlines (skrifa) filled into a coverage mask cropped to their ink; and the metrics measureText reports, as
// Chrome reports them (measured): the advance as shaped, the ink box's left / ascent / descent in whole pixels and its
// right as it lies, the face's ascent and descent (its `hhea`, as the layout's line boxes take them) rounded, the
// baselines from its `BASE` table where it has one.

use std::collections::HashMap;
use rustc_hash::FxHashMap;
use std::sync::{Arc, Mutex, OnceLock};

use resvg::tiny_skia;
use harfrust::{Direction, Feature, ShapeOptions, Shaper, ShaperData, ShaperInstance, Tag, UnicodeBuffer};
use skrifa::instance::{Location, LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider};

use crate::canvas_path::{Pen, Ring};
use crate::colour_glyph::Palette;
use crate::font::{Adjust, FileBytes, Synthesis};

// A face text is shaped and drawn in: the font of its file, where in its design space it is set (nowhere, for a font at its
// default instance), and its vertical metrics (font.rs `vertical_metrics`) there, which a line it sets a character of is
// laid out by. Made once per process (`face`).
struct Face {
    file: Arc<FontFile>,
    location: Location,
    instance: ShaperInstance,
    vertical: Option<crate::font::VerticalMetrics>,
    // Its weight, and whether it is slanted (font.rs `weight_and_slant`), which what it synthesizes as text falls back to it goes by.
    weight: f64,
    slanted: bool,
    // Whether the shaper sets a character by another glyph than the one mapped there (its GSUB's `FeatureVariations`).
    substitutes: bool,
    // The figures a `font-size-adjust` goes by, found as one falls back to it.
    figures: OnceLock<crate::font::Figures>,
}
// …a font, of all its instances: its file's bytes, the index of the font in them (a collection — a `.ttc` — holds
// several), and its shaping tables, parsed once.
struct FontFile {
    data: FileBytes,
    index: u32,
    shaper: ShaperData,
    // The features its GSUB has (a feature record of any script).
    features: Vec<[u8; 4]>,
    // Whether it draws colour glyphs (a `COLR`, `CBDT`, `sbix` or `SVG ` table): an emoji presentation's face.
    colour: bool,
}

impl FontFile {
    fn read(name: &str) -> Option<FontFile> {
        let (path, index) = crate::font::face_file(name);
        let (data, index) = (crate::font::file_bytes(path)?, index & 0xFFFF);
        let (shaper, features, colour) = {
            let font = FontRef::from_index(&data, index).ok()?;
            let colour = [b"COLR", b"CBDT", b"sbix", b"SVG "].iter().any(|tag| font.table_data(skrifa::Tag::new(tag)).is_some());
            (ShaperData::new(&font), gsub_features(&font), colour)
        };
        Some(FontFile { data, index, shaper, features, colour })
    }
    fn font(&self) -> FontRef<'_> {
        FontRef::from_index(&self.data, self.index).expect("a font `read` parsed")
    }
}

impl Face {
    // The face `name` (`font::face_name`) of `file`.
    fn of(file: Arc<FontFile>, name: &str) -> Option<Face> {
        let (location, instance, vertical, (weight, slanted), substitutes) = {
            let (font, location) = crate::font::font_in(&file.data, name)?;
            let instance = ShaperInstance::from_coords(&font, location.coords().iter().copied());
            let substitutes = !LocationRef::from(&location).is_default() && varies_glyphs(&font);
            let vertical = crate::font::vertical_metrics(&font, (&location).into());
            (location, instance, vertical, crate::font::weight_and_slant(&font, name), substitutes)
        };
        Some(Face { file, location, instance, vertical, weight, slanted, substitutes, figures: OnceLock::new() })
    }
    fn font(&self) -> FontRef<'_> {
        self.file.font()
    }
    fn at(&self) -> LocationRef<'_> {
        (&self.location).into()
    }
    fn shaper<'a>(&'a self, font: &FontRef<'a>) -> Shaper<'a> {
        self.file.shaper.shaper(font).instance(Some(&self.instance)).build()
    }
    fn maps(&self, c: char) -> bool {
        self.font().charmap().map(c).is_some()
    }
    fn upem(&self) -> f64 {
        f64::from(self.font().metrics(Size::unscaled(), LocationRef::default()).units_per_em)
    }
    fn has(&self, tag: &[u8; 4]) -> bool {
        self.file.features.contains(tag)
    }
    // …as a `font-size-adjust` has it, falling back to it: at how many times the font size.
    fn adjusted(self: Arc<Face>, adjust: Option<Adjust>) -> (Arc<Face>, f64) {
        let figures = || {
            let figures = crate::font::Figures::of(&self.font(), self.at());
            crate::font::Figures { cap_height: figures.cap_height.or(self.vertical.map(|v| v.asc)), ..figures }
        };
        let scale = adjust.map_or(1.0, |adjust| adjust.scale(self.figures.get_or_init(figures)));
        (self, scale)
    }
    // The advance in ems of `c`'s glyph, None where the face does not map it.
    fn advance(&self, c: char) -> Option<f64> {
        let font = self.font();
        let glyph = font.charmap().map(c)?;
        if self.substitutes {
            return Some(self.shaped(c.encode_utf8(&mut [0; 4]), &[]));
        }
        let units = font.glyph_metrics(Size::unscaled(), self.at()).advance_width(glyph)?;
        Some(f64::from(units) / self.upem())
    }
    // …and how far down a vertical line it goes, upright in it: its `vmtx` advance, or in a face with none its ascent and descent
    // (HarfBuzz's, and so Chrome's and Firefox's).
    fn descends(&self, c: char) -> Option<f64> {
        use skrifa::raw::TableProvider;
        let font = self.font();
        let glyph = font.charmap().map(c)?;
        let units = font.vmtx().ok().and_then(|vmtx| vmtx.advance(glyph));
        units.map(|units| f64::from(units) / self.upem()).or_else(|| self.vertical.map(|v| v.asc + v.desc))
    }
    // …and of `text` shaped with `features` on.
    fn shaped(&self, text: &str, features: &[[u8; 4]]) -> f64 {
        let font = self.font();
        let features: Vec<Feature> = features.iter().map(|t| Feature::new(Tag::new(t), 1, ..)).collect();
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let glyphs = self.shaper(&font).shape(buffer, ShapeOptions::new().features(&features));
        f64::from(glyphs.glyph_positions().iter().map(|p| p.x_advance).sum::<i32>()) / self.upem()
    }
}

// The face fontconfig named (`font::face_name`), made the first time it is asked for — None where it is none skrifa
// parses — of the file its font's other instances are of.
fn face(name: &str) -> Option<Arc<Face>> {
    let mut faces = FACES.get_or_init(Default::default).lock().ok()?;
    let Faces { known, asked } = &mut *faces;
    *asked += 1;
    // (…one asked for before found without a key made for it: asked once per character a split takes)
    if let Some((face, last)) = known.get_mut(name) {
        *last = *asked;
        return face.clone();
    }
    let (path, index) = crate::font::face_file(name);
    let font = crate::font::face_name(path, index & 0xFFFF);
    let file = known.get(&font).map(|(face, _)| face.as_ref().map(|face| face.file.clone())).unwrap_or_else(|| FontFile::read(&font).map(Arc::new));
    let made = |name: &str| file.clone().and_then(|file| Face::of(file, name)).map(Arc::new);
    let face = made(name);
    if font != name {
        known.entry(font).or_insert_with_key(|font| (made(font), *asked));
    }
    known.insert(name.to_owned(), (face.clone(), *asked));
    faces.forget();
    face
}
// The faces made, each with when it was last asked for, counted in asks.
#[derive(Default)]
struct Faces {
    known: HashMap<String, (Option<Arc<Face>>, u64)>,
    asked: u64,
}
static FACES: OnceLock<Mutex<Faces>> = OnceLock::new();
#[cfg(test)]
pub(crate) fn instances_made() -> usize {
    FACES.get_or_init(Default::default).lock().unwrap().known.keys().filter(|name| crate::font::is_set_elsewhere(name)).count()
}
impl Faces {
    // Let go of the instances of variable fonts asked for longest ago, a half of them once there are `INSTANCES`: a page can
    // set one at any number of weights, each made again where it is asked for again. The fonts themselves stay.
    const INSTANCES: usize = 512;
    fn forget(&mut self) {
        let mut instances: Vec<u64> = self.known.iter().filter(|(name, _)| crate::font::is_set_elsewhere(name)).map(|(_, &(_, last))| last).collect();
        if instances.len() >= Self::INSTANCES {
            let (_, &mut middle, _) = instances.select_nth_unstable(Self::INSTANCES / 2);
            self.known.retain(|name, (_, last)| *last >= middle || !crate::font::is_set_elsewhere(name));
        }
    }
}

// The face `name` with its axes set to `axes` over those of the named instance it is (`font::name_at`), None for a face not
// read.
pub(crate) fn instance_name(name: &str, axes: &[crate::font::Axis]) -> Option<String> {
    let face = face(name)?;
    let font = face.font();
    let location = font.axes().location(crate::font::named_instance(&font, name).into_iter().chain(axes.iter().copied()));
    Some(crate::font::name_at(name, &location))
}
// …the axes it has, each with the most it takes.
pub(crate) fn axes(name: &str) -> Vec<crate::font::Axis> {
    face(name).map_or_else(Vec::new, |face| face.font().axes().iter().map(|axis| (axis.tag(), axis.max_value())).collect())
}

// The face fontconfig finds for `pattern` (a character's `:charset=`, its presentation), asked once per process: the
// faces installed do not change under a running process.
fn fallback(pattern: String) -> Option<Arc<Face>> {
    static FALLBACKS: OnceLock<Mutex<HashMap<String, Option<Arc<Face>>>>> = OnceLock::new();
    let cached = FALLBACKS.get_or_init(Default::default).lock().ok()?.get(&pattern).cloned();
    cached.unwrap_or_else(|| {
        let found = crate::fontconfig::font_match(&pattern).and_then(|(name, _)| face(&name));
        FALLBACKS.get_or_init(Default::default).lock().ok()?.insert(pattern, found.clone());
        found
    })
}

// The face `c` is set in where `own` does not map it, as Chrome asks fontconfig: the first that has it — of the
// `presentation` a variation selector after it asks for: the colour emoji one (VS16), or one that is not (VS15) — or None
// where `own` sets it still, by its `.notdef`. (…a full-width character is asked for once per 256 code points: a page of
// Japanese text has a thousand, of one face)
fn fallback_for(own: &Face, c: char, presentation: &str) -> Option<Arc<Face>> {
    static WIDE: OnceLock<Mutex<FxHashMap<u32, Arc<Face>>>> = OnceLock::new();
    if presents(own, c, presentation) {
        return None;
    }
    let cp = u32::from(c);
    let wide = presentation.is_empty() && (crate::font::is_wide_char(cp) || (0x20000..0x40000).contains(&cp));
    if let Some(face) = Some(cp >> 8).filter(|_| wide).and_then(|block| WIDE.get_or_init(Default::default).lock().ok()?.get(&block).cloned()).filter(|f| f.maps(c)) {
        return Some(face);
    }
    let found = |presentation: &str| fallback(format!("{presentation}:charset={cp:x}")).filter(|f| f.maps(c));
    // (…whichever face has it where none has it in that presentation, and the text's own does not)
    let found = found(presentation).or_else(|| found("").filter(|_| !own.maps(c)))?;
    if wide {
        WIDE.get_or_init(Default::default).lock().ok()?.insert(cp >> 8, found.clone());
    }
    Some(found)
}
// Whether `own` sets `c` itself: a glyph of its own, or what the shaper sets by another character the face has — a space of
// some width (but an OGHAM SPACE MARK or an ideographic one, which Chrome and Firefox take a face that has them for), a
// NON-BREAKING HYPHEN — or hides (a control, a default-ignorable code point).
fn sets_itself(own: &Face, c: char) -> bool {
    own.maps(c) || (c.is_whitespace() && !matches!(c, '\u{1680}' | '\u{3000}')) || (c == '\u{2011}' && own.maps('\u{2010}')) || c.is_control() || ignorable(c)
}
// …in the `presentation` what is after it asks for: a pictograph in its emoji presentation only by a colour glyph of its
// own (Chrome: `⚓\u{FE0F}` in `Arial, 'Noto Sans Symbols'` is the system's colour emoji face's, `⚓` and `⚓\u{FE0E}` the
// symbols face's; in `Arial, E`, E a colour emoji `@font-face`, E's).
fn presents(own: &Face, c: char, presentation: &str) -> bool {
    if emoji_presented(u32::from(c), presentation) { own.file.colour && own.maps(c) } else { sets_itself(own, c) }
}
// …of the face `name` (`font::face_name`): whether a family of a `font-family` list that names it takes `c` (CSS Fonts 4
// §5, "if … the matched face does not contain a glyph for the character to be rendered, the next family name is
// selected", font.rs `member_for`). False for a face not read.
pub(crate) fn sets_presented(name: &str, c: char, presentation: &str) -> bool {
    face(name).is_some_and(|own| presents(&own, c, presentation))
}
// Whether `cp` in the `presentation` what is after it asks for is a pictograph in its emoji presentation.
pub(crate) fn emoji_presented(cp: u32, presentation: &str) -> bool {
    presentation == EMOJI && crate::unicode::is_emoji_base(cp)
}

// The advance in ems of the one character `c` set in the face `name` (`font::face_name`) at the `size-adjust` `scale`,
// as layout measures it (font.rs `unit_of`): its glyph's own, or its fallback face's (`fallback_for`, as `adjust` scales it),
// under the capitals `caps`. None for a face not read.
pub(crate) fn advance(name: &str, scale: f64, adjust: Option<Adjust>, caps: crate::font::Caps, c: char, presentation: &str) -> Option<f64> {
    let own = face(name)?;
    let (face, scale) = fallback_for(&own, c, presentation).map_or((own, scale), |f| f.adjusted(adjust));
    // (…one it does not map at all as the shaper sets it)
    if let Some(advance) = face.advance(c).filter(|_| caps == crate::font::Caps::Normal) {
        return Some(advance * scale);
    }
    let (text, size, features) = set_as(&caps_plan(&face, caps), c);
    Some(face.shaped(&text, features) * size * scale)
}

// …and how far down a vertical line it goes, upright in it.
pub(crate) fn descends(name: &str, scale: f64, adjust: Option<Adjust>, caps: crate::font::Caps, c: char, presentation: &str) -> Option<f64> {
    let own = face(name)?;
    let (face, scale) = fallback_for(&own, c, presentation).map_or((own, scale), |f| f.adjusted(adjust));
    if caps == crate::font::Caps::Normal {
        return Some(face.descends(c)? * scale);
    }
    let (text, size, _) = set_as(&caps_plan(&face, caps), c);
    text.chars().map(|c| face.descends(c)).sum::<Option<f64>>().map(|down| down * size * scale)
}

// The vertical metrics of the face the one character `c` is set in where the face `name` does not map it, in the
// `presentation` what is after it asks for (`fallback_for`), as `adjust` scales it — None where `name` sets it itself, or the
// face has none.
pub(crate) fn fallback_vertical(name: &str, adjust: Option<Adjust>, c: char, presentation: &str) -> Option<crate::font::VerticalMetrics> {
    let (face, scale) = fallback_for(&*face(name)?, c, presentation)?.adjusted(adjust);
    face.vertical.map(|v| v.scaled(scale))
}

// A run of the line in one face at one size: its text, the face, its size as a multiple of the font's (its face's
// `size-adjust`, and a synthesized small capital's 0.7), the features its capitals turn on, and the bold and slant it
// synthesizes.
struct Run {
    text: String,
    face: Arc<Face>,
    size: f64,
    features: &'static [[u8; 4]],
    synthesis: Synthesis,
    palette: Option<Arc<Palette>>,
}
impl Run {
    // Whether the letter it ends in and the marks on it make one character its face has with the mark `c` after them (NFC).
    fn composes(&self, c: char) -> bool {
        let is_mark = |c: char| crate::unicode::is_combining_mark(c.into());
        let Some((from, _)) = self.text.char_indices().rfind(|&(_, c)| !is_mark(c)) else { return false };
        let letter = self.text[from..].chars().chain([c]);
        let mut composed = icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize_iter(letter);
        matches!((composed.next(), composed.next()), (Some(one), None) if self.face.maps(one))
    }
}

// A synthesized small capital: a letter set as its capital at this fraction of the font size (Chrome's; Firefox's is
// 0.8, and CSS Fonts 4 §6.6 says only "scaled").
pub(crate) const SMALL_CAPS_SIZE: f64 = 0.7;

// How a face sets a `font-variant-caps` (CSS Fonts 4 §6.6): the features it turns on — on every character, or on the
// capitals a `unicase` without `unic` sets as small capitals (`CapsSynth::UpperAsSmall`) — and which letters it synthesizes
// where the face has no glyphs for them.
struct CapsPlan {
    features: &'static [[u8; 4]],
    synth: CapsSynth,
}
// The letters a face sets as capitals of their own (`SMALL_CAPS_SIZE`) for want of the glyphs: none, the lowercase
// (`small-caps`), every cased one (`all-small-caps`), the uppercase (a `unicase` of a face with no `smcp` either) — or the
// uppercase set as their lowercase's small capitals, the face's `smcp` (a `unicase` of a face with no `unic`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum CapsSynth {
    #[default]
    None,
    Lower,
    Cased,
    Upper,
    UpperAsSmall,
}
impl CapsSynth {
    // Whether `c` is set as its capital at `SMALL_CAPS_SIZE`. A caseless character never is: "it must not attempt to
    // simulate alternates for codepoints which are considered caseless" (Firefox; Chrome scales a digit and a space
    // under `all-small-caps` and `unicase`).
    pub(crate) fn scales(self, c: char) -> bool {
        match self {
            CapsSynth::Lower => lower(c),
            CapsSynth::Cased => lower(c) || upper(c),
            CapsSynth::Upper => upper(c),
            CapsSynth::None | CapsSynth::UpperAsSmall => false,
        }
    }
}
// A lowercase letter with a capital of its own; a capital with a lowercase of its own.
fn lower(c: char) -> bool {
    c.is_lowercase() && c.to_uppercase().next() != Some(c)
}
fn upper(c: char) -> bool {
    c.is_uppercase() && c.to_lowercase().next() != Some(c)
}

const SMCP: [[u8; 4]; 1] = [*b"smcp"];
const C2SC_SMCP: [[u8; 4]; 2] = [*b"c2sc", *b"smcp"];
const PCAP: [[u8; 4]; 1] = [*b"pcap"];
const C2PC_PCAP: [[u8; 4]; 2] = [*b"c2pc", *b"pcap"];
const UNIC: [[u8; 4]; 1] = [*b"unic"];
const TITL: [[u8; 4]; 1] = [*b"titl"];

// The face's plan for `caps`: its glyphs where its feature list has the features — decided per face, not per
// character, as §6.6 asks — and where it has not, petite capitals as small ones, small ones synthesized, a `unicase` as
// small capitals of the lowercased capitals, titling capitals as the face's own.
fn caps_plan(face: &Face, caps: crate::font::Caps) -> CapsPlan {
    use crate::font::Caps;
    let plan = |features: &'static [[u8; 4]], synth| CapsPlan { features, synth };
    match caps {
        Caps::Normal => plan(&[], CapsSynth::None),
        Caps::SmallCaps if face.has(b"smcp") => plan(&SMCP, CapsSynth::None),
        Caps::SmallCaps => plan(&[], CapsSynth::Lower),
        Caps::AllSmallCaps if face.has(b"smcp") && face.has(b"c2sc") => plan(&C2SC_SMCP, CapsSynth::None),
        Caps::AllSmallCaps => plan(&[], CapsSynth::Cased),
        Caps::PetiteCaps if face.has(b"pcap") => plan(&PCAP, CapsSynth::None),
        Caps::PetiteCaps => caps_plan(face, Caps::SmallCaps),
        Caps::AllPetiteCaps if face.has(b"pcap") && face.has(b"c2pc") => plan(&C2PC_PCAP, CapsSynth::None),
        Caps::AllPetiteCaps => caps_plan(face, Caps::AllSmallCaps),
        Caps::Unicase if face.has(b"unic") => plan(&UNIC, CapsSynth::None),
        Caps::Unicase if face.has(b"smcp") => plan(&SMCP, CapsSynth::UpperAsSmall),
        Caps::Unicase => plan(&[], CapsSynth::Upper),
        Caps::TitlingCaps if face.has(b"titl") => plan(&TITL, CapsSynth::None),
        Caps::TitlingCaps => plan(&[], CapsSynth::None),
    }
}
// How the plan sets `c`: the text it shapes it as — its capital, or a capital's lowercase — the fraction of the size it
// is set at, and the features it turns on for it.
fn set_as(plan: &CapsPlan, c: char) -> (String, f64, &'static [[u8; 4]]) {
    match plan.synth {
        CapsSynth::UpperAsSmall if upper(c) => (c.to_lowercase().collect(), 1.0, plan.features),
        CapsSynth::UpperAsSmall => (c.to_string(), 1.0, &[]),
        synth if lower(c) && synth.scales(c) => (c.to_uppercase().collect(), SMALL_CAPS_SIZE, plan.features),
        synth if synth.scales(c) => (c.to_string(), SMALL_CAPS_SIZE, plan.features),
        _ => (c.to_string(), 1.0, plan.features),
    }
}

// The capitals `caps` of the face fontconfig named (`font::face_name`), as layout measures them (font.rs
// `register_caps`): each printable ASCII character's advance in ems as the face sets it — its
// substituted glyph's, or its capital's at `SMALL_CAPS_SIZE` — None where it maps none. None for a face not read.
pub(crate) fn caps_advances(name: &str, caps: crate::font::Caps) -> Option<[Option<f64>; 128]> {
    let face = face(name)?;
    let plan = caps_plan(&face, caps);
    let mut ascii = [None; 128];
    for cp in 32u8..=126 {
        let (text, size, features) = set_as(&plan, char::from(cp));
        if text.chars().all(|c| face.maps(c)) {
            ascii[usize::from(cp)] = Some(face.shaped(&text, features) * size).filter(|&a| a > 0.0);
        }
    }
    Some(ascii)
}

// …and those of a variable font's face whose glyphs its instance substitutes (`Face::substitutes`), None for any other.
pub(crate) fn substituted_advances(name: &str) -> Option<[Option<f64>; 128]> {
    // (…asked of every face registered: one at its default instance is none, and its file not read for it)
    if !name.contains('\0') || !face(name)?.substitutes {
        return None;
    }
    caps_advances(name, crate::font::Caps::Normal)
}

// The line's own face: the one `handle` (font.rs) names, or — where it is a split, of `unicode-range`s or of the families of
// its list — the member a character picks, in the presentation the character `next` after it asks for; its
// `size-adjust`, the bold and slant it synthesizes, and the palette of its colours.
fn face_of_handle(handle: i32, c: char, next: Option<u32>) -> Option<(Arc<Face>, f64, Synthesis, Option<Arc<Palette>>)> {
    let handle = crate::font::with_font(handle, |fm| fm.member_handle(u32::from(c), next))?.unwrap_or(handle);
    let ((name, scale, _), synthesis, palette) = crate::font::with_font(handle, |fm| (fm.source(), fm.synthesis(), fm.palette()))?;
    Some((face(&name)?, scale, synthesis, palette))
}

// What a character is asked a fallback face for in its emoji presentation, and in its text one.
const EMOJI: &str = "emoji:color=true";
const TEXT: &str = ":color=false";
// …by what is after it: VARIATION SELECTOR-16, an emoji modifier or a joiner ask for the one, VARIATION SELECTOR-15 for the
// other.
pub(crate) fn presentation(next: Option<u32>) -> &'static str {
    match next {
        Some(0xFE0F | 0x200D | 0x1F3FB..=0x1F3FF) => EMOJI,
        Some(0xFE0E) => TEXT,
        _ => "",
    }
}
// …and its place among the three (none, the emoji one, the text one), what a face keeps a character's answers by.
pub(crate) fn presentation_index(next: Option<u32>) -> (&'static str, usize) {
    match presentation(next) {
        EMOJI => (EMOJI, 1),
        TEXT => (TEXT, 2),
        _ => ("", 0),
    }
}
// …what `rest` starts with that is drawn as one with `c`, taken off it (UTS #51's emoji sequences): a variation selector,
// a modifier, a keycap's enclosing mark, and each pictograph a ZERO WIDTH JOINER joins, with its own.
fn sequence_after(c: char, rest: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let pictograph = |c: char| crate::unicode::is_extended_pictographic(u32::from(c));
    let mut out = String::new();
    let mut joins = pictograph(c);
    while let Some(&next) = rest.peek() {
        let taken = match next {
            '\u{FE0E}' | '\u{FE0F}' => out.is_empty() || out.contains('\u{200D}'),
            '\u{1F3FB}'..='\u{1F3FF}' => joins,
            '\u{20E3}' => out == "\u{FE0F}" && matches!(c, '#' | '*' | '0'..='9'),
            '\u{200D}' => joins && rest.clone().nth(1).is_some_and(pictograph),
            _ => out.ends_with('\u{200D}'),
        };
        if !taken {
            break;
        }
        joins |= pictograph(next);
        out.push(next);
        rest.next();
    }
    out
}

// The line split into runs by the face each character is set in: the line's own (`face_of_handle`), else — for a
// character it does not map — fontconfig's face for that character (the first face that has it, as Chrome asks
// fontconfig), else the line's own still (its `.notdef`); and by how that face sets it under the capitals the handle
// sets (`caps_plan`): with its features, or a letter as its capital at `SMALL_CAPS_SIZE`.
fn runs(text: &str, handle: i32) -> Vec<Run> {
    let (caps, adjust, wanted) = crate::font::with_font(handle, |fm| (fm.caps(), fm.adjust(), fm.wanted())).unwrap_or_default();
    let mut out: Vec<Run> = Vec::new();
    // (…the plan asked again only as the face changes, which within a run it rarely does)
    let mut plan: Option<(Arc<Face>, CapsPlan)> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        // (…with what is after it and drawn as one with it, which picks its presentation, as Chrome picks the face by it)
        let sequence = sequence_after(c, &mut chars);
        let next = sequence.chars().next().map(u32::from);
        // (…a mark whose letter's face has the two as one character, which the shaper sets: `n\u{303}` is the face's own `ñ`)
        if let Some(run) = out.last_mut().filter(|run| crate::unicode::is_combining_mark(c.into()) && run.composes(c)) {
            run.text.push(c);
            run.text.push_str(&sequence);
            continue;
        }
        let Some((own, scale, synthesis, palette)) = face_of_handle(handle, c, next) else { continue };
        let (face, scale, synthesis) = match fallback_for(&own, c, presentation(next)) {
            Some(fallback) => {
                let (face, scale) = fallback.adjusted(adjust);
                let synthesis = wanted.of(face.weight, face.slanted);
                (face, scale, synthesis)
            }
            None => (own, scale, synthesis),
        };
        if !plan.as_ref().is_some_and(|(f, _)| Arc::ptr_eq(f, &face)) {
            plan = Some((face.clone(), caps_plan(&face, caps)));
        }
        let (mut set, at, features) = set_as(&plan.as_ref().expect("planned above").1, c);
        let size = scale * at;
        set.push_str(&sequence);
        match out.last_mut() {
            Some(run) if Arc::ptr_eq(&run.face, &face) && run.size == size && run.features == features && run.synthesis == synthesis && run.palette == palette => run.text.push_str(&set),
            _ => out.push(Run { text: set, face, size, features, synthesis, palette }),
        }
    }
    out
}
// A Default_Ignorable_Code_Point the line keeps in its own face, for the shaper to hide (zero-width spaces and joiners,
// the bidi marks and embeddings, word joiners and invisible operators, variation selectors, the BOM, tags).
fn ignorable(c: char) -> bool {
    matches!(u32::from(c), 0xAD | 0x34F | 0x61C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFF8 | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}
// Whether a font's GSUB sets other glyphs at some of its instances (its `FeatureVariations`).
fn varies_glyphs(font: &FontRef) -> bool {
    use skrifa::raw::TableProvider;
    font.gsub().is_ok_and(|gsub| gsub.feature_variations().is_some())
}
// The features a face's GSUB has (a feature record of any script).
fn gsub_features(font: &FontRef) -> Vec<[u8; 4]> {
    use skrifa::raw::TableProvider;
    let mut tags: Vec<[u8; 4]> = font.gsub().ok().and_then(|g| g.feature_list().ok()).map_or_else(Vec::new, |list| list.feature_records().iter().map(|r| r.feature_tag().to_be_bytes()).collect());
    tags.sort_unstable();
    tags.dedup();
    tags
}

// A glyph placed on the line: its face, its id, and where its origin lies (px, the pen's x and the baseline's y-up
// offset), at the scale its face's units are drawn at, with the bold and slant its run synthesizes.
struct Placed {
    face: Arc<Face>,
    glyph: u32,
    x: f64,
    y: f64,
    scale: f64,
    synthesis: Synthesis,
    palette: Option<Arc<Palette>>,
}
impl Placed {
    // `rings` in its font's units, y up, on the line: a synthesized slant's leant.
    fn set(&self, rings: Vec<Ring>) -> Vec<Ring> {
        let place = |(x, y): (f64, f64)| (self.x + (x + self.synthesis.skew * y) * self.scale, -self.y - y * self.scale);
        rings.into_iter().map(|ring| ring.into_iter().map(place).collect()).collect()
    }
}

// How a line is set: in the face `handle` (font.rs) at `size` px, before a face's `size-adjust`; kerned or not; on the base
// direction `rtl` says; and with `letter` px after each character that takes a letter spacing (font.rs `takes_spacing`) and
// `word` px after each space.
#[derive(Clone, Copy)]
pub(crate) struct Set {
    pub(crate) handle: i32,
    pub(crate) size: f64,
    pub(crate) kerning: bool,
    pub(crate) rtl: bool,
    pub(crate) letter: f64,
    pub(crate) word: f64,
}

// The line shaped: its glyphs placed, and its advance (px). The capitals the handle sets turn a face's features on, or
// synthesize them (`runs`). Its characters are put in visual order by the Unicode bidirectional algorithm (UAX #9) on the
// base direction — the canvas's `direction` — and each level run shaped in its own direction, a right-to-left one's face runs
// laid down from its end; no two letters a ligature where a spacing parts them (CSS Text 3 §8.2).
fn shape(text: &str, set: &Set) -> (Vec<Placed>, f64) {
    let &Set { handle, size, rtl, .. } = set;
    // (…upright in a vertical line, as its font has it there)
    let vertical = crate::font::with_font(handle, |fm| fm.is_upright()).unwrap_or(false);
    let off = [(!set.kerning, b"kern"), (set.letter != 0.0, b"liga"), (set.letter != 0.0, b"clig")].into_iter().filter(|&(off, _)| off).map(|(_, tag)| tag);
    let mut placed = Vec::new();
    let mut pen = 0.0;
    let base = if rtl { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
    let bidi = unicode_bidi::BidiInfo::new_with_data_source(&crate::bidi::Classes, text, Some(base));
    let mut ordered: Vec<(Run, bool)> = Vec::new();
    for para in &bidi.paragraphs {
        let (levels, visual) = bidi.visual_runs(para, para.range.clone());
        for range in visual {
            let rtl_run = levels[range.start].is_rtl();
            let mut face_runs = runs(&text[range], handle);
            if rtl_run {
                face_runs.reverse();
            }
            ordered.extend(face_runs.into_iter().map(|run| (run, rtl_run)));
        }
    }
    for (run, rtl_run) in ordered {
        let font = run.face.font();
        let scale = size * run.size / run.face.upem();
        let shaper = run.face.shaper(&font);
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(&run.text);
        buffer.set_direction(if rtl_run { Direction::RightToLeft } else { Direction::LeftToRight });
        buffer.guess_segment_properties();
        let features: Vec<Feature> = off.clone().map(|t| Feature::new(Tag::new(t), 0, ..)).chain(run.features.iter().chain(vertical.then_some(b"vert")).map(|t| Feature::new(Tag::new(t), 1, ..))).collect();
        let glyphs = shaper.shape(buffer, ShapeOptions::new().features(&features));
        let mut cluster = None;
        // (…what follows the character the pen is in)
        let mut after = 0.0;
        for (info, pos) in glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()) {
            let from = &run.text[info.cluster as usize..];
            let begins = cluster.replace(info.cluster) != Some(info.cluster) && !from.starts_with(['\u{202D}', '\u{202E}']);
            let space = from.starts_with([' ', '\u{a0}']);
            if begins {
                let mut before = run.text[..info.cluster as usize].chars();
                let spaced = from.chars().next().is_some_and(|c| crate::font::takes_spacing(u32::from(c), before.next_back().map_or(-1, |c| i64::from(u32::from(c)))));
                let own = if spaced { set.letter } else { 0.0 } + if space { set.word } else { 0.0 };
                pen += std::mem::replace(&mut after, own);
            }
            let (x, y) = (pen + f64::from(pos.x_offset) * scale, f64::from(pos.y_offset) * scale);
            placed.push(Placed { face: run.face.clone(), glyph: info.glyph_id, x, y, scale, synthesis: run.synthesis, palette: run.palette.clone() });
            pen += f64::from(pos.x_advance) * scale;
        }
        pen += after;
    }
    (placed, pen)
}

// A glyph's outline as rings in px, y down from the baseline: its curves flattened.
#[derive(Default)]
struct Rings {
    rings: Vec<Ring>,
    cur: Ring,
    at: (f64, f64),
    // The glyph's origin on the line, and the px per font unit.
    origin: (f64, f64),
}

impl Rings {
    fn point(&self, x: f32, y: f32) -> (f64, f64) {
        (self.origin.0 + f64::from(x), self.origin.1 - f64::from(y))
    }
    fn push(&mut self, p: (f64, f64)) {
        self.cur.push(p);
        self.at = p;
    }
    // A curve through `ctrl` to `to`, as enough straight pieces that none strays a tenth of a pixel.
    fn curve(&mut self, ctrl: &[(f64, f64)], to: (f64, f64)) {
        let from = self.at;
        let len: f64 = std::iter::once(from).chain(ctrl.iter().copied()).zip(ctrl.iter().copied().chain([to])).map(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1)).sum();
        let n = (len / 2.0).sqrt().ceil().clamp(1.0, 64.0) as usize;
        for i in 1..=n {
            let t = i as f64 / n as f64;
            let u = 1.0 - t;
            let p = match ctrl {
                [c] => (u * u * from.0 + 2.0 * u * t * c.0 + t * t * to.0, u * u * from.1 + 2.0 * u * t * c.1 + t * t * to.1),
                [c1, c2] => (
                    u * u * u * from.0 + 3.0 * u * u * t * c1.0 + 3.0 * u * t * t * c2.0 + t * t * t * to.0,
                    u * u * u * from.1 + 3.0 * u * u * t * c1.1 + 3.0 * u * t * t * c2.1 + t * t * t * to.1,
                ),
                _ => to,
            };
            self.push(p);
        }
    }
}

impl OutlinePen for Rings {
    fn move_to(&mut self, x: f32, y: f32) {
        self.close();
        let p = self.point(x, y);
        self.push(p);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.point(x, y);
        self.push(p);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (c, to) = (self.point(cx0, cy0), self.point(x, y));
        self.curve(&[c], to);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (c1, c2, to) = (self.point(cx0, cy0), self.point(cx1, cy1), self.point(x, y));
        self.curve(&[c1, c2], to);
    }
    fn close(&mut self) {
        if self.cur.len() > 2 {
            self.rings.push(std::mem::take(&mut self.cur));
        } else {
            self.cur.clear();
        }
    }
}

// A glyph drawn in colours of its own, not in the text's: a painting (its font's `COLR`: colour_glyph.rs) or a picture (its
// `CBDT` or `sbix`, an emoji's). `shape` is what its ink is taken for, a ring or more in px: a painting's outlines or its
// box, a picture's box. `after` is how many of the line's rings are of the glyphs before it.
struct Coloured<'a> {
    glyph: &'a Placed,
    shape: Vec<Ring>,
    after: usize,
    picture: Option<Picture<'a>>,
}
// …its box (left, top from the baseline, width, height; a synthesized slant's not leant) and its file.
struct Picture<'a> {
    at: [f64; 4],
    png: &'a [u8],
}

impl<'a> Coloured<'a> {
    // …None for a glyph that has no colours: the line's to fill.
    fn of(g: &'a Placed, font: &FontRef<'a>, upem: f64, after: usize) -> Option<Coloured<'a>> {
        if !g.face.file.colour {
            return None;
        }
        let rect = |l: f64, t: f64, r: f64, b: f64| vec![(l, t), (r, t), (r, b), (l, b)];
        if let Some(painting) = crate::colour_glyph::of(font, g.glyph) {
            let shape = match crate::colour_glyph::clip_box(g.face.at(), &painting) {
                Some(b) => g.set(vec![rect(f64::from(b.x_min), f64::from(b.y_min), f64::from(b.x_max), f64::from(b.y_max))]),
                None => layers(g, font, &painting),
            };
            return Some(Coloured { glyph: g, shape, after, picture: None });
        }
        let picture = Picture::of(g, font, upem)?;
        let [l, t, w, h] = picture.at;
        let lean = |(x, y): (f64, f64)| (x - g.synthesis.skew * (y + g.y), y);
        Some(Coloured { glyph: g, shape: vec![rect(l, t, l + w, t + h).into_iter().map(lean).collect()], after, picture: Some(picture) })
    }
    // The outlines of a painting's layers — none of a picture.
    fn outlines(&self) -> Vec<Ring> {
        let font = self.glyph.face.font();
        crate::colour_glyph::of(&font, self.glyph.glyph).map_or(Vec::new(), |painting| layers(self.glyph, &font, &painting))
    }
    // Its picture on a line condensed by `squeeze`, a pixel a px of it, or fewer for one of very many.
    fn pictured(&self, foreground: [u8; 3], squeeze: f64) -> Option<GlyphPicture> {
        const MOST: f64 = 4096.0;
        let on = tiny_skia::Transform::from_scale(squeeze as f32, 1.0);
        let seen = bounds(&self.shape, on)?;
        let (left, top) = (seen.left().floor(), seen.top().floor());
        let [w, h] = [seen.right().ceil() - left, seen.bottom().ceil() - top].map(f64::from);
        let k = (MOST / w.max(h)).min(1.0);
        let size = [w, h].map(|side| (side * k).ceil() as u32);
        let mut onto = tiny_skia::Pixmap::new(size[0], size[1])?;
        let mut over = vec![0; (size[0] * size[1]) as usize];
        self.paint(foreground, on.post_translate(-left, -top).post_scale(k as f32, k as f32), &mut onto, &mut over)?;
        let at = [f64::from(left), f64::from(top), f64::from(size[0]) / k, f64::from(size[1]) / k];
        Some(GlyphPicture { at, size, rgba: crate::image_decode::unpremultiplied(&onto) })
    }
    // Draw it onto `onto`, `to` mapping the line's px to its pixels, what is in the text's own colour in `foreground`, and
    // over the ink in `over` — on a pixmap no larger than what is seen of it, which is where its pixels are: none for one out
    // of sight.
    fn paint(&self, foreground: [u8; 3], to: tiny_skia::Transform, onto: &mut tiny_skia::Pixmap, over: &mut [u8]) -> Option<Bounds> {
        let seen = bounds(&self.shape, to)?.intersect(&Bounds::from_xywh(0.0, 0.0, onto.width() as f32, onto.height() as f32)?)?;
        let (left, top) = (seen.left().floor(), seen.top().floor());
        let mut own = tiny_skia::Pixmap::new((seen.right().ceil() - left) as u32, (seen.bottom().ceil() - top) as u32)?;
        let to = to.post_translate(-left, -top);
        let g = self.glyph;
        let skew = g.synthesis.skew as f32;
        if let Some(picture) = &self.picture {
            picture.paint(to.pre_concat(tiny_skia::Transform::from_row(1.0, 0.0, -skew, 1.0, -skew * g.y as f32, 0.0)), &mut own);
        } else {
            let font = g.face.font();
            let painting = crate::colour_glyph::of(&font, g.glyph)?;
            let k = g.scale as f32;
            let to = to.pre_concat(tiny_skia::Transform::from_row(k, 0.0, skew * k, -k, g.x as f32, -g.y as f32));
            crate::colour_glyph::paint(&font, g.face.at(), &painting, g.glyph, g.palette.as_deref(), foreground, to, &mut own);
        }
        onto.draw_pixmap(left as i32, top as i32, own.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
        let stride = onto.width() as usize;
        let rows = over.chunks_exact_mut(stride).skip(top as usize);
        for (row, drawn) in rows.zip(own.pixels().chunks_exact(own.width() as usize)) {
            for (ink, px) in row[left as usize..].iter_mut().zip(drawn) {
                *ink = (u16::from(*ink) * u16::from(255 - px.alpha()) / 255) as u8;
            }
        }
        Some(seen)
    }
}

// The outlines the glyph `g`'s `painting` is made of, on its line.
fn layers(g: &Placed, font: &FontRef, painting: &skrifa::color::ColorGlyph) -> Vec<Ring> {
    let outline = |(glyph, to): (skrifa::GlyphId, tiny_skia::Transform)| {
        let mut pen = Rings::default();
        if let Some(outline) = font.outline_glyphs().get(glyph) {
            let _ = outline.draw(DrawSettings::unhinted(Size::unscaled(), g.face.at()), &mut pen);
            pen.close();
        }
        // (…a pen's y is down, a font's up)
        let [xx, yx, xy, yy, dx, dy] = [to.sx, to.ky, to.kx, to.sy, to.tx, to.ty].map(f64::from);
        pen.rings.iter_mut().flatten().for_each(|p| *p = (xx * p.0 - xy * p.1 + dx, yx * p.0 - yy * p.1 + dy));
        pen.rings
    };
    g.set(crate::colour_glyph::outlines(font, g.face.at(), painting, g.glyph).into_iter().flat_map(outline).collect())
}

// The box round `rings` once `to` maps them: None where there is nothing in it.
type Bounds = tiny_skia::Rect;
fn bounds<'r>(rings: impl IntoIterator<Item = &'r Ring>, to: tiny_skia::Transform) -> Option<Bounds> {
    let points = rings.into_iter().flatten().map(|&(x, y)| {
        let mut p = tiny_skia::Point::from_xy(x as f32, y as f32);
        to.map_point(&mut p);
        p
    });
    let none = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    let [l, t, r, b] = points.fold(none, |[l, t, r, b], p| [l.min(p.x), t.min(p.y), r.max(p.x), b.max(p.y)]);
    tiny_skia::Rect::from_ltrb(l, t, r, b)
}

impl<'a> Picture<'a> {
    // The glyph `g`'s bitmap at its size — None where its face has none for it.
    fn of(g: &Placed, font: &FontRef<'a>, upem: f64) -> Option<Picture<'a>> {
        let strikes = skrifa::bitmap::BitmapStrikes::new(font);
        let glyph = strikes.glyph_for_size(Size::new((g.scale * upem) as f32), skrifa::GlyphId::new(g.glyph))?;
        let skrifa::bitmap::BitmapData::Png(png) = glyph.data else { return None };
        // (…its size is in its header, `IHDR` its first chunk: one out of sight is never decoded)
        let side = |at: usize| Some(f64::from(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?)));
        let k = g.scale * upem / f64::from(glyph.ppem_y);
        let (w, h) = (side(16)? * k, side(20)? * k);
        let top = match glyph.placement_origin {
            skrifa::bitmap::Origin::TopLeft => -f64::from(glyph.inner_bearing_y) * k,
            skrifa::bitmap::Origin::BottomLeft => -f64::from(glyph.inner_bearing_y) * k - h,
        };
        Some(Picture { at: [g.x + f64::from(glyph.inner_bearing_x) * k, top - g.y, w, h], png })
    }
    fn paint(&self, to: tiny_skia::Transform, onto: &mut tiny_skia::Pixmap) {
        let [left, top, w, h] = self.at;
        // (…each colour by its alpha, so that none a clear pixel hides runs into what is beside it as it is made smaller)
        let Ok(image) = image::load_from_memory_with_format(self.png, image::ImageFormat::Png) else { return };
        let mut image = image.to_rgba8();
        for px in image.pixels_mut() {
            let a = u16::from(px[3]);
            px.0[..3].iter_mut().for_each(|c| *c = ((u16::from(*c) * a + 127) / 255) as u8);
        }
        let shown = [w, h].map(|v| v.ceil().max(1.0) as u32);
        if shown[0] < image.width() && shown[1] < image.height() {
            image = image::imageops::resize(&image, shown[0], shown[1], image::imageops::FilterType::Triangle);
        }
        let (iw, ih) = image.dimensions();
        let Some(pixels) = tiny_skia::PixmapRef::from_bytes(&image, iw, ih) else { return };
        let to = to.pre_translate(left as f32, top as f32).pre_scale((w / f64::from(iw)) as f32, (h / f64::from(ih)) as f32);
        let smooth = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
        onto.draw_pixmap(0, 0, pixels, &smooth, to, None);
    }
}

// The ink of a line, in px (y down from the baseline, x from the pen's start).
#[derive(Default)]
struct Ink<'a> {
    // Its glyphs' outlines — a synthesized slant's sheared about the baseline, a synthesized bold's stroked as well
    // (`embolden`) — or those of their strokes…
    rings: Vec<Ring>,
    // …the glyphs that have colours of their own…
    coloured: Vec<Coloured<'a>>,
    // …and its left and right edges: each glyph's own rounded out to whole pixels from its origin, as Skia bounds a glyph
    // (Chrome's actualBoundingBoxLeft / Right, measured) — None for a line with no ink.
    edges: Option<(f64, f64)>,
}
impl<'a> Ink<'a> {
    // That of the glyphs `placed` — filled, or stroked with `stroke`, but for one that has colours of its own.
    fn of(placed: &'a [Placed], stroke: Option<&Pen>) -> Ink<'a> {
        let mut ink = Ink::default();
        let mut pen = Rings::default();
        for g in placed {
            let (font, upem) = (g.face.font(), g.face.upem());
            if let Some(coloured) = Coloured::of(g, &font, upem, pen.rings.len()) {
                ink.widen(g, &coloured.shape);
                ink.coloured.push(coloured);
                continue;
            }
            let Some(outline) = font.outline_glyphs().get(skrifa::GlyphId::new(g.glyph)) else { continue };
            pen.origin = (g.x, -g.y);
            let first = pen.rings.len();
            let settings = DrawSettings::unhinted(Size::new((g.scale * upem) as f32), g.face.at());
            if outline.draw(settings, &mut pen).is_ok() {
                pen.close();
            }
            if g.synthesis.skew != 0.0 {
                for p in pen.rings[first..].iter_mut().flatten() {
                    p.0 -= g.synthesis.skew * p.1;
                }
            }
            let bold = if g.synthesis.bold { bolder(g.scale * upem) } else { 0.0 };
            if let Some(stroke) = stroke {
                // (…a synthesized bold's as much wider, as Skia has it)
                let glyph = pen.rings.split_off(first);
                pen.rings.extend(crate::canvas_path::stroked(&glyph, &stroke.scaled(1.0, bold)));
            } else if bold > 0.0 {
                let mut glyph = pen.rings.split_off(first);
                crate::canvas_path::embolden(&mut glyph, bold);
                pen.rings.extend(glyph);
            }
            ink.widen(g, &pen.rings[first..]);
        }
        Ink { rings: pen.rings, ..ink }
    }
    // …each glyph's apart, but where no two of them meet: one over another shows through it.
    fn apart(placed: &'a [Placed], stroke: Option<&Pen>) -> Vec<Ink<'a>> {
        let inks: Vec<Ink> = placed.iter().map(|g| Ink::of(std::slice::from_ref(g), stroke)).collect();
        let mut boxes: Vec<Bounds> = inks.iter().filter_map(|ink| bounds(ink.shapes(), tiny_skia::Transform::identity())).collect();
        boxes.sort_by(|a, b| a.left().total_cmp(&b.left()));
        let mut reached = f32::NEG_INFINITY;
        let meet = boxes.iter().any(|b| {
            let meets = b.left() < reached;
            reached = reached.max(b.right());
            meets
        });
        if meet { inks } else { vec![Ink::of(placed, stroke)] }
    }
    // The edges as far as the glyph `g`, whose ink is `rings`, reaches.
    fn widen(&mut self, g: &Placed, rings: &[Ring]) {
        let xs = rings.iter().flatten().map(|p| p.0 - g.x);
        let (l, r) = xs.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, r), x| (l.min(x), r.max(x)));
        if l.is_finite() {
            let (l, r) = (g.x + l.floor(), g.x + r.ceil());
            self.edges = Some(self.edges.map_or((l, r), |(el, er)| (el.min(l), er.max(r))));
        }
    }
    // Every ring it is taken for.
    fn shapes(&self) -> impl Iterator<Item = &Ring> {
        self.rings.iter().chain(self.coloured.iter().flat_map(|c| &c.shape))
    }
    // Its coloured glyphs painted on `width` × `height` pixels, `to` mapping the line's px to them — None where it has none.
    fn painting(&self, foreground: [u8; 3], to: [f64; 6], width: usize, height: usize) -> Option<Painting> {
        if self.coloured.is_empty() {
            return None;
        }
        let mut onto = tiny_skia::Pixmap::new(width as u32, height as u32)?;
        let mut over = vec![0; width * height];
        let [a, b, c, d, e, f] = to.map(|v| v as f32);
        let placed = tiny_skia::Transform::from_row(a, b, c, d, e, f);
        let mut painted: Option<Bounds> = None;
        let next = self.coloured.iter().skip(1).map(|glyph| glyph.after).chain([self.rings.len()]);
        for (glyph, until) in self.coloured.iter().zip(next) {
            painted = [painted, glyph.paint(foreground, placed, &mut onto, &mut over)].into_iter().flatten().reduce(|a, b| a.join(&b).unwrap_or(a));
            // (…the glyphs after it over it, all of them: a letter is of several rings, its holes too)
            let after = &self.rings[glyph.after..until];
            if painted.is_some_and(|painted| bounds(after, placed).is_some_and(|b| b.intersect(&painted).is_some())) {
                let [a, b, c, d, e, f] = to;
                let after: Vec<Ring> = after.iter().map(|ring| ring.iter().map(|&(x, y)| (a * x + c * y + e, b * x + d * y + f)).collect()).collect();
                let _ = crate::canvas::cover_rings(&after, false, width, height, (0.0, 0.0), &mut |x, y, c| {
                    let ink = &mut over[y * width + x];
                    *ink += (c * f64::from(255 - *ink)).round() as u8;
                });
            }
        }
        Some(Painting { rgba: crate::image_decode::unpremultiplied(&onto), over })
    }
}

// Where the glyphs of `text`, of one bidi level, set in the face `handle` at `size` px from the pen's start — condensed to
// `width` where the shaped line is wider — ink the band from `top` to `bottom` px below the baseline: from where to where
// each contour is in it (paint/text.rs, a line that skips the ink).
pub(crate) fn ink_across(text: &str, handle: i32, size: f64, rtl: bool, width: f64, [top, bottom]: [f64; 2]) -> Vec<[f64; 2]> {
    let (placed, advance) = shape(text, &Set { handle, size, kerning: true, rtl, letter: 0.0, word: 0.0 });
    let squeeze = if width > 0.0 && advance > width { width / advance } else { 1.0 };
    let ink = Ink::of(&placed, None);
    let of_ring = |ring: &Ring| {
        let (mut l, mut r) = (f64::INFINITY, f64::NEG_INFINITY);
        for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            // (…the part of the side in the band, if any is)
            let at = |y: f64| if a.1 == b.1 { a.0 } else { a.0 + (b.0 - a.0) * ((y - a.1) / (b.1 - a.1)).clamp(0.0, 1.0) };
            if a.1.max(b.1) > top && a.1.min(b.1) < bottom {
                let ends = if a.1 == b.1 { [a.0, b.0] } else { [at(top), at(bottom)] };
                (l, r) = (l.min(ends[0]).min(ends[1]), r.max(ends[0]).max(ends[1]));
            }
        }
        (l <= r).then_some([l, r])
    };
    // (…a picture, an emoji's, is not skipped: Chrome and Firefox)
    let painted = ink.coloured.iter().filter(|glyph| glyph.picture.is_none()).flat_map(|glyph| &glyph.shape);
    ink.rings.iter().chain(painted).filter_map(of_ring).map(|span| span.map(|x| x * squeeze)).collect()
}

// A face's own underline, per em: how far below the baseline its top is, and its thickness (its `post` table's).
pub(crate) fn own_underline(handle: i32) -> Option<[f64; 2]> {
    use skrifa::raw::TableProvider;
    let (name, scale, _) = crate::font::with_font(handle, |fm| fm.source())?;
    let face = face(&name)?;
    let font = face.font();
    let post = font.post().ok()?;
    let of = |units: f64| units * scale / face.upem();
    let at = |units: i16, tag: &[u8; 4]| f64::from(units) + crate::font::metric_delta(&font, face.at(), tag);
    let (position, thickness) = (at(post.underline_position().to_i16(), b"undo"), at(post.underline_thickness().to_i16(), b"unds"));
    (thickness > 0.0).then(|| [of(-position), of(thickness)])
}

// `text`, of one bidi level, set as `set` says and condensed to `width` where the shaped line is wider: an SVG `<text>`'s
// stretch, whose advance the layout measured (svg_paint.rs) — in that level's order whatever its characters are, as paint.rs
// has its pieces. `draw` its glyphs, and how much it is condensed.
fn stretch<R>(text: &str, set: &Set, width: f64, draw: impl FnOnce(&[Placed], f64) -> R) -> R {
    let text = match set.rtl {
        true => format!("\u{202E}{text}"),
        false if text.chars().any(crate::bidi::rtl_char) => format!("\u{202D}{text}"),
        false => text.to_owned(),
    };
    let (placed, advance) = shape(&text, set);
    draw(&placed, if advance > width && width > 0.0 { width / advance } else { 1.0 })
}
// …its outlines, those of a painted glyph its layers': what it clips to.
pub(crate) fn rings(text: &str, set: &Set, width: f64) -> Vec<Ring> {
    stretch(text, set, width, |placed, squeeze| {
        let ink = Ink::of(placed, None);
        let painted = ink.coloured.iter().flat_map(Coloured::outlines).collect::<Vec<_>>();
        squeezed(ink.rings.into_iter().chain(painted).collect(), squeeze)
    })
}
// …and as it is painted: the outlines of the glyphs that are the text's to fill, and each glyph that has colours of its own —
// how many of the outlines are before it, and its picture with what of it is in the text's colour in each of `foregrounds`.
pub(crate) fn lettering<const N: usize>(text: &str, set: &Set, width: f64, foregrounds: [Option<[u8; 3]>; N]) -> (Vec<Ring>, Vec<(usize, [Option<GlyphPicture>; N])>) {
    stretch(text, set, width, |placed, squeeze| {
        let ink = Ink::of(placed, None);
        let coloured = ink.coloured.iter().map(|glyph| (glyph.after, foregrounds.map(|color| glyph.pictured(color?, squeeze)))).collect();
        (squeezed(ink.rings, squeeze), coloured)
    })
}
fn squeezed(mut rings: Vec<Ring>, squeeze: f64) -> Vec<Ring> {
    rings.iter_mut().flatten().for_each(|p| p.0 *= squeeze);
    rings
}
// A glyph's picture: its box on the line (left, top from the baseline, width, height), and its pixels, RGBA.
pub(crate) struct GlyphPicture {
    pub(crate) at: [f64; 4],
    pub(crate) size: [u32; 2],
    pub(crate) rgba: Vec<u8>,
}
impl GlyphPicture {
    // …its shape in `rgb`, as its shadow is.
    pub(crate) fn in_colour(&self, rgb: [u8; 3]) -> GlyphPicture {
        GlyphPicture { rgba: self.rgba.chunks_exact(4).flat_map(|px| [rgb[0], rgb[1], rgb[2], px[3]]).collect(), ..*self }
    }
}

// How much wider a glyph drawn at `size` px is, all of it, in a synthesized bold: Skia's fake bold, which Chrome draws — the
// outline stroked as well as filled, by a line of 1/24 of the size at 9px and under, 1/32 at 36px and over, and between them
// in proportion.
fn bolder(size: f64) -> f64 {
    let ratio = 1.0 / 24.0 + (1.0 / 32.0 - 1.0 / 24.0) * ((size - 9.0) / (36.0 - 9.0)).clamp(0.0, 1.0);
    size * ratio
}

// What measureText and fillText are told of a line.
pub(crate) struct Line {
    pub(crate) advance: f64,
    // The ink box of one not drawn: left (px from the pen's start), right, ascent and descent (px above / below the baseline).
    pub(crate) ink: [f64; 4],
    // The face's ascent and descent, px; and the em square's, split at the baseline as its typographic ascender and
    // descender split them (OS/2, else hhea).
    pub(crate) ascent: f64,
    pub(crate) descent: f64,
    pub(crate) em: (f64, f64),
    // The `BASE` table's hanging and ideographic baselines, px above the alphabetic one — None without one.
    pub(crate) baselines: Option<(f64, f64)>,
    // Where it was drawn (`Placement`), what of its ink reaches the canvas — none where nothing does — each over the last.
    pub(crate) masks: Vec<Mask>,
}

// A drawn line's coverage on the canvas: its left and top in device pixels, its size, and a byte of coverage a pixel —
// condensed already where `maxWidth` squeezes the line.
pub(crate) struct Mask {
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) bytes: Vec<u8>,
    // …and the glyphs that have colours of their own, as large: None where no glyph has.
    pub(crate) painting: Option<Painting>,
}
// The glyphs of a line that have colours of their own: their pixels, RGBA, over the line's ink, and a byte a pixel of how
// much of that ink is over them, of the glyphs that come after.
pub(crate) struct Painting {
    pub(crate) rgba: Vec<u8>,
    pub(crate) over: Vec<u8>,
}

// Where a line is drawn (HTML §4.12.5.1.4, the text preparation algorithm's anchor point), in device pixels: its anchor
// (fillText's x, y through the CTM), the CTM's linear part where the line is not upright (`turn`: canvas_text.rs), the
// fraction of its advance `textAlign` puts left of that (0, ½ or 1), its `textBaseline`, the width `maxWidth` condenses it
// to (0: none), and the window of device pixels that can reach the canvas (left, top, right, bottom) — the canvas's own,
// and where the shadow's offset brings the rest from — which a shadow's blur (`shadow_blur`, its `shadowBlur`; 0 for none)
// widens by its reach. The colour of the text, which a glyph of several can be in part; the pen it is stroked with, in the
// line's px, None for a line filled; and whether what is under a glyph shows through it, another glyph of the line too.
pub(crate) struct Placement {
    pub(crate) anchor: (f64, f64),
    pub(crate) turn: Option<[f64; 4]>,
    pub(crate) align: f64,
    pub(crate) baseline: Baseline,
    pub(crate) max_width: f64,
    pub(crate) window: [f64; 4],
    pub(crate) shadow_blur: f64,
    pub(crate) foreground: [u8; 3],
    pub(crate) stroke: Option<Pen>,
    pub(crate) translucent: bool,
}

// `textBaseline`, in the IDL enumeration's order.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Baseline {
    Top,
    Hanging,
    Middle,
    Alphabetic,
    Ideographic,
    Bottom,
}

impl Baseline {
    pub(crate) fn from_index(i: i32) -> Baseline {
        [Baseline::Top, Baseline::Hanging, Baseline::Middle, Baseline::Alphabetic, Baseline::Ideographic, Baseline::Bottom]
            .get(i as usize)
            .copied()
            .unwrap_or(Baseline::Alphabetic)
    }
}

// `text` set as `set` says: shaped, measured, and — where it is `place`d — drawn.
pub(crate) fn line(text: &str, set: &Set, place: Option<&Placement>) -> Option<Line> {
    let &Set { handle, size, .. } = set;
    // (…a NUL takes up no space, as Chrome sets it)
    let text = text.replace('\0', "");
    let (name, face_scale, vertical) = crate::font::with_font(handle, |fm| fm.source())?;
    let primary = face(&name)?;
    let (mut placed, advance) = shape(&text, set);
    // (…the face's vertical metrics carry its `size-adjust` already; its em square and baselines are at the size it
    // draws at)
    let (asc, desc) = vertical.map_or((0.8 * face_scale, 0.2 * face_scale), |v| (v.asc, v.desc));
    let face_size = size * face_scale;
    let em = em_split(&primary).map_or((face_size, 0.0), |r| ((face_size * r.above).round(), (face_size * (1.0 - r.above)).round()));
    let mut line = Line {
        advance,
        ink: [0.0; 4],
        // (…`+ 0.0`: a descent that rounds to zero is 0, not -0)
        ascent: (asc * size).round() + 0.0,
        descent: (desc * size).round() + 0.0,
        em,
        baselines: base_baselines(&primary, face_size),
        masks: Vec::new(),
    };
    // Each glyph drawn at the nearest quarter of a pixel, as Chrome and Firefox draw it: a text a hundredth of one from another
    // is drawn the same.
    if let Some(place) = place.filter(|place| place.turn.is_none()) {
        let (squeeze, (x, _)) = line.pen(place);
        let origin = place.anchor.0 + x;
        if squeeze == 1.0 {
            placed.iter_mut().for_each(|g| g.x = ((origin + g.x) * 4.0).round() / 4.0 - origin);
        }
    }
    let inks = match place {
        Some(place) if place.translucent => Ink::apart(&placed, place.stroke.as_ref()),
        _ => vec![Ink::of(&placed, place.and_then(|place| place.stroke.as_ref()))],
    };
    let reach = |ink: &Ink| {
        let none = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        ink.shapes().flatten().fold(none, |[l, t, r, b], &(x, y)| [l.min(x), t.min(y), r.max(x), b.max(y)])
    };
    match place {
        None => {
            // (…its ascent and descent to the nearest pixel, a zero with no sign: Chrome's come off hinted outlines, which
            // these are not)
            let [_, top, _, bottom] = reach(&inks[0]);
            line.ink = inks[0].edges.map_or([0.0; 4], |(l, r)| [l, r, (-top).round() + 0.0, bottom.round() + 0.0]);
        }
        Some(place) => {
            for ink in &inks {
                let reach = reach(ink);
                if reach[0].is_finite() {
                    line.masks.extend(match place.turn {
                        None => line.draw(place, reach, ink),
                        Some(turn) => line.draw_turned(place, turn, ink),
                    });
                }
            }
        }
    }
    Some(line)
}

impl Placement {
    // The window, a shadow's blur widening it.
    fn shown(&self) -> [f64; 4] {
        let [l, t, r, b] = self.window;
        let reach = crate::canvas::blur_reach(crate::canvas::blur_box(self.shadow_blur), (r - l).max(0.0) as usize, (b - t).max(0.0) as usize) as f64;
        [l - reach, t - reach, r + reach, b + reach]
    }
}

impl Line {
    // How much `maxWidth` condenses the line — horizontally, never wrapped — and where its pen starts from the anchor
    // `place` puts it at: alignment goes by its advance as condensed.
    fn pen(&self, place: &Placement) -> (f64, (f64, f64)) {
        let squeeze = if place.max_width > 0.0 && self.advance > place.max_width { place.max_width / self.advance } else { 1.0 };
        let above = match place.baseline {
            Baseline::Top => self.em.0,
            Baseline::Hanging => self.baselines.map_or(self.ascent * 0.8, |(hang, _)| hang),
            Baseline::Middle => (self.em.0 - self.em.1) / 2.0,
            Baseline::Alphabetic => 0.0,
            Baseline::Ideographic if self.baselines.is_some() => self.baselines.map_or(0.0, |(_, ideo)| ideo),
            Baseline::Ideographic | Baseline::Bottom => -self.em.1,
        };
        (squeeze, (-self.advance * squeeze * place.align, above))
    }
    // The coverage of the line's ink turned, slanted, stretched or mirrored about its anchor by `turn` — of what lies in the
    // window alone, as `draw`'s. None for one flattened onto a line, or out of the window.
    fn draw_turned(&self, place: &Placement, [a, b, c, d]: [f64; 4], ink: &Ink) -> Option<Mask> {
        if a * d - b * c == 0.0 {
            return None;
        }
        let (squeeze, (x0, y0)) = self.pen(place);
        let map = |&(x, y): &(f64, f64)| {
            let (x, y) = (x * squeeze + x0, y + y0);
            (a * x + c * y + place.anchor.0, b * x + d * y + place.anchor.1)
        };
        let [wl, wt, wr, wb] = place.shown();
        let (mut l, mut t, mut r, mut b1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (x, y) in ink.shapes().flatten().map(map) {
            (l, t, r, b1) = (l.min(x), t.min(y), r.max(x), b1.max(y));
        }
        let (left, top, right, bottom) = (l.max(wl).floor(), t.max(wt).floor(), r.min(wr).ceil(), b1.min(wb).ceil());
        if !(right > left && bottom > top) {
            return None;
        }
        let (width, height) = ((right - left) as usize, (bottom - top) as usize);
        let rings: Vec<Ring> = ink.rings.iter().map(|ring| ring.iter().map(map).collect()).collect();
        let mut bytes = vec![0u8; width * height];
        let _ = crate::canvas::cover_rings(&rings, false, width, height, (-left, -top), &mut |x, y, c| bytes[y * width + x] = (c * 255.0).round() as u8);
        let (dx, dy) = map(&(0.0, 0.0));
        let painting = ink.painting(place.foreground, [a * squeeze, b * squeeze, c, d, dx - left, dy - top], width, height);
        Some(Mask { x: left as i64, y: top as i64, width, height, bytes, painting })
    }
    // The coverage of the line's `ink`, inside `bounds` (left, top, right, bottom: px from the pen's start and the
    // baseline) — placed where `place` puts it, of which only what lies in its window is rasterized: a
    // line at 30000px, or far off the canvas, costs the pixels it shows.
    fn draw(&self, place: &Placement, bounds: [f64; 4], ink: &Ink) -> Option<Mask> {
        let [l, t, r, b] = bounds;
        let (squeeze, (x, y)) = self.pen(place);
        let origin = (place.anchor.0 + x, place.anchor.1 + y);
        // (…the ink in whole pixels, its left edge squeezed with the line, then what of it falls in the window: output
        // columns and rows, and the source columns those sample — the glyphs at the fraction of a pixel across the pen puts
        // them, as Chrome's canvas does (`fillText('l', 10.25, …)` is not the one at 10), so a line drawn in pieces — a
        // bidi line's level runs — rasterizes as the one drawn whole; a condensed line, sampled column by column, at the
        // nearest whole pixel)
        let (x0, y0) = (l.floor(), t.floor());
        let (w, h) = ((r.ceil() - x0 + 1.0).max(1.0) as usize, (b.ceil() - y0).max(1.0) as usize);
        let out_w = if squeeze == 1.0 { w } else { ((w as f64 * squeeze).round() as usize).max(1) };
        let ink_left = origin.0 + x0 * squeeze;
        let (ink_x, ink_y) = (if squeeze == 1.0 { ink_left.floor() } else { ink_left.round() }, (origin.1 + y0).round());
        let frac = if squeeze == 1.0 { ink_left - ink_x } else { 0.0 };
        let span = |lo: f64, hi: f64, at: f64, n: usize| ((lo.floor() - at).clamp(0.0, n as f64) as usize, (hi.ceil() - at).clamp(0.0, n as f64) as usize);
        let [wl, wt, wr, wb] = place.shown();
        let ((j0, j1), (i0, i1)) = (span(wl, wr, ink_x, out_w), span(wt, wb, ink_y, h));
        if j0 >= j1 || i0 >= i1 {
            return None;
        }
        let source = |j: usize| if squeeze == 1.0 { j } else { ((j as f64 / squeeze).floor() as usize).min(w - 1) };
        let (s0, s1) = (source(j0), source(j1 - 1) + 1);
        let (sw, rows) = (s1 - s0, i1 - i0);
        let (left, top) = (x0 + s0 as f64, y0 + i0 as f64);
        let mut bytes = vec![0u8; sw * rows];
        let _ = crate::canvas::cover_rings(&ink.rings, false, sw, rows, (frac - left, -top), &mut |x, y, c| bytes[y * sw + x] = (c * 255.0).round() as u8);
        let mut painting = ink.painting(place.foreground, [1.0, 0.0, 0.0, 1.0, frac - left, -top], sw, rows);
        // (…condensed: each output column samples the source column it falls in, so a device pixel composites once)
        if squeeze != 1.0 {
            let sampled = || (0..rows).flat_map(|y| (j0..j1).map(move |j| (y, j))).map(|(y, j)| y * sw + source(j) - s0);
            bytes = sampled().map(|at| bytes[at]).collect();
            painting = painting.map(|p| Painting {
                rgba: sampled().flat_map(|at| p.rgba[at * 4..at * 4 + 4].to_owned()).collect(),
                over: sampled().map(|at| p.over[at]).collect(),
            });
        }
        Some(Mask { x: ink_x as i64 + j0 as i64, y: ink_y as i64 + i0 as i64, width: j1 - j0, height: rows, bytes, painting })
    }
}

// …of the primary face of `handle`, and the size its em box is drawn at to the font's.
pub(crate) fn em_box(handle: i32) -> Option<(EmSplit, f64)> {
    let (name, scale, _) = crate::font::with_font(handle, |fm| fm.source())?;
    Some((em_split(&*face(&name)?).unwrap_or(EmSplit { above: 1.0, whole: true }), scale))
}
// Whether the primary face of `handle` has a glyph of `c`.
pub(crate) fn maps(handle: i32, c: char) -> bool {
    crate::font::with_font(handle, |fm| fm.source().0).and_then(|name| face(&name)).is_some_and(|face| face.maps(c))
}

// The fraction of the em square above the baseline — the face's typographic ascender over its ascender and descender (OS/2, else
// hhea) — and whether those two are the em square as they are.
#[derive(Clone, Copy)]
pub(crate) struct EmSplit {
    pub(crate) above: f64,
    pub(crate) whole: bool,
}
// …None where they span nothing.
fn em_split(face: &Face) -> Option<EmSplit> {
    use skrifa::raw::TableProvider;
    let font = face.font();
    let (asc, desc) = match font.os2() {
        Ok(os2) => (os2.s_typo_ascender(), os2.s_typo_descender()),
        Err(_) => font.hhea().ok().map(|h| (h.ascender().to_i16(), h.descender().to_i16()))?,
    };
    let at = |units: i16, tag: &[u8; 4]| f64::from(units) + crate::font::metric_delta(&font, face.at(), tag);
    let (asc, desc) = (at(asc, b"hasc"), at(desc, b"hdsc"));
    (asc - desc > 0.0).then(|| EmSplit { above: asc / (asc - desc), whole: asc - desc == face.upem() })
}

// The hanging and ideographic baselines a face's `BASE` table gives (its horizontal axis, the DFLT or latn script, else
// its first), px above the alphabetic one at `size` — None where it has no table, or no coordinates.
fn base_baselines(face: &Face, size: f64) -> Option<(f64, f64)> {
    let (font, upem) = (face.font(), face.upem());
    let base = font.table_data(skrifa::raw::types::Tag::new(b"BASE"))?;
    let b = base.as_bytes();
    let u16_at = |at: usize| Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize);
    let i16_at = |at: usize| Some(i16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?));
    let horiz = match u16_at(4)? {
        0 => return None,
        o => o,
    };
    let (tags, scripts) = (horiz + u16_at(horiz)?, horiz + u16_at(horiz + 2)?);
    let (ntags, nscripts) = (u16_at(tags)?, u16_at(scripts)?);
    let tag = |i: usize| b.get(tags + 2 + i * 4..tags + 6 + i * 4);
    let record = |i: usize| Some((b.get(scripts + 2 + i * 6..scripts + 6 + i * 6)?, scripts + u16_at(scripts + 6 + i * 6)?));
    let script = (0..nscripts).filter_map(record).find(|(t, _)| *t == b"DFLT" || *t == b"latn").or_else(|| record(0))?.1;
    let values = match u16_at(script)? {
        0 => return None,
        o => script + o,
    };
    let ncoords = u16_at(values + 2)?;
    let mut coords: HashMap<&[u8], i16> = HashMap::new();
    for i in 0..ntags.min(ncoords) {
        let coord = values + u16_at(values + 4 + i * 2)?;
        if (1..=3).contains(&u16_at(coord)?) {
            coords.insert(tag(i)?, i16_at(coord + 2)?);
        }
    }
    if coords.is_empty() {
        return None;
    }
    let romn = f64::from(coords.get(&b"romn"[..]).copied().unwrap_or(0));
    let at = |t: &[u8]| (coords.get(t).map_or(romn, |&v| f64::from(v)) - romn) * size / upem;
    Some((at(b"hang"), at(b"ideo")))
}
