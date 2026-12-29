// Native text metrics via fontations (skrifa / read-fonts) — the pure-Rust font stack Chrome and Servo
// use. A font file is parsed ONCE into a small advance table (printable-ASCII em-fractions + their mean), every other
// character's advance read as text first asks for it (`Advances`), and inline layout (mod layout) measures a run's width
// IN-PROCESS — no per-run V8 crossing (the granularity that made a per-call __dom.measureRun op a wash; see
// perf_dead_ends).
//
// `measure_run` is the ONE measure of a run: each character by its own glyph's advance (`unit_of`) — NBSP as a space, the
// zero-width classes none, the characters one glyph draws once — and letter/word spacing: what the walk sizes a control's
// label by, the lines break by, and the painter places a character at a time by (`pen_steps`). Every character is
// decidable, the combining marks (`\p{M}`) through `unicode.rs`. Line HEIGHT is not computed here: the walk takes it from the
// style engine and the face's vertical metrics (`walk::Face`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use memmap2::Mmap;
use skrifa::instance::{Location, LocationRef, NormalizedCoord, Size};
use skrifa::metrics::GlyphMetrics;
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider, Tag};

use crate::colour_glyph::Palette;

// The part of a content box `h` tall — a face's rounded ascent and descent — above its CENTRAL baseline (CSS Inline 3 §3.2,
// halfway between its over and under edges), the odd pixel above it as Blink's `FontMetrics` splits it.
pub(crate) fn central_ascent(h: f64) -> f64 {
    h - (h / 2.0).floor()
}
// The leading over the content box of a line `lh` tall, in whole px as Chrome and Firefox place it. (A line height is the
// product of two f32s: 13.333333px at 1.2 comes out just under 16, and is 16.)
pub(crate) fn half_leading(lh: f64, content_h: f64) -> f64 {
    ((lh - content_h) / 2.0 + 1e-3).floor()
}

// One font's measured advances: printable ASCII (32..=126) as em-fractions (advance units / units-per-em), indexed
// by byte; None where the font maps no glyph or a non-positive advance. `avg` is the mean of the present ASCII
// advances.
#[derive(Clone)]
pub(crate) struct FontMetrics {
    ascii: Arc<[Option<f64>; 128]>,
    avg: f64,
    // …and every other character's (`advance`), found as text asks for it.
    advances: ByChar<f64>,
    // The face each character is set in (`glyph_face`) — in its own presentation, the emoji one and the text one — where
    // that is not this face itself: a split's member, a face it falls back to. As its vertical metrics: an index into
    // `glyph_metrics` plus one, 0 for a character this face sets — found as a line box asks for it.
    glyph_faces: [ByChar<u8>; 3],
    glyph_metrics: RefCell<Vec<VerticalMetrics>>,
    // The ASCII characters it sets itself, by bit — a glyph of its own, or a control — and, of a split, that no member
    // before its own takes (`member_for`): a run of those alone is set in it whole.
    ascii_own: u128,
    // A SPLIT (font_resolve.rs `stack_handle`): the faces a run's characters pick from, in order — the `@font-face`s of
    // the families of its `font-family` list, each scoped by its `unicode-range`, and the installed face of each family
    // of none — the first that covers a character and sets it measures it, and one none sets is this face's own
    // (`member_for`). None for a single face. Which of them is this face's own, and the member each character picks
    // (`chosen`, an index into them plus one, 0 for this face's own — `PASSED_WANTED` on it where it passed a face no
    // character had asked for yet).
    split: Option<Vec<StackMember>>,
    own_member: Option<usize>,
    chosen: ByChar<u16>,
    // …and, of a split, each character's advance in the member it picks, where neither it nor what is around it is part of
    // an emoji sequence (`measured`).
    split_units: ByChar<f64>,
    // The `size-adjust` its advances are scaled by (`register_scaled`), which a painter draws its glyphs at too — 1 for
    // a face as its file has it.
    scale: f64,
    // Its ascent, descent and line gap in ems (`hhea`'s, or OS/2's typographic ones where it asks for those) — None where
    // it has no positive ascent — and its x-height (OS/2's
    // `sxHeight`, 0 where the table is older than version 2): what a line and an `ex` are laid out by. Scaled with the
    // advances.
    vertical: Option<VerticalMetrics>,
    x_height: f64,
    // …its cap height (OS/2's `sCapHeight`), None where it gives none, and the advance of its `水` (U+6C34, CSS Values'
    // "ideographic advance measure"), None where it maps none: what a `cap` and an `ic` are.
    cap_height: Option<f64>,
    ideographic: Option<f64>,
    // …and its average character width (OS/2's `xAvgCharWidth`) and maximum one (the width of `head`'s box around every
    // glyph), in ems: what a text control is as wide as so many of.
    char_widths: [f64; 2],
    // Whether it maps any ASCII letter: a face with none (a colour emoji font maps the digits, `#` and `*` for its
    // keycaps, and no letter) sets no text, which falls back to the next family.
    letters: bool,
    // The face it was read from (`face_name`), which a canvas's text is shaped and drawn in too (text.rs).
    path: Arc<str>,
    // The capitals it sets (`register_caps`).
    caps: Caps,
    // The weight and the slant the face has (its OS/2's, or as an `@font-face` describes it: `register_described`), and
    // the bold and slant it draws for want of them (`register_synthesis`).
    weight: f64,
    slanted: bool,
    synthesis: Synthesis,
    // …and what the style asks for of those, which a face it falls back to is drawn by (text.rs `runs`).
    wanted: Synthesis,
    // Whether its file is a variable font's, and what the text's own style sets of one an `@font-face` gives
    // (`register_varying`) — none of an installed one, which is set at the named instance fontconfig answers with.
    variable: bool,
    varying: Option<Arc<Varying>>,
    // The `font-size-adjust` its text is set under (`register_varied`), which `scale` has already: what the faces it falls
    // back to are each scaled by.
    adjust: Option<Adjust>,
    // Whether its file has palettes of colours (`CPAL`); the family it is of where it has (`register_family`), in lower case, and the
    // palette its glyphs are painted in, None for its first (`register_palette`).
    colours: bool,
    family: Option<Arc<str>>,
    palette: Option<Arc<Palette>>,
    // Of a face whose characters stand upright in a vertical line, its advances how far down it they go (`register_upright`): the
    // face it is of, whose are across it.
    across: Option<i32>,
    // When it was last asked for, counted in tables made (`TABLES_MADE`).
    asked: std::cell::Cell<u64>,
}

// A variable font of an `@font-face` as its rule and a weight, a width and a slant set it (CSS Fonts 4 §7.2, the steps
// before `font-optical-sizing`): the value of each axis they set, the later of an axis's its own — and whether its `opsz`
// is the size of the text it sets (it has the axis, and the rule sets none: Chrome and Firefox keep a value of the rule's
// `font-variation-settings`, where §7.2 has optical sizing override it); and the rule's metric overrides, which hold at
// every instance.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Varying {
    pub(crate) axes: Vec<Axis>,
    pub(crate) optical: bool,
    pub(crate) overrides: [Option<f64>; 3],
}
// An axis's tag, and the value it is set to.
pub(crate) type Axis = (Tag, f32);
pub(crate) const WEIGHT: Tag = Tag::new(b"wght");
pub(crate) const WIDTH: Tag = Tag::new(b"wdth");
pub(crate) const SLANT: Tag = Tag::new(b"slnt");
pub(crate) const ITALIC: Tag = Tag::new(b"ital");
pub(crate) const OPTICAL_SIZE: Tag = Tag::new(b"opsz");

// `font-size-adjust` (CSS Fonts 5 §2.1): the figure of a face, per em, that is to come to `value` of the font size, whatever
// face the text is set in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Adjust {
    pub(crate) of: Figure,
    pub(crate) value: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Figure {
    XHeight,
    CapHeight,
    Zero,
    Ideographic,
}
impl Adjust {
    // A computed style's, None for `none`. (…`ic-height` by the advance along a line, as `ic-width`: no face here is read for
    // its vertical advances, which are an em)
    pub(crate) fn of(font: &style::properties::style_structs::Font) -> Option<Adjust> {
        use style::values::generics::font::GenericFontSizeAdjust as FontSizeAdjust;
        // The most px a figure is brought to, as browsers bound a font size (Chrome's 10000; Firefox's 2000).
        const LARGEST: f64 = 10_000.0;
        let (of, value) = match font.font_size_adjust {
            FontSizeAdjust::None => return None,
            FontSizeAdjust::ExHeight(value) => (Figure::XHeight, value),
            FontSizeAdjust::CapHeight(value) => (Figure::CapHeight, value),
            FontSizeAdjust::ChWidth(value) => (Figure::Zero, value),
            FontSizeAdjust::IcWidth(value) | FontSizeAdjust::IcHeight(value) => (Figure::Ideographic, value),
        };
        let size = f64::from(font.font_size.computed_size().px()).max(1.0);
        Some(Adjust { of, value: f64::from(value.0).min(LARGEST / size) })
    }
    // What a face of these figures is scaled by for it: a figure it does not give taken for what the unit of it is then (CSS
    // Values 4 §6.1.1), as Chrome and Firefox take it, where the text leaves such a face as it is.
    pub(crate) fn scale(self, figures: &Figures) -> f64 {
        let own = match self.of {
            Figure::XHeight => figures.x_height,
            Figure::CapHeight => figures.cap_height,
            Figure::Zero => figures.zero,
            Figure::Ideographic => figures.ideographic,
        };
        let scale = self.value / own.filter(|&own| own > 0.0).unwrap_or(if self.of == Figure::Ideographic { 1.0 } else { 0.5 });
        if scale.is_finite() { scale } else { 1.0 }
    }
}
// The figures of a face the units `ex`, `cap`, `ch` and `ic` are of, in ems: None for one it does not give.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Figures {
    pub(crate) x_height: Option<f64>,
    pub(crate) cap_height: Option<f64>,
    pub(crate) zero: Option<f64>,
    pub(crate) ideographic: Option<f64>,
}
impl Figures {
    // …those of `font` at `location`: a height its tables do not give the one its `x` or `H` is drawn at.
    pub(crate) fn of(font: &FontRef, location: LocationRef) -> Figures {
        use skrifa::raw::TableProvider;
        let upem = f64::from(font.metrics(Size::unscaled(), LocationRef::default()).units_per_em);
        let os2 = font.os2().ok().filter(|os2| os2.version() >= 2);
        let glyphs = font.glyph_metrics(Size::unscaled(), location);
        let height = |units: Option<i16>, tag, letter: char| {
            let given = units.filter(|&units| units > 0).map(|units| f64::from(units) + metric_delta(font, location, tag));
            let drawn = || font.charmap().map(letter).and_then(|glyph| glyphs.bounds(glyph)).map(|bounds| f64::from(bounds.y_max));
            given.or_else(drawn).filter(|&height| height > 0.0).map(|height| height / upem)
        };
        let advance = |c: char| font.charmap().map(c).and_then(|glyph| glyphs.advance_width(glyph)).filter(|&advance| advance > 0.0).map(|advance| f64::from(advance) / upem);
        Figures {
            x_height: height(os2.as_ref().and_then(|os2| os2.sx_height()), b"xhgt", 'x'),
            cap_height: height(os2.as_ref().and_then(|os2| os2.s_cap_height()), b"cpht", 'H'),
            zero: advance('0'),
            ideographic: advance('\u{6C34}'),
        }
    }
}

// The weight of the face `name` that `font` is — its weight class — and whether it is slanted: whether its OS/2 or `head` calls
// it italic or oblique (fsSelection's bits 0 and 9, macStyle's bit 1); a named instance's its own coordinates.
pub(crate) fn weight_and_slant(font: &FontRef, name: &str) -> (f64, bool) {
    use skrifa::raw::TableProvider;
    let instance = named_instance(font, name);
    let coordinate = |axis: Tag| instance.iter().find(|&&(tag, _)| tag == axis).map(|&(_, value)| f64::from(value));
    let weight = coordinate(WEIGHT).or_else(|| font.os2().ok().map(|os2| f64::from(os2.us_weight_class()))).unwrap_or(400.0);
    let slanted = [SLANT, ITALIC].into_iter().filter_map(coordinate).any(|value| value != 0.0);
    (weight, slanted || font.os2().ok().is_some_and(|os2| os2.fs_selection().bits() & 0x201 != 0) || font.head().ok().is_some_and(|head| head.mac_style().bits() & 0x2 != 0))
}

// A bold and a slant a face draws without having them (CSS Fonts 4 §5.2, `font-synthesis`): its outlines emboldened, and
// sheared by `skew` — the tangent of the oblique angle, positive leaning right.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Synthesis {
    pub(crate) bold: bool,
    pub(crate) skew: f64,
}
impl Synthesis {
    // What a computed style asks a face to synthesize, where it lacks it: a bold at a `font-weight` of 600 or more, and
    // the slant of its `font-style` — an `italic` sloped by the 14° of `oblique`, as Chrome and Firefox slope one — each
    // as `font-synthesis-weight` / `-style` allow it.
    pub(crate) fn wanted(font: &style::properties::style_structs::Font) -> Synthesis {
        use crate::font_faces::Slant;
        use style::values::computed::font::{FontSynthesis, FontSynthesisStyle};
        let slant = Slant::of(font.font_style);
        let slants = match font.font_synthesis_style {
            FontSynthesisStyle::Auto => true,
            FontSynthesisStyle::None => false,
            FontSynthesisStyle::ObliqueOnly => slant != Slant::Italic,
        };
        Synthesis {
            bold: font.font_weight.value() >= 600.0 && font.font_synthesis_weight == FontSynthesis::Auto,
            skew: if slants { slant.degrees().to_radians().tan() } else { 0.0 },
        }
    }
    // …what of it a face of that weight, slanted or not, has to draw.
    pub(crate) fn of(self, weight: f64, slanted: bool) -> Synthesis {
        Synthesis { bold: self.bold && weight < 600.0, skew: if slanted { 0.0 } else { self.skew } }
    }
}

// `font-variant-caps` (CSS Fonts 4 §6.6), in its grammar's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Caps {
    #[default]
    Normal,
    SmallCaps,
    AllSmallCaps,
    PetiteCaps,
    AllPetiteCaps,
    Unicase,
    TitlingCaps,
}
impl Caps {
    // In the grammar's order, a canvas's `fontVariantCaps` indexes it by (canvas_state.rs `VARIANT_CAPS`).
    pub(crate) const ALL: [Caps; 7] = [Caps::Normal, Caps::SmallCaps, Caps::AllSmallCaps, Caps::PetiteCaps, Caps::AllPetiteCaps, Caps::Unicase, Caps::TitlingCaps];
    // A computed style's.
    pub(crate) fn of(font: &style::properties::style_structs::Font) -> Caps {
        use style::computed_values::font_variant_caps::T;
        match font.font_variant_caps {
            T::Normal => Caps::Normal,
            T::SmallCaps => Caps::SmallCaps,
            T::AllSmallCaps => Caps::AllSmallCaps,
            T::PetiteCaps => Caps::PetiteCaps,
            T::AllPetiteCaps => Caps::AllPetiteCaps,
            T::Unicase => Caps::Unicase,
            T::TitlingCaps => Caps::TitlingCaps,
        }
    }
}

// One face of a split: its registered handle, the ranges it covers (None: every code point), and its vertical metrics in
// ems — None where its table carries none. Or a face no character has asked for yet (`wanted`: its realm, the generation
// of that realm's face list and its place in it), whose file is not loaded until one does (CSS Fonts 4 §4.5: a face whose
// range covers none of the text is not downloaded; §4.8.1, a later family's that no character falls back to): a
// character it covers asks for it (`take_wanted`), and is measured by it where its file is there already (`handle` one —
// the host's font cache's: font_resolve.rs), else past it, by the next member that covers and sets it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StackMember {
    pub(crate) ranges: Option<Vec<(u32, u32)>>,
    pub(crate) handle: i32,
    pub(crate) vertical: Option<VerticalMetrics>,
    pub(crate) wanted: Option<Wanted>,
}
pub(crate) type Wanted = (i32, u32, usize);
// What a character's member found (`FontMetrics::chosen`) has on it where it passed a member no character had asked for yet
// — and, with every index under it, short of the one value `ByChar` keeps as not asked yet (`u16::MAX`).
const PASSED_WANTED: u16 = 0x8000;

// A face's ascent, descent and line gap, in ems.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VerticalMetrics {
    pub(crate) asc: f64,
    pub(crate) desc: f64,
    pub(crate) gap: f64,
}

// A face's vertical metrics, in ems: its OS/2 typographic ones where it asks for them — fsSelection's USE_TYPO_METRICS,
// bit 7 — as Skia reads a face for Chrome, else its hhea's — at `location` (its `MVAR`). None where it has no positive
// ascent.
pub(crate) fn vertical_metrics(font: &FontRef, location: LocationRef) -> Option<VerticalMetrics> {
    use skrifa::raw::TableProvider;
    let upem = f64::from(font.head().ok()?.units_per_em());
    let typo = font.os2().ok().filter(|os2| os2.fs_selection().bits() & 0x80 != 0).map(|os2| (os2.s_typo_ascender(), os2.s_typo_descender(), os2.s_typo_line_gap()));
    let lines = typo.or_else(|| font.hhea().ok().map(|h| (h.ascender().to_i16(), h.descender().to_i16(), h.line_gap().to_i16())))?;
    let [asc, desc, gap] = [(lines.0, b"hasc"), (lines.1, b"hdsc"), (lines.2, b"hlgp")].map(|(units, tag)| f64::from(units) + metric_delta(font, location, tag));
    (asc > 0.0 && upem > 0.0).then(|| VerticalMetrics { asc: asc / upem, desc: -desc / upem, gap: gap / upem })
}
// How far `location` moves the font-wide metric `tag` of a variable font (its `MVAR`), in font units.
pub(crate) fn metric_delta(font: &FontRef, location: LocationRef, tag: &[u8; 4]) -> f64 {
    use skrifa::raw::TableProvider;
    if location.is_default() {
        return 0.0;
    }
    font.mvar().ok().and_then(|mvar| mvar.metric_delta(Tag::new(tag), location.coords()).ok()).map_or(0.0, |delta| delta.to_f64())
}

impl VerticalMetrics {
    // …at `scale` times the size.
    pub(crate) fn scaled(self, scale: f64) -> VerticalMetrics {
        VerticalMetrics { asc: self.asc * scale, desc: self.desc * scale, gap: self.gap * scale }
    }
}

impl StackMember {
    fn covers(&self, cp: u32) -> bool {
        self.ranges.as_ref().is_none_or(|r| r.iter().any(|&(lo, hi)| (lo..=hi).contains(&cp)))
    }
}

// The code points of a UTF-16 run, a lone surrogate standing for itself (JavaScript's `codePointAt`).
pub(crate) fn code_points(text: &[u16]) -> impl Iterator<Item = u32> + '_ {
    char::decode_utf16(text.iter().copied()).map(|r| r.map_or_else(|e| e.unpaired_surrogate() as u32, |c| c as u32))
}

// What a face answers per character, by blocks of 256 code points: where in `blocks` each block's are (0 where it has none
// yet, as past its end), `Unasked::UNASKED` one not asked for.
#[derive(Default)]
struct ByChar<T>(RefCell<(Vec<u16>, Vec<[T; 256]>)>);
impl<T> Clone for ByChar<T> {
    // (…a face made of another sets its characters by its own scale and capitals)
    fn clone(&self) -> Self {
        ByChar(RefCell::new((Vec::new(), Vec::new())))
    }
}
trait Unasked: Copy {
    const UNASKED: Self;
    fn unasked(self) -> bool;
}
impl Unasked for f64 {
    const UNASKED: f64 = f64::NAN;
    fn unasked(self) -> bool {
        self.is_nan()
    }
}
impl Unasked for u16 {
    const UNASKED: u16 = u16::MAX;
    fn unasked(self) -> bool {
        self == u16::MAX
    }
}
impl Unasked for u8 {
    const UNASKED: u8 = u8::MAX;
    fn unasked(self) -> bool {
        self == u8::MAX
    }
}
impl<T: Unasked> ByChar<T> {
    fn of(&self, cp: u32, find: impl FnOnce() -> T) -> T {
        let (block, at) = ((cp >> 8) as usize, (cp & 0xFF) as usize);
        let (index, blocks) = &mut *self.0.borrow_mut();
        if index.is_empty() {
            TABLES_MADE.set(TABLES_MADE.get() + 1);
        }
        if index.len() <= block {
            index.resize(block + 1, 0);
        }
        if index[block] == 0 {
            blocks.push([T::UNASKED; 256]);
            index[block] = blocks.len() as u16;
        }
        let kept = &mut blocks[index[block] as usize - 1][at];
        if kept.unasked() {
            *kept = find();
        }
        *kept
    }
}

impl<T> ByChar<T> {
    fn is_empty(&self) -> bool {
        self.0.borrow().0.is_empty()
    }
}

impl FontMetrics {
    // Whether it keeps what it answered per character; and those answers let go of, each found again as text asks for it.
    fn keeps_tables(&self) -> bool {
        !(self.advances.is_empty() && self.glyph_faces.iter().all(ByChar::is_empty) && self.chosen.is_empty() && self.split_units.is_empty())
    }
    fn forget_tables(&mut self) {
        self.advances = ByChar::default();
        self.glyph_faces = Default::default();
        self.glyph_metrics = RefCell::default();
        self.chosen = ByChar::default();
        self.split_units = ByChar::default();
    }
    // The advance in ems of a character the ASCII table has none for, as the face sets it (text.rs `advance`): its glyph's,
    // else its fallback face's — none of a format character or a nonspacing mark, where one that encloses goes as far as its face has it:
    // `1\u{20E3}` is the digit and a colour keycap beside it (Chrome, Firefox) — and the mean for one of a face not read.
    fn advance(&self, cp: u32) -> f64 {
        self.advances.of(cp, || {
            if zero_width(cp) && !crate::unicode::is_spacing_mark(cp) && !crate::unicode::is_enclosing_mark(cp) {
                return 0.0;
            }
            self.set(cp, "").unwrap_or(self.avg)
        })
    }
    fn set(&self, cp: u32, presentation: &str) -> Option<f64> {
        let c = char::from_u32(cp)?;
        let across = crate::text::advance(&self.path, self.scale, self.adjust, self.caps, c, presentation)?;
        // (…upright in a vertical line, how far down it that goes)
        let down = self.across.filter(|_| across > 0.0).and_then(|_| crate::text::descends(&self.path, self.scale, self.adjust, self.caps, c, presentation));
        Some(down.unwrap_or(across))
    }
    // The face a character is set in, where that is not this face itself — the member of a split it selects, the face it
    // falls back to where the face that sets it does not map it (text.rs `fallback_for`), in the presentation the
    // character after it asks for — as an index into `glyph_metrics` plus one; 0 where this face sets it. Asked once per
    // character and presentation: the members of a split are this face's for good (a member loaded is a new face,
    // `register_stack`).
    fn glyph_face(&self, cp: u32, next: Option<u32>) -> u8 {
        let (presentation, kept) = crate::text::presentation_index(next);
        self.glyph_faces[kept].of(cp, || {
            let fallback = |path: &str| char::from_u32(cp).and_then(|c| crate::text::fallback_vertical(path, self.adjust, c, presentation));
            let found = match self.member_for(cp, next) {
                Some(m) => m.vertical,
                None => fallback(&self.path),
            };
            let Some(v) = found else { return 0 };
            let mut faces = self.glyph_metrics.borrow_mut();
            let at = faces.iter().position(|&f| f == v).unwrap_or_else(|| {
                faces.push(v);
                faces.len() - 1
            });
            // (…a face past the 254th answered as this face, the last index being the unasked one)
            u8::try_from(at + 1).ok().filter(|&i| i < u8::MAX).unwrap_or(0)
        })
    }
    // The advance of the `0` its text is set with, in ems — what a `ch` is — else half an em (CSS Values 4 §6.1.1).
    pub(crate) fn zero_advance(&self) -> f64 {
        self.setting('0', |fm| fm.ascii[b'0' as usize]).filter(|&a| a > 0.0).unwrap_or(0.5 * self.scale)
    }
    // What `of` finds in the face `c` is set in, a split's member or this one, without asking for one not loaded.
    fn setting<R>(&self, c: char, of: impl Fn(&FontMetrics) -> R) -> R {
        let member = probing(|| self.member_handle(u32::from(c), None));
        member.and_then(|member| with_font(member, &of)).unwrap_or_else(|| of(self))
    }
    // Its average character width at `size`, in px, no less than that rounded (Chrome's), and its maximum one, rounded and
    // no less than the average.
    pub(crate) fn char_widths(&self, size: f64) -> [f64; 2] {
        let round = crate::walk::js_round;
        let [avg, max] = self.char_widths.map(|w| f64::from((w * size) as f32));
        let avg = avg.max(round(avg));
        [avg, round(max).max(avg)]
    }
    // …its cap height in ems, None where its file gives none (what a `cap` then takes the ascent for).
    pub(crate) fn cap_height(&self) -> Option<f64> {
        self.cap_height
    }
    // …and the advance in ems of the `水` its text is set with, None where it maps none (an `ic` then 1em).
    pub(crate) fn ideographic_advance(&self) -> Option<f64> {
        self.setting('\u{6C34}', |fm| fm.ideographic)
    }
    // Whether a member of its split loads only once a character asks for it (`StackMember::wanted`): a face of ONE realm's
    // face list, which names that realm and the face's place in it.
    pub(crate) fn asks_for_its_realm(&self) -> bool {
        self.split.iter().flatten().any(|m| m.wanted.is_some())
    }
    // The face of a split that a character takes — the first member covering it that sets it (CSS Fonts 4 §5: "if no
    // matching face exists or the matched face does not contain a glyph for the character to be rendered, the next
    // family name is selected"; §4.5: a face's "effective character map is the intersection of the codepoints defined by
    // unicode-range" and its own) — in the presentation the character `next` after it asks for, or None, where it takes
    // this face's own: no split, its own member, or none that sets it. A pictograph in its emoji presentation takes the
    // first member that has a COLOUR glyph for it, else the colour emoji face fontconfig finds, as it does whatever this
    // face maps (text.rs `sets_presented`; Chrome: `⚓\u{FE0F}` in `Arial, 'Noto Sans Symbols'` is the system's emoji face's,
    // in `Arial, E` — E a colour emoji `@font-face` — E's). Found once per character (`chosen`), but every time where a face
    // no character had asked for yet covers it, which a character it covers asks for, and in an emoji presentation, which
    // few characters are in (`choose`).
    fn member_for(&self, cp: u32, next: Option<u32>) -> Option<&StackMember> {
        let split = self.split.as_ref()?;
        if cp < 0x80 && self.ascii_own >> cp & 1 == 1 {
            return None;
        }
        let presentation = crate::text::presentation(next);
        let kept = if crate::text::emoji_presented(cp, presentation) {
            self.choose(cp, presentation, true)
        } else {
            let kept = self.chosen.of(cp, || self.choose(cp, "", false));
            if kept & PASSED_WANTED != 0 { self.choose(cp, "", true) } else { kept }
        };
        split.get(usize::from(kept & !PASSED_WANTED).checked_sub(1)?)
    }
    // …as found: the member's index plus one — 0 for this face's own — `PASSED_WANTED` on it where it covers a face no
    // character had asked for yet, which it asks for where `ask` says to.
    fn choose(&self, cp: u32, presentation: &str, ask: bool) -> u16 {
        let Some(split) = &self.split else { return 0 };
        let mut passed = 0;
        for (at, m) in split.iter().enumerate() {
            if !m.covers(cp) {
                continue;
            }
            if let Some(face) = m.wanted {
                passed = PASSED_WANTED;
                if ask && !PROBING.get() {
                    WANTED.with(|w| {
                        let mut w = w.borrow_mut();
                        if !w.iter().any(|&(f, _)| f == face) {
                            w.push((face, m.handle >= 0));
                        }
                    });
                }
            }
            if m.handle >= 0 && with_font(m.handle, |fm| fm.sets(cp, presentation)).unwrap_or(false) {
                // (…its own member as this face's own)
                return passed | if Some(at) == self.own_member { 0 } else { u16::try_from(at + 1).ok().filter(|&i| i < PASSED_WANTED).unwrap_or(0) };
            }
        }
        passed
    }
    // Whether it sets `cp` itself in `presentation` (text.rs `sets_presented`).
    fn sets(&self, cp: u32, presentation: &str) -> bool {
        match cp {
            0..0x80 if presentation.is_empty() => self.ascii_own >> cp & 1 == 1 || self.ascii[cp as usize].is_some(),
            _ => char::from_u32(cp).is_some_and(|c| crate::text::sets_presented(&self.path, c, presentation)),
        }
    }
    // The ASCII characters it sets itself (`ascii_own`): those it has a glyph for and the controls, which a split's member
    // before its own does not take — nor passes a face no character has asked for yet, which only a character asks for.
    fn own_ascii(&self) -> u128 {
        let mut own = 0u128;
        for cp in 0..0x80u32 {
            let set = cp < 0x20 || cp == 0x7F || self.ascii[cp as usize].is_some();
            if set && (self.split.is_none() || self.choose(cp, "", false) == 0) {
                own |= 1 << cp;
            }
        }
        own
    }
    // The registered face a character takes in a split — its covering member's handle — or None for this face's own.
    pub(crate) fn member_handle(&self, cp: u32, next: Option<u32>) -> Option<i32> {
        self.member_for(cp, next).map(|m| m.handle)
    }
    // The member of its split each character of `text` is set in (`member_for`), None for this face's own, with the
    // character: a variation selector or an emoji modifier after a pictograph in the one the pictograph is, what it adds
    // to that one's glyph being measured there (`unit_of`).
    fn picks<'a>(&'a self, text: &'a [u16]) -> impl Iterator<Item = (u32, Option<&'a StackMember>)> + 'a {
        let mut cps = code_points(text).peekable();
        let (mut prev, mut last) = (-1i64, None);
        std::iter::from_fn(move || {
            let cp = cps.next()?;
            let pick = match () {
                _ if self.split.is_none() => None,
                _ if rides(cp, prev) => last,
                _ => self.member_for(cp, cps.peek().copied()),
            };
            (prev, last) = (i64::from(cp), pick);
            Some((cp, pick))
        })
    }
    // Whether the characters of `text` actually select more than one face of the split — a piece the painter then
    // draws a character at a time, each in its own face; one that keeps to one face is drawn whole, kerned as it is.
    pub(crate) fn splits(&self, text: &[u16]) -> bool {
        if self.split.is_none() || self.sets_whole(text) {
            return false;
        }
        let mut faces = self.picks(text).map(|(_, m)| m.map(|m| m.handle));
        faces.next().is_some_and(|first| faces.any(|f| f != first))
    }
    // The line box the glyphs of a run of `text` need (CSS Inline 3 §5.3: "When its computed line-height is normal, the
    // layout bounds of an inline box encloses all its glyphs, going from the highest A to the deepest D"), as the ascent
    // and descent around its baseline: the deepest of each among the faces its characters are set in that the face's own
    // line does not already hold — the members of a split they select (its own among them), and the faces a character no
    // face of it maps falls back to — every one laid out as a face of its own would be, its box centred in its own box and
    // line gap. A keycap's enclosing mark after the character it encloses is that one's (Chrome: `1\u{20E3}` raises nothing
    // in Arial, where the mark alone is the colour emoji face's), as a variation selector or an emoji modifier after a
    // pictograph is that one's (`rides`) and the joiners of a sequence draw no glyph of their own (text.rs `fallback_for`); a
    // combining mark is asked for itself, which a face that lacks it falls back for (Chrome raises `-\u{093E}` to Noto Sans
    // Devanagari). None where the face sets every character itself. On a line whose baseline is `central` the ascent and
    // descent are around the middle of each face's box (`central_ascent`).
    pub(crate) fn run_vmax(&self, text: &[u16], size: f64, central: bool) -> Option<(f64, f64)> {
        if self.sets_whole(text) {
            return None;
        }
        let round = crate::walk::js_round;
        let mut most: Option<(f64, f64)> = None;
        let mut cps = code_points(text).peekable();
        let (mut first, mut last, mut prev) = (true, 0, -1i64);
        while let Some(cp) = cps.next() {
            let keycap = cp == 0x20E3 && !std::mem::replace(&mut first, false);
            first = false;
            let riding = rides(cp, std::mem::replace(&mut prev, i64::from(cp)));
            if (cp < 0x80 && self.ascii_own >> cp & 1 == 1) || keycap || riding {
                continue;
            }
            // (…each face once in a row: a run of one face's characters is one face's box)
            let at = self.glyph_face(cp, cps.peek().copied());
            if at == 0 || at == std::mem::replace(&mut last, at) {
                continue;
            }
            let v = self.glyph_metrics.borrow()[at as usize - 1];
            let bx = round(v.asc * size) + round(v.desc * size);
            let lh = bx + round(v.gap * size);
            let asc = half_leading(lh, bx) + if central { central_ascent(bx) } else { round(v.asc * size) };
            let (a, d) = most.unwrap_or((0.0, 0.0));
            most = Some((a.max(asc), d.max(lh - asc)));
        }
        most
    }
    // Build from font file bytes (SFNT: TTF/OTF; a WOFF / WOFF2 one is unwrapped first, `sfnt`). None when the file can't
    // be parsed, has no units-per-em, or maps no printable ASCII with a positive advance.
    fn from_bytes(bytes: &[u8], name: &str) -> Option<FontMetrics> {
        let (font, location) = font_in(bytes, name)?;
        let location = LocationRef::from(&location);
        let upem = font.metrics(Size::unscaled(), LocationRef::default()).units_per_em as f64;
        if upem <= 0.0 {
            return None;
        }
        let charmap = font.charmap();
        let gm: GlyphMetrics = font.glyph_metrics(Size::unscaled(), location);
        let mut ascii = [None; 128];
        let mut total = 0.0;
        let mut count = 0u32;
        for cp in 32u32..=126 {
            let ch = char::from_u32(cp).unwrap();
            let Some(gid) = charmap.map(ch) else { continue };
            let Some(adv) = gm.advance_width(gid) else { continue };
            let units = adv as f64;
            if units <= 0.0 {
                continue;
            }
            let px = units / upem;
            ascii[cp as usize] = Some(px);
            total += px;
            count += 1;
        }
        if count == 0 {
            return None;
        }
        use skrifa::raw::TableProvider;
        let vertical = vertical_metrics(&font, location);
        let Figures { x_height, cap_height, ideographic, .. } = Figures::of(&font, location);
        let letters = (b'A'..=b'Z').chain(b'a'..=b'z').any(|c| ascii[c as usize].is_some());
        let (weight, slanted) = weight_and_slant(&font, name);
        let avg = total / count as f64;
        let char_widths = [
            font.os2().ok().map(|os2| f64::from(os2.x_avg_char_width()) / upem).filter(|&w| w > 0.0).unwrap_or(avg),
            font.head().ok().map_or(0.0, |head| (f64::from(head.x_max()) - f64::from(head.x_min())) / upem)
        ];
        Some(FontMetrics {
            ascii: Arc::new(ascii),
            avg,
            advances: ByChar::default(),
            glyph_faces: Default::default(),
            glyph_metrics: RefCell::default(),
            ascii_own: 0,
            split: None,
            own_member: None,
            chosen: ByChar::default(),
            split_units: ByChar::default(),
            scale: 1.0,
            vertical,
            x_height: x_height.unwrap_or(0.0),
            cap_height,
            ideographic,
            char_widths,
            letters,
            path: name.into(),
            caps: Caps::Normal,
            weight,
            slanted,
            synthesis: Synthesis::default(),
            wanted: Synthesis::default(),
            variable: font.fvar().is_ok(),
            varying: None,
            adjust: None,
            colours: font.cpal().is_ok(),
            across: None,
            family: font.cpal().ok().and_then(|_| own_family(&font)),
            palette: None,
            asked: Default::default(),
        })
    }

    // The metrics a face's lines, its spaces and an `ex` of it are laid out by, per em: its vertical metrics — an
    // `@font-face`'s `ascent-override` / `descent-override` / `line-gap-override` (`overrides`, of the unadjusted face)
    // in its file's place, scaled by its `size-adjust` as the file's are — the advance of a space (its mean where it has
    // none) and its x-height. None where it sets no text (`letters`) or has no ascent and descent to lay a line by.
    pub(crate) fn face(&self, overrides: [Option<f64>; 3]) -> Option<(VerticalMetrics, f64, f64)> {
        if !self.letters {
            return None;
        }
        Some((self.vertical(overrides)?, self.ascii[b' ' as usize].unwrap_or(self.avg), self.x_height))
    }
    // …its vertical metrics alone, which a face that sets no letters has too: what a split's member raises
    // the line its characters land on by (`run_vmax`), whether or not it could be a first available font.
    pub(crate) fn vertical(&self, [asc, desc, gap]: [Option<f64>; 3]) -> Option<VerticalMetrics> {
        let file = self.vertical;
        Some(VerticalMetrics {
            asc: asc.map(|a| a * self.scale).or(file.map(|v| v.asc))?,
            desc: desc.map(|d| d * self.scale).or(file.map(|v| v.desc))?,
            gap: gap.map(|g| g * self.scale).or(file.map(|v| v.gap)).unwrap_or(0.0),
        })
    }

    // Width (px) of a UTF-16 run at `size` px with letter/word spacing.
    // Every character is measurable — the TAB was the last one that was not, and it is measured here now that
    // the pen reaches it. So this never answers None itself; it stays an `Option` because its one caller
    // (`measure_at`) reaches it through `with_font`, which answers None for a font handle that is not
    // registered, and the two Nones are indistinguishable to the caller anyway.
    // `from` is the pen's distance from the block's content edge and `tab_px` / `tab_min` the stop pair a TAB
    // advances to (see `Run::tab_px`); every other character ignores all three.
    pub(crate) fn measure_run(&self, text: &[u16], size: f64, ls: f64, ws: f64, from: f64, tab_px: f64, tab_min: f64) -> f64 {
        // (…a face that is no split, or a run its own face sets whole, measured with no member asked for: what nearly every
        // run is)
        if self.split.is_none() || self.sets_whole(text) {
            self.measure_units(code_points(text).map(|cp| (cp, None)), size, ls, ws, from, tab_px, tab_min)
        } else {
            self.measure_units(self.measured(text), size, ls, ws, from, tab_px, tab_min)
        }
    }
    // Each character of `text` with its advance in ems in the member of its split it picks (`picks`) — kept per character
    // (`split_units`) where it and the characters either side are no part of an emoji sequence, whose presentation and
    // joins decide the face and the glyph, and where no member of the split loads only as a character asks for it, which
    // each character asking must ask for (`choose`). `in_sequence` must hold every character `rides`, `joined` and
    // `text::presentation` answer to: a kept advance is the one the character has with nothing before or after it.
    fn measured<'a>(&'a self, text: &'a [u16]) -> impl Iterator<Item = (u32, Option<f64>)> + 'a {
        let kept = !self.asks_for_its_realm();
        let in_sequence = |cp: i64| matches!(cp, 0x200D | 0x20E3 | 0xFE0E | 0xFE0F | 0x1F1E6..=0x1F1FF | 0x1F3FB..=0x1F3FF);
        let unit = move |cp: u32, prev: i64, pick: Option<&StackMember>| {
            pick.and_then(|m| with_font(m.handle, |fm| unit_of(cp, prev, fm))).unwrap_or_else(|| unit_of(cp, prev, self))
        };
        let mut cps = code_points(text).peekable();
        let (mut prev, mut raw, mut last) = (-1i64, -1i64, None);
        std::iter::from_fn(move || {
            let cp = cps.next()?;
            let next = cps.peek().copied();
            let alone = !in_sequence(i64::from(cp)) && !in_sequence(raw) && !next.is_some_and(|n| in_sequence(i64::from(n)));
            let advance = if kept && alone {
                self.split_units.of(cp, || unit(cp, -1, self.member_for(cp, None)))
            } else {
                last = if rides(cp, raw) { last } else { self.member_for(cp, next) };
                unit(cp, prev, last)
            };
            (prev, raw) = (after(cp, prev), i64::from(cp));
            Some((cp, Some(advance)))
        })
    }
    // Whether its own face sets every character of `text` itself, ASCII all of them (`ascii_own`).
    fn sets_whole(&self, text: &[u16]) -> bool {
        let own = self.ascii_own;
        text.iter().fold(0, |any, &u| any | u) < 0x80 && (own == u128::MAX || text.iter().all(|&u| own >> u & 1 == 1))
    }
    // …its characters each by the advance it has (`measured`), or as this face sets it.
    #[allow(clippy::too_many_arguments)]
    fn measure_units(&self, units_of: impl Iterator<Item = (u32, Option<f64>)>, size: f64, ls: f64, ws: f64, from: f64, tab_px: f64, tab_min: f64) -> f64 {
        let spaced = ls != 0.0 || ws != 0.0;
        let mut units = 0.0f64;
        let mut spacing = 0.0f64;
        let mut prev: i64 = -1;
        for (cp, known) in units_of {
            if cp == 0x09 {
                // A tab's advance (`tab_advance`), on the pen this measure has reached: the distance to the
                // next stop, or to the one AFTER it where that is nearer than half a space (Blink's `Font::TabWidth`
                // — `tab-size: 20px` after 19.2px of text lands at 40, after 9.6px at 20). Stops are counted
                // from the block's content edge, which `from` is measured from, and `text-indent` does not
                // move them. It joins `spacing` rather than `units` because it is already a px advance.
                // …and `tab_px` is already final: a `tab-size` that resolved to zero took the BLOCK's
                // letter-spacing as its stop spacing back in the walk (`Walk::font_info`), so nothing here asks this RUN
                // anything. Zero means there is no stop to reach and a tab advances nothing.
                spacing += tab_advance(from + units * size + spacing, tab_px, tab_min);
                prev = cp as i64;
                continue;
            }
            units += known.unwrap_or_else(|| unit_of(cp, prev, self));
            if spaced && takes_spacing(cp, prev) {
                spacing += ls + if cp == 0x20 || cp == 0x00A0 { ws } else { 0.0 };
            }
            prev = after(cp, prev);
        }
        units * size + spacing
    }

    // Each CHARACTER of `text` as a painter places it, one at a time — a run it cannot draw whole, because a spacing or a
    // justified line's share moves its glyphs apart, a tab stops one, or a split draws them in different faces: per code
    // point `[advance, step, size]`, its glyph's own advance, how far the pen moves past it — the advance and the
    // letter-spacing it takes, the word-spacing and `justify` (a justified line's share) a space takes — and the size
    // its glyph is drawn at, a split face's `size-adjust` on it. The pen `measure_run` walks, from `from` to each tab's
    // stop.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pen_steps(&self, text: &[u16], size: f64, ls: f64, ws: f64, justify: f64, from: f64, tab_px: f64, tab_min: f64) -> Vec<f64> {
        let mut out = Vec::new();
        let mut pen = from;
        let mut prev: i64 = -1;
        for (cp, member) in self.picks(text) {
            let space = cp == 0x20 || cp == 0x00A0;
            let (advance, glyph) = if cp == 0x09 {
                (tab_advance(pen, tab_px, tab_min), size)
            } else {
                match member.and_then(|m| with_font(m.handle, |fm| (unit_of(cp, prev, fm), fm.scale))) {
                    Some((units, scale)) => (units * size, size * scale),
                    None => (unit_of(cp, prev, self) * size, size),
                }
            };
            let spacing = if cp != 0x09 && takes_spacing(cp, prev) { ls + if space { ws } else { 0.0 } } else { 0.0 };
            pen += advance + spacing;
            out.extend([advance, advance + spacing + if space || cp == 0x09 { justify } else { 0.0 }, glyph]);
            prev = after(cp, prev);
        }
        out
    }
}

// How far a tab at `pen` advances: to the next stop `tab_px` apart, or to the one AFTER it where that is nearer than
// `tab_min`; nothing where there is no stop to reach (`tab_px` 0).
fn tab_advance(pen: f64, tab_px: f64, tab_min: f64) -> f64 {
    if tab_px <= 0.0 {
        return 0.0;
    }
    let into = pen - (pen / tab_px + 1e-9).floor() * tab_px;
    let dist = tab_px - into;
    // `<` against a half-open epsilon: Blink compares in float32, so a stop exactly `tab_min` away counts as too near.
    if dist < tab_min + 1e-6 { dist + tab_px } else { dist }
}

// Is `cp` a FULL-WIDTH character — CJK / fullwidth / Hangul — a break unit of its own (`break_unit_len`)? BMP only: an astral
// code point is never its own break unit.
pub(crate) fn is_wide_char(cp: u32) -> bool {
    // A gate first (`u >= 0x1100`): every ASCII character answers on one compare instead of walking seven ranges,
    // and this is asked per WORD of every line layout, not per run.
    if cp < 0x1100 {
        return false;
    }
    (0x1100..=0x115F).contains(&cp)
        || (0x2E80..=0xA4CF).contains(&cp)
        || (0xAC00..=0xD7A3).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0xFE30..=0xFE6F).contains(&cp)
        || (0xFF00..=0xFF60).contains(&cp)
        || (0xFFE0..=0xFFE6).contains(&cp)
}

// Does `cp` draw with no advance of its own — a control, a soft hyphen, a joiner, a bidi control, a variation selector, a
// combining mark? Every code point is decidable: the ranges below from structure, and the rest from
// `\p{M}` (see the last arm).
pub(crate) fn zero_width(cp: u32) -> bool {
    if cp < 0x20 {
        return true;
    }
    if cp < 0x7F {
        return false;
    }
    if cp <= 0x9F {
        return true;
    }
    if cp < 0x300 {
        return cp == 0xAD;
    }
    if cp == 0xFEFF || cp == 0xFFFC || cp == 0x200E || cp == 0x200F {
        return true;
    }
    if (0x200B..=0x200D).contains(&cp) {
        return true;
    }
    if (0x202A..=0x202E).contains(&cp) {
        return true;
    }
    // …the word joiner, the invisible operators and the bidi isolates / deprecated format characters after it, the
    // Mongolian vowel separator and the Arabic letter mark: format characters Chrome draws with no advance (all
    // sixteen of U+2060..U+206F measured, and the two others).
    if (0x2060..=0x206F).contains(&cp) || cp == 0x180E || cp == 0x061C {
        return true;
    }
    if (0xFE00..=0xFE0F).contains(&cp) {
        return true;
    }
    if (0xE0100..=0xE01EF).contains(&cp) {
        return true;
    }
    // …and the one question structure cannot answer — is this a COMBINING MARK? — is answered by `\p{M}`, the
    // property parsed from V8's own tables (`unicode.rs`).
    crate::unicode::is_combining_mark(cp)
}

// One character's advance in em-fractions: none for one drawn as one glyph with what is before it (`joined`), a NBSP and
// the line and paragraph separators (Chrome) a space's, and, of a variation selector or an emoji modifier, what it adds to the
// pictograph before it, which is another face's glyph in the presentation it asks for (text.rs `presentation`).
fn unit_of(cp: u32, prev: i64, fm: &FontMetrics) -> f64 {
    if let Some(a) = fm.ascii.get(cp as usize).copied().flatten() {
        return a;
    }
    match cp {
        _ if rides(cp, prev) => {
            let own = unit_of(prev as u32, -1, fm);
            fm.set(prev as u32, crate::text::presentation(Some(cp))).map_or(0.0, |presented| presented - own)
        }
        _ if joined(cp, prev) => 0.0,
        0xA0 | 0x2028 | 0x2029 => fm.ascii[0x20].unwrap_or(fm.avg),
        _ => fm.advance(cp),
    }
}

// Whether `cp` is a variation selector or an emoji modifier after a pictograph, which adds to the pictograph's glyph.
pub(crate) fn rides(cp: u32, prev: i64) -> bool {
    matches!(cp, 0xFE0E | 0xFE0F | 0x1F3FB..=0x1F3FF) && prev >= 0 && crate::unicode::is_emoji_base(prev as u32)
}

// Does `cp` take a letter-spacing: once per grapheme, never on a pictograph a ZWJ joins, never on a zero-width character, nor on a
// letter of a cursive script, whose joins it would break (CSS Text 3 §8.2.1; Chrome and Firefox).
pub(crate) fn takes_spacing(cp: u32, prev: i64) -> bool {
    !joined(cp, prev) && !zero_width(cp) && !crate::unicode::is_cursive(cp)
}
// Whether `cp` is drawn as one glyph with the character before it: a pictograph a ZERO WIDTH JOINER joins (UAX #29 GB11;
// a letter after one keeps its own, Chrome: `abc\u{200D}def` is 57.6 in 16px monospace), an emoji MODIFIER after a
// pictograph — `👍🏽` is one glyph and one letter-spacing (Chrome), where a modifier alone is a swatch of its own — and the
// second REGIONAL INDICATOR of a flag, and what makes a digit in its emoji presentation a keycap.
fn joined(cp: u32, prev: i64) -> bool {
    let pict = crate::unicode::is_extended_pictographic;
    (cp == 0x20E3 && prev.unsigned_abs() == 0xFE0F) || (prev == 0x200D && pict(cp)) || ((0x1F3FB..=0x1F3FF).contains(&cp) && pict(prev.unsigned_abs() as u32)) || flag(cp, prev)
}
// (…a pictograph's modifier and its variation selector with it)
fn ends_pictograph(prev: i64) -> bool {
    let cp = prev.unsigned_abs() as u32;
    matches!(cp, 0xFE0F | 0x1F3FB..=0x1F3FF) || crate::unicode::is_extended_pictographic(cp)
}
fn is_keycap_base(prev: i64) -> bool {
    matches!(prev, 0x23 | 0x2A | 0x30..=0x39)
}
fn flag(cp: u32, prev: i64) -> bool {
    (0x1F1E6..=0x1F1FF).contains(&cp) && (0x1F1E6..=0x1F1FF).contains(&prev)
}
// What the character after `cp` has before it: `cp` — negated where it is drawn with the one before it, whose glyph what
// comes next adds nothing to — or nothing it joins where `cp` ended a flag, or is a joiner after no pictograph, or an emoji
// variation selector after nothing that has such a presentation.
#[inline]
fn after(cp: u32, prev: i64) -> i64 {
    // (…a character that goes on no sequence, as nearly every one is: a letter of Latin, an ideograph)
    if cp < 0xA0 || (0x2E80..0xFE00).contains(&cp) && prev != 0x200D { i64::from(cp) } else { after_sequence(cp, prev) }
}
fn after_sequence(cp: u32, prev: i64) -> i64 {
    match () {
        _ if flag(cp, prev) || cp == 0x200D && !ends_pictograph(prev) => -1,
        _ if cp == 0xFE0F && !ends_pictograph(prev) && !is_keycap_base(prev) => -1,
        _ if joined(cp, prev) => -i64::from(cp),
        _ => i64::from(cp),
    }
}

// The isolate-level font registry: parsed metrics keyed by an integer handle, deduped by source. A
// font's metrics don't depend on the realm, so this is thread-local, not per-realm (like the compiled
// selectors in selector.rs). A handle is for good — the runs of a kept layout hold it — and so is what its face is made of;
// what it answered per character, most of its size, is kept for the faces asked for last alone (`forget_tables`).
thread_local! {
    static FONTS: RefCell<Vec<Option<FontMetrics>>> = const { RefCell::new(Vec::new()) };
    static FONT_IDX: RefCell<HashMap<String, i32>> = RefCell::new(HashMap::new());
    // …the ones a style sets elsewhere in their design space, by the face and what sets them (`register_varied`)…
    static VARIED: RefCell<rustc_hash::FxHashMap<VariedKey, i32>> = RefCell::new(rustc_hash::FxHashMap::default());
    // …and the faces setting capitals and synthesis, by the face and what was asked of it (`register_setting`).
    static SETTINGS: RefCell<rustc_hash::FxHashMap<(i32, Caps, bool, u64), i32>> = RefCell::new(rustc_hash::FxHashMap::default());
    // The faces of a split a character asked for that no one has asked to load yet (`StackMember::wanted`).
    static WANTED: RefCell<Vec<(Wanted, bool)>> = const { RefCell::new(Vec::new()) };
    // How many tables of answers per character (`ByChar`) were made, and at how many faces were last let go of theirs.
    static TABLES_MADE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static TABLES_SWEPT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    // Whether what is measured is a probe of the layout's own (`probing`), which asks for no face.
    static PROBING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// How many faces keep their tables, and how many tables more are made before the rest are let go of.
const FACES_WITH_TABLES: usize = 256;
const TABLES_BETWEEN: u64 = 256;
// Let the faces asked for longest ago go of their tables, but `FACES_WITH_TABLES` — unless one is being asked.
fn forget_tables() {
    FONTS.with(|fonts| {
        let Ok(mut fonts) = fonts.try_borrow_mut() else { return };
        TABLES_SWEPT.set(TABLES_MADE.get());
        let mut kept: Vec<&mut FontMetrics> = fonts.iter_mut().flatten().filter(|fm| fm.keeps_tables()).collect();
        if kept.len() > FACES_WITH_TABLES {
            let past = kept.len() - FACES_WITH_TABLES;
            kept.select_nth_unstable_by_key(past, |fm| fm.asked.get());
            kept[..past].iter_mut().for_each(|fm| fm.forget_tables());
        }
    });
}

// How many answers `VARIED` and `SETTINGS` each keep: past it they begin again, a handle being found again by its key.
const ANSWERS: usize = 4096;
fn remember<K: std::hash::Hash + Eq>(answers: &RefCell<rustc_hash::FxHashMap<K, i32>>, key: K, handle: i32) {
    let mut answers = answers.borrow_mut();
    if answers.len() >= ANSWERS {
        answers.clear();
    }
    answers.insert(key, handle);
}

type VariedKey = (i32, Option<u32>, Vec<(Tag, u32)>, Option<(Figure, u64)>);

// `f` run as a probe of the layout's own — a space's width asked of every run, which may hold none — whose characters ask
// for no face of a split (CSS Fonts 4 §4.5: a face is downloaded for the text's characters alone, Chrome `g1`).
// (…restored however `f` ends: one that panics into a caller's `catch_unwind` must not leave every later measure asking
// for nothing, its web fonts never loaded)
pub(crate) fn probing<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            PROBING.set(self.0);
        }
    }
    let _restore = Restore(PROBING.replace(true));
    f()
}

// The faces of realm `cid`'s list — the list of generation `list` — a character measured has asked for, by their places,
// each with whether it was measured by it already, asked no more; and those of the realm's earlier lists let go of (a
// stack kept from one measured since).
pub(crate) fn take_wanted(cid: i32, list: u32) -> Vec<(usize, bool)> {
    WANTED.with(|w| {
        let mut w = w.borrow_mut();
        let (mine, others): (Vec<_>, Vec<_>) = w.drain(..).partition(|&((realm, _, _), _)| realm == cid);
        *w = others;
        mine.into_iter().filter(|&((_, at, _), _)| at == list).map(|((_, _, k), measured)| (k, measured)).collect()
    })
}
// …or all of them let go of: a new document begins in the realm.
pub(crate) fn forget_wanted(cid: i32) {
    WANTED.with(|w| w.borrow_mut().retain(|&((realm, _, _), _)| realm != cid));
}

// The SFNT a web font's file holds: a WOFF 1.0 container's tables inflated, a WOFF 2.0 one's Brotli stream decompressed
// and its transformed glyf / loca (and hmtx) rebuilt, anything else as it is. None for a container that does not
// decode, and for a font browsers refuse (font_check.rs), which a face then treats as no font at all.
// A container whose header promises more than `MAX_SFNT` bytes is refused before anything is allocated for it, as
// Chrome's font sanitiser (OTS) refuses a font past 30 MB.
pub(crate) fn sfnt(bytes: &[u8]) -> Option<std::borrow::Cow<'_, [u8]>> {
    const MAX_SFNT: u32 = 30 << 20;
    let total = bytes.get(16..20).map(|total| u32::from_be_bytes(total.try_into().unwrap()));
    let fits = total.is_some_and(|total| total <= MAX_SFNT);
    let sfnt = match bytes.get(..4)? {
        b"wOFF" => fits.then(|| crate::font_check::woff1(bytes))??.into(),
        // (…one said to hold less than it is itself refused: Chrome 159, Firefox 162)
        b"wOF2" => total.filter(|&total| fits && total as usize >= bytes.len()).and_then(|_| wuff::decompress_woff2(bytes).ok())?.into(),
        _ => std::borrow::Cow::from(bytes),
    };
    crate::font_check::is_font(&sfnt).then_some(sfnt)
}
// Capybara::Simulated::Native.font_sfnt(bytes) -> the SFNT `bytes` holds (`sfnt`), or nil.
pub(crate) fn sfnt_for_ruby(ruby: &magnus::Ruby, bytes: magnus::RString) -> Result<Option<magnus::RString>, magnus::Error> {
    // SAFETY: the bytes are copied out before the GVL is released, and nothing else reads the string meanwhile.
    let bytes = unsafe { bytes.as_slice() }.to_vec();
    let out = crate::gvl::without_gvl(|| std::panic::catch_unwind(|| sfnt(&bytes).map(|s| s.into_owned())).ok().flatten())?;
    Ok(out.map(|s| ruby.str_from_slice(&s)))
}

// A face as the host names it — fontconfig.rs answers it, `register_path` takes it: its file's path, then, for a
// member of a collection (`.ttc`) other than its first or a named instance of a variable font, a NUL and the index
// fontconfig has it by — the member's in the low half, the instance's, from one, in the high one — NUL being the one
// character no path holds. One set elsewhere in its design space (`name_at`) has another and where.
pub(crate) fn face_name(path: &str, index: u32) -> String {
    if index == 0 { path.to_owned() } else { format!("{path}\0{index}") }
}
// …and back: the file, and the index of the face in it.
pub(crate) fn face_file(name: &str) -> (&str, u32) {
    match name.split_once('\0') {
        Some((path, rest)) => (path, rest.split('\0').next().and_then(|index| index.parse().ok()).unwrap_or(0)),
        None => (name, 0),
    }
}
// …the face `name` at `location`: each axis's normalized coordinate as four hexadecimal digits — so that every setting that
// comes to one instance is one face.
pub(crate) fn name_at(name: &str, location: &Location) -> String {
    use std::fmt::Write;
    let (path, index) = face_file(name);
    if index >> 16 == 0 && LocationRef::from(location).is_default() {
        return face_name(path, index);
    }
    let mut out = format!("{path}\0{index}\0");
    for coord in location.coords() {
        let _ = write!(out, "{:04x}", coord.to_bits());
    }
    out
}
// …whether that is what `name` is.
pub(crate) fn is_set_elsewhere(name: &str) -> bool {
    name.bytes().filter(|&b| b == 0).count() == 2
}
// …and the font it is of its file's `bytes`, with where in its design space it is set: nowhere (no coordinates) for a font
// at its default instance, as every static one is.
pub(crate) fn font_in<'a>(bytes: &'a [u8], name: &str) -> Option<(FontRef<'a>, Location)> {
    let (_, index) = face_file(name);
    let font = FontRef::from_index(bytes, index & 0xFFFF).ok()?;
    let location = match name.splitn(3, '\0').nth(2) {
        Some(coords) => {
            let mut location = Location::new(coords.len() / 4);
            for (at, coord) in location.coords_mut().iter_mut().enumerate() {
                *coord = NormalizedCoord::from_bits(u16::from_str_radix(&coords[at * 4..at * 4 + 4], 16).ok()? as i16);
            }
            location
        }
        None if index >> 16 != 0 => font.axes().location(named_instance(&font, name)),
        None => Location::default(),
    };
    Some((font, location))
}
// …the coordinates of the named instance `name` is, none for one that is no instance.
pub(crate) fn named_instance(font: &FontRef, name: &str) -> Vec<Axis> {
    let instance = (face_file(name).1 >> 16).checked_sub(1).and_then(|at| font.named_instances().get(at as usize));
    instance.map_or_else(Vec::new, |instance| font.axes().iter().map(|axis| axis.tag()).zip(instance.user_coords()).collect())
}

// A font file's bytes, mapped rather than read: a face is kept for the process (text.rs `face`), and the pages of a
// mapping are the page cache's — shared by every process that maps the file, as a browser's are, and the kernel's to
// drop — where a copy read into the heap is this process's own for good: a CJK collection is 20 MB, a colour emoji
// face 10 MB. Read where the file cannot be mapped (a filesystem with no mmap), as FreeType reads it.
pub(crate) enum FileBytes {
    Mapped(Mmap),
    Read(Vec<u8>),
    Held(Arc<[u8]>),
}
impl std::ops::Deref for FileBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            FileBytes::Mapped(map) => map,
            FileBytes::Read(bytes) => bytes,
            FileBytes::Held(bytes) => bytes,
        }
    }
}
pub(crate) fn file_bytes(path: &str) -> Option<FileBytes> {
    if path.starts_with(HELD) {
        return held_files().get(path)?.clone().map(FileBytes::Held);
    }
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: a private read-only mapping, sound as long as the file is not rewritten in place while it is mapped. An
    // `@font-face`'s is written whole before its path is handed on (Browser#font_file_of), then kept for the process
    // (http_cache.rs `FontFiles`); an installed font a package manager replaces by a rename, which leaves the mapped
    // file as it was. One overwritten in place under a running process (a `cp` over it) changes or truncates the bytes
    // under the mapping — a wrong glyph or a SIGBUS — the risk FreeType's and a browser's mapped fonts run too.
    match unsafe { Mmap::map(&file) } {
        Ok(map) => Some(FileBytes::Mapped(map)),
        Err(_) => std::fs::read(path).ok().map(FileBytes::Read),
    }
}

// The font a `data:` URL holds, in a document that has no host to make a file of it (an SVG image's), as the path of a file: the
// bytes themselves, by the digest of the URL — kept for the process, as the faces read of them are. None for no font.
pub(crate) fn held_file(url: &str) -> Option<String> {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(url);
    let path = digest.iter().fold(HELD.to_owned(), |path, byte| path + &format!("{byte:02x}"));
    let mut files = held_files();
    let file = files.entry(path.clone()).or_insert_with(|| {
        let (_, bytes) = crate::data_url::process(url)?;
        std::panic::catch_unwind(|| sfnt(&bytes).map(|sfnt| Arc::from(&*sfnt))).ok().flatten()
    });
    file.is_some().then_some(path)
}
const HELD: &str = "data:";
type HeldFiles = HashMap<String, Option<Arc<[u8]>>>;
fn held_files() -> std::sync::MutexGuard<'static, HeldFiles> {
    static FILES: std::sync::LazyLock<std::sync::Mutex<HeldFiles>> = std::sync::LazyLock::new(Default::default);
    FILES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

// Register a face the host resolved through fontconfig (`face_name`); maps + parses its file. `-1` when it can't be
// read/parsed. Idempotent per face (parsed once, handle reused, a `-1` cached too).
pub(crate) fn register_path(name: &str) -> i32 {
    let key = format!("p:{name}");
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let h = match file_bytes(face_file(name).0) {
        Some(bytes) => {
            let metrics = FontMetrics::from_bytes(&bytes, name).map(|fm| {
                let ascii = crate::text::substituted_advances(name).map_or(fm.ascii.clone(), Arc::new);
                FontMetrics { ascii_own: fm.own_ascii(), ascii, ..fm }
            });
            let ok = metrics.is_some();
            let handle = FONTS.with(|f| {
                let mut v = f.borrow_mut();
                v.push(metrics);
                (v.len() - 1) as i32
            });
            if ok { handle } else { -1 }
        }
        None => -1,
    };
    FONT_IDX.with(|m| m.borrow_mut().insert(key, h));
    h
}

// The face `handle` under an `@font-face` `size-adjust` of `scale`: every advance of its own scaled (a fallback face's is
// not) — `0%` making its text no width at all, as
// Chrome's. Its own handle, shared per (face, scale); the face's handle where the scale is 1, and -1 for a face that is
// not registered, or a scale that is no finite one of zero or more.
pub(crate) fn register_scaled(handle: i32, scale: f64) -> i32 {
    if !(scale.is_finite() && scale >= 0.0) {
        return -1;
    }
    if scale == 1.0 || handle < 0 {
        return handle;
    }
    let key = format!("s:{handle}:{:016x}", scale.to_bits());
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let scaled = FONTS.with(|f| {
        f.borrow().get(handle as usize).and_then(Option::as_ref).map(|fm| FontMetrics {
            ascii: Arc::new(fm.ascii.map(|a| a.map(|a| a * scale))),
            avg: fm.avg * scale,
            split: None,
            scale: fm.scale * scale,
            vertical: fm.vertical.map(|v| v.scaled(scale)),
            x_height: fm.x_height * scale,
            cap_height: fm.cap_height.map(|c| c * scale),
            ideographic: fm.ideographic.map(|a| a * scale),
            char_widths: fm.char_widths.map(|w| w * scale),
            ..fm.clone()
        })
    });
    keep(key, scaled)
}

// A family stack split over faces (font_resolve.rs `stack_handle`): the face `primary`'s own metrics — what a character no
// member sets is measured by, and what a `ch` is — and `members`, in pick order, the one at `own` its own. Its own
// handle, shared per (primary, members); -1 for an unregistered primary.
pub(crate) fn register_stack(primary: i32, own: usize, members: Vec<StackMember>) -> i32 {
    if primary < 0 {
        return -1;
    }
    let key = format!("t:{primary}:{own}:{members:?}");
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let stacked = with_font(primary, |fm| FontMetrics { split: Some(members), own_member: Some(own), ..fm.clone() });
    keep(key, stacked)
}

// A face that sets no letters of its own — a colour emoji one, `font-family: emoji` — as text set in it is: each
// character it maps in it, the rest in `fallback` (CSS Fonts 4 §5.4, the next family of the list, else the user
// agent's default), and its line box, its space and a `ch` its own as the first available font's (Chrome and Firefox:
// `abc def` in `emoji` is the serif face's letters around the emoji face's space). Its own handle, shared per (face,
// fallback); -1 for a face not registered or not read.
pub(crate) fn register_fallback(primary: i32, fallback: i32) -> i32 {
    let key = format!("f:{primary}:{fallback}");
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    // (…a fallback that is a split itself handing its members over first, each character the face it picks, and the
    // rest to the split's own face)
    let composite = with_font(primary, FontMetrics::clone).and_then(|fm| {
        let own = StackMember { ranges: None, handle: primary, vertical: fm.vertical, wanted: None };
        let (vertical, members) = with_font(fallback, |f| (f.vertical, f.split.clone().unwrap_or_default()))?;
        let rest = StackMember { ranges: None, handle: fallback, vertical, wanted: None };
        Some(FontMetrics { split: Some([vec![own], members, vec![rest]].concat()), own_member: Some(0), letters: true, ..fm })
    });
    keep(key, composite)
}

// The face `handle` setting the capitals `caps` (CSS Fonts 4 §6.6): each printable ASCII character measured as the face
// sets it — by the glyph its feature substitutes (`smcp`, `c2sc`, … a single substitution, one glyph for one), or, where
// the face has none, as the capital it is cased to at `text::SMALL_CAPS_SIZE` (text.rs `caps_advances`) — and a split's
// every member setting them too. Its own handle, shared per (face, caps); the face's own for `normal`, and -1 for a face
// that is not registered.
pub(crate) fn register_caps(handle: i32, caps: Caps) -> i32 {
    if caps == Caps::Normal || handle < 0 {
        return handle;
    }
    let key = format!("c:{handle}:{caps:?}");
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let Some(fm) = with_font(handle, FontMetrics::clone) else { return -1 };
    let split = fm.split.as_ref().map(|members| members.iter().map(|m| StackMember { handle: register_caps(m.handle, caps), ..m.clone() }).collect());
    // (…a face the shaper cannot read keeps its own advances, as it draws its own glyphs)
    let ascii = crate::text::caps_advances(&fm.path, caps).map_or(fm.ascii, |advances| Arc::new(advances.map(|a| a.map(|a| a * fm.scale))));
    keep(key, Some(FontMetrics { ascii, split, caps, ..fm }))
}

// The face `handle` as its characters stand upright in a vertical line (`text-orientation: upright`), each as far down it as
// its glyph's vertical advance. Its own handle, shared per face.
pub(crate) fn register_upright(handle: i32) -> i32 {
    if handle < 0 {
        return handle;
    }
    if with_font(handle, FontMetrics::is_upright) == Some(true) {
        return handle;
    }
    let key = format!("u:{handle}");
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let Some(fm) = with_font(handle, FontMetrics::clone) else { return -1 };
    let split = fm.split.as_ref().map(|members| members.iter().map(|m| StackMember { handle: register_upright(m.handle), ..m.clone() }).collect());
    let down = |cp: usize| crate::text::descends(&fm.path, fm.scale, fm.adjust, fm.caps, char::from(cp as u8), "");
    let ascii = Arc::new(std::array::from_fn(|cp| fm.ascii[cp].map(|across| down(cp).unwrap_or(across))));
    keep(key, Some(FontMetrics { ascii, split, across: Some(handle), ..fm }))
}
// How wide `text` is at `size` in the face `handle`, across the vertical line it may stand upright in.
pub(crate) fn width_across(handle: i32, text: &[u16], size: f64) -> Option<f64> {
    let across = with_font(handle, |fm| fm.across)?.unwrap_or(handle);
    with_font(across, |fm| fm.measure_run(text, size, 0.0, 0.0, 0.0, 0.0, 0.0))
}

// The face `handle` as an `@font-face` describes it (`font-weight`'s range up to `weight`, `font-style` slanted or not),
// which is what its synthesis is decided by (`register_synthesis`), whatever its file says. Its own handle, shared per
// (face, description); the face's own where they agree.
pub(crate) fn register_described(handle: i32, weight: f64, slanted: bool) -> i32 {
    let Some((own_weight, own_slanted)) = with_font(handle, |fm| (fm.weight, fm.slanted)) else { return handle };
    if own_weight == weight && own_slanted == slanted {
        return handle;
    }
    let key = format!("d:{handle}:{:016x}:{slanted}", weight.to_bits());
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let described = with_font(handle, |fm| FontMetrics { weight, slanted, ..fm.clone() });
    keep(key, described)
}

// The face `handle` of an `@font-face`, a variable font, as `varying` sets it, by the instance that comes to. Its own
// handle, shared per (face, what is set).
pub(crate) fn register_varying(handle: i32, varying: Varying) -> i32 {
    let key = format!("v:{handle}:{varying:?}");
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let set = with_font(at_instance(handle, &varying.axes), |fm| FontMetrics { varying: Some(varying.into()), ..fm.clone() });
    keep(key, set)
}
// …the face `handle` at the instance `axes` set, under its `size-adjust`: itself where that is its own.
fn at_instance(handle: i32, axes: &[Axis]) -> i32 {
    let Some((path, scale)) = with_font(handle, |fm| (fm.path.clone(), fm.scale)) else { return -1 };
    match crate::text::instance_name(&path, axes) {
        Some(name) if *name != *path => register_scaled(register_path(&name), scale),
        _ => handle,
    }
}

// The face `handle` as a style whose text is `size` px and whose `font-variation-settings` are `settings` sets the variable
// fonts of its `@font-face`s (`Varying`) — a split's every member's: the axis optical sizing sets — None where the style
// has it `none` — to the px the glyphs are drawn at, their `size-adjust` on them, and the settings over every other value
// (CSS Fonts 4 §7.2) — and as its `font-size-adjust` scales each face, optical sizing going by the size that comes to (§8.1,
// "an optical sizing value appropriate for the adjusted font size"; Chrome's: Firefox goes by the size before it). Kept by
// those inputs; `handle` itself where nothing moves.
pub(crate) fn register_varied(handle: i32, size: Option<f32>, settings: &[Axis], adjust: Option<Adjust>) -> i32 {
    if handle < 0 {
        return handle;
    }
    let adjusted = adjust.map(|adjust| (adjust.of, adjust.value.to_bits()));
    let key = (handle, size.map(f32::to_bits), settings.iter().map(|&(tag, value)| (tag, value.to_bits())).collect::<Vec<_>>(), adjusted);
    if let Some(h) = VARIED.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let h = varied(handle, size, settings, adjust);
    VARIED.with(|m| remember(m, key, h));
    h
}
fn varied(handle: i32, size: Option<f32>, settings: &[Axis], adjust: Option<Adjust>) -> i32 {
    let Some(fm) = with_font(handle, FontMetrics::clone) else { return -1 };
    let split: Option<Vec<StackMember>> = fm.split.as_ref().map(|members| {
        let member = |m: &StackMember| {
            let handle = register_varied(m.handle, size, settings, adjust);
            let vertical = with_font(handle, |own| own.varying.as_ref().map(|v| own.vertical(v.overrides))).flatten();
            let scaled = || m.vertical.map(|v| v.scaled(scale_from(m.handle, handle)));
            StackMember { handle, vertical: vertical.unwrap_or_else(scaled), ..m.clone() }
        };
        members.iter().map(member).collect()
    });
    let at = |scale: f64| {
        fm.varying.as_ref().map_or(handle, |varying| {
            let optical = size.filter(|_| varying.optical).map(|size| (OPTICAL_SIZE, size * (fm.scale * scale) as f32));
            at_instance(handle, &varying.axes.iter().copied().chain(optical).chain(settings.iter().copied()).collect::<Vec<_>>())
        })
    };
    let mut own = at(1.0);
    if let Some(scale) = adjust.and_then(|adjust| with_font(own, |fm| adjust.scale(&fm.figures()))) {
        own = register_scaled(at(scale), scale);
    }
    if own == handle && split == fm.split && adjust == fm.adjust {
        return handle;
    }
    let key = format!("w:{handle}:{own}:{adjust:?}:{split:?}");
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    // (…what the face is taken for, by its rule and in its stack, whatever its instance)
    let FontMetrics { weight, slanted, letters, varying, own_member, .. } = fm;
    let set = with_font(own, |at| FontMetrics { weight, slanted, letters, varying, adjust, split, own_member, ..at.clone() });
    keep(key, set)
}

// The face `handle` drawing the bold and the slant a style asks for (`Synthesis::wanted`) where it has none of its own
// (CSS Fonts 4 §5.2: "user agents may synthesize bold faces for families that lack bold faces", an oblique "by
// artificially sloping the glyphs of the regular face"): a face of a weight under 600 drawn bold, an upright one
// sloped — measured as it was, as Chrome sets them. A split's every member decides for itself, as does a face it falls
// back to. Its own handle, shared per (face, what is wanted).
pub(crate) fn register_synthesis(handle: i32, wanted: Synthesis) -> i32 {
    if wanted == Synthesis::default() || handle < 0 {
        return handle;
    }
    let key = format!("y:{handle}:{}:{:016x}", wanted.bold, wanted.skew.to_bits());
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let Some(fm) = with_font(handle, FontMetrics::clone) else { return -1 };
    let split: Option<Vec<StackMember>> = fm.split.as_ref().map(|members| members.iter().map(|m| StackMember { handle: register_synthesis(m.handle, wanted), ..m.clone() }).collect());
    let synthesis = wanted.of(fm.weight, fm.slanted);
    keep(key, Some(FontMetrics { split, synthesis, wanted, ..fm }))
}

// The face `handle` setting the capitals `caps` (`register_caps`) and drawing what it lacks of `wanted`
// (`register_synthesis`): what a walk asks for every run it measures and a painter for every piece it draws, so kept
// by those inputs — an answer had before builds no key and clones no metrics.
pub(crate) fn register_setting(handle: i32, caps: Caps, wanted: Synthesis) -> i32 {
    if handle < 0 || (caps == Caps::Normal && wanted == Synthesis::default()) {
        return handle;
    }
    let key = (handle, caps, wanted.bold, wanted.skew.to_bits());
    if let Some(h) = SETTINGS.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let h = register_synthesis(register_caps(handle, caps), wanted);
    SETTINGS.with(|m| remember(m, key, h));
    h
}

// The family a font says it is of, in lower case.
fn own_family(font: &FontRef) -> Option<Arc<str>> {
    let named = |id| font.localized_strings(id).english_or_first();
    let name = named(StringId::TYPOGRAPHIC_FAMILY_NAME).or_else(|| named(StringId::FAMILY_NAME))?;
    Some(name.chars().collect::<String>().to_lowercase().into())
}
// The face `handle` as one of the `family` an `@font-face` gives it, which its `@font-palette-values` go by: itself for one of no
// palettes. Its own handle, shared per (face, family, whatever its case).
pub(crate) fn register_family(handle: i32, family: &str) -> i32 {
    if !with_font(handle, |fm| fm.colours).unwrap_or(false) {
        return handle;
    }
    let family = family.to_lowercase();
    let key = format!("n:{handle}:{family}");
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    let named = with_font(handle, |fm| FontMetrics { family: Some(family.into()), ..fm.clone() });
    keep(key, named)
}

// The face `handle` painted in the palettes `of` gives: a split each member's, by the family it is one of. Its own handle,
// shared per (face, palettes); itself where nothing of it has palettes.
pub(crate) fn register_palette(handle: i32, of: &dyn Fn(Option<&str>) -> Option<Palette>) -> i32 {
    let Some(fm) = with_font(handle, FontMetrics::clone) else { return handle };
    let split = fm.split.as_ref().map(|members| members.iter().map(|m| StackMember { handle: register_palette(m.handle, of), ..m.clone() }).collect::<Vec<_>>());
    let palette = fm.colours.then(|| of(fm.family.as_deref())).flatten().map(Arc::new);
    if split == fm.split && palette == fm.palette {
        return handle;
    }
    let key = format!("p:{handle}:{palette:?}:{split:?}");
    if let Some(h) = FONT_IDX.with(|m| m.borrow().get(&key).copied()) {
        return h;
    }
    keep(key, Some(FontMetrics { split, palette, ..fm }))
}

// `metrics` registered under `key` — none kept as -1 — and its handle.
fn keep(key: String, metrics: Option<FontMetrics>) -> i32 {
    let h = match metrics.map(|fm| FontMetrics { ascii_own: fm.own_ascii(), ..fm }) {
        Some(metrics) => FONTS.with(|f| {
            let mut v = f.borrow_mut();
            v.push(Some(metrics));
            (v.len() - 1) as i32
        }),
        None => -1,
    };
    FONT_IDX.with(|m| m.borrow_mut().insert(key, h));
    h
}

impl FontMetrics {
    // The face it was read from (`face_name`), the `size-adjust` it is drawn at, and its vertical metrics in ems.
    pub(crate) fn source(&self) -> (Arc<str>, f64, Option<VerticalMetrics>) {
        (self.path.clone(), self.scale, self.vertical)
    }
    // …whether its file is a variable font's…
    pub(crate) fn variable(&self) -> bool {
        self.variable
    }
    // …whether a style moves it, or a member of its split, in its design space (`register_varied`)…
    pub(crate) fn varies(&self) -> bool {
        self.varying.is_some() || self.split.iter().flatten().any(|m| with_font(m.handle, FontMetrics::varies).unwrap_or(false))
    }
    // …with its rule's metric overrides, where it is a face a style moves…
    pub(crate) fn varied_overrides(&self) -> Option<[Option<f64>; 3]> {
        self.varying.as_ref().map(|varying| varying.overrides)
    }
    // …the palette its glyphs are painted in…
    pub(crate) fn palette(&self) -> Option<Arc<Palette>> {
        self.palette.clone()
    }
    // …the `font-size-adjust` it is set under, and the figures that goes by…
    pub(crate) fn adjust(&self) -> Option<Adjust> {
        self.adjust
    }
    fn figures(&self) -> Figures {
        Figures { x_height: Some(self.x_height), cap_height: self.cap_height.or(self.vertical.map(|v| v.asc)), zero: self.ascii[b'0' as usize], ideographic: self.ideographic }
    }
    // …whether its characters stand upright in a vertical line (`register_upright`)…
    pub(crate) fn is_upright(&self) -> bool {
        self.across.is_some()
    }
    // …and the capitals it sets (`register_caps`).
    pub(crate) fn caps(&self) -> Caps {
        self.caps
    }
    // …and the bold and slant it synthesizes (`register_synthesis`).
    pub(crate) fn synthesis(&self) -> Synthesis {
        self.synthesis
    }
    // …and what of those was asked for, which a face it falls back to draws as it lacks it.
    pub(crate) fn wanted(&self) -> Synthesis {
        self.wanted
    }
}

// How many times the size of the face `from` the face `to`, made of it, is drawn at.
pub(crate) fn scale_from(from: i32, to: i32) -> f64 {
    let [from, to] = [from, to].map(|handle| with_font(handle, |fm| fm.scale).unwrap_or(1.0));
    if from > 0.0 { to / from } else { 1.0 }
}

// Run `f` with the FontMetrics for `handle`, or None when the handle is out of range / unusable. The
// entry point native layout uses to measure runs in-process.
pub(crate) fn with_font<R>(handle: i32, f: impl FnOnce(&FontMetrics) -> R) -> Option<R> {
    if handle < 0 {
        return None;
    }
    let made = TABLES_MADE.get();
    if made - TABLES_SWEPT.get() >= TABLES_BETWEEN {
        forget_tables();
    }
    FONTS.with(|fonts| {
        let v = fonts.borrow();
        let fm = v.get(handle as usize)?.as_ref()?;
        fm.asked.set(made);
        Some(f(fm))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_a_woff2_with_its_outlines() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec");
        let woff2 = std::fs::read(dir.join("fixtures/fonts/Ahem.woff2")).unwrap();
        let ttf = std::fs::read(dir.join("wpt/fonts/Ahem.ttf")).unwrap();
        let out = sfnt(&woff2).expect("a decoded WOFF2");
        let (font, original) = (FontRef::new(&out).unwrap(), FontRef::new(&ttf).unwrap());
        let gid = font.charmap().map('X').unwrap();
        assert_eq!(gid, original.charmap().map('X').unwrap());
        // (…the transformed glyf / loca rebuilt: the glyph has its outline, not just its advance)
        assert!(font.outline_glyphs().get(gid).is_some_and(|g| g.draw(Size::new(10.0), &mut skrifa::outline::pen::NullPen).is_ok()));
        assert_eq!(sfnt(&ttf).as_deref(), Some(&ttf[..]));
        assert!(sfnt(b"wOF2 broken").is_none());
        // (…a WOFF 1.0 table claiming 4 GB, past what its header promises, is refused before it is inflated)
        let mut forged = [&b"wOFF\0\x01\0\0\0\0\x10\0\0\x01\0\0\0\0\x01\0"[..], &[0; 24], b"glyf\0\0\0\x40\0\0\0\x10\xF0\0\0\0\0\0\0\0"].concat();
        forged.resize(0x60, 0);
        assert!(sfnt(&forged).is_none());
    }

    fn fixture(name: &str) -> String {
        format!("{}/../../spec/{name}", env!("CARGO_MANIFEST_DIR"))
    }
    fn advance(name: &str, c: char) -> Option<f64> {
        with_font(register_path(name), |fm| fm.ascii[c as usize]).flatten().map(|a| (a * 1000.0).round())
    }

    #[test]
    fn a_face_name_holds_its_instance() {
        let name = fixture("fixtures/fonts/variable.ttf");
        let at = |axes: &[Axis]| crate::text::instance_name(&name, axes).unwrap();
        assert_eq!(at(&[]), name);
        assert_eq!(at(&[(WEIGHT, 400.0), (Tag::new(b"none"), 1.0)]), name);
        assert_eq!(at(&[(WEIGHT, 900.0)]), at(&[(WEIGHT, 100.0), (WEIGHT, 5000.0)]));
        assert_eq!(face_file(&at(&[(WEIGHT, 900.0)])), (&*name, 0));
        assert_eq!([advance(&name, 'W'), advance(&at(&[(WEIGHT, 100.0)]), 'W'), advance(&at(&[(WEIGHT, 900.0)]), 'W')], [Some(400.0), Some(100.0), Some(900.0)]);

        // (…a named instance, by fontconfig's index of it, and one set from there)
        let bold = face_name(&fixture("fonts/CsimInstalled.ttf"), 2 << 16);
        assert_eq!(advance(&bold, 'W'), Some(800.0));
        let sized = crate::text::instance_name(&bold, &[(OPTICAL_SIZE, 144.0)]).unwrap();
        assert_eq!([advance(&sized, 'W'), advance(&sized, 'O')], [Some(800.0), Some(720.0)]);
        assert_eq!(with_font(register_path(&bold), |fm| fm.weight), Some(700.0));
    }

    // However many instances a page sets a variable font at, few keep what they answered per character — each answering the
    // same when it is asked again — nor are they made for good, nor the answers of what is asked for.
    #[test]
    fn few_instances_keep_their_tables() {
        let name = fixture("fixtures/fonts/variable.ttf");
        let varying = Varying { axes: vec![(WEIGHT, 400.0)], optical: false, overrides: [None; 3] };
        let handle = register_varying(register_path(&name), varying);
        let set = |weight: usize| register_varied(handle, None, &[(WEIGHT, 100.0 + weight as f32 / 8.0)], None);
        // (…a letter from the table every face has, and one from a table made for it)
        let measure = |handle: i32| with_font(handle, |fm| fm.measure_run(&[0x57, 0x3B1], 1.0, 0.0, 0.0, 0.0, 0.0, 0.0)).unwrap();
        let handles: Vec<i32> = (0..6000).map(set).collect();
        let bounded = || {
            let kept = FONTS.with(|fonts| fonts.borrow().iter().flatten().filter(|fm| fm.keeps_tables()).count());
            kept <= FACES_WITH_TABLES + TABLES_BETWEEN as usize && VARIED.with(|m| m.borrow().len()) <= ANSWERS && crate::text::instances_made() <= 512
        };

        let first: Vec<f64> = handles.iter().map(|&h| measure(h)).collect();
        assert!(first[5999] > first[0] && bounded());
        assert_eq!(handles.iter().map(|&h| measure(h)).collect::<Vec<_>>(), first);
        assert!(bounded());
        assert_eq!((0..6000).map(set).collect::<Vec<_>>(), handles);
    }
}
