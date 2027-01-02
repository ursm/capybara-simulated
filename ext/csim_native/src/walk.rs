// The layout WALK: the arena and the style engine's computed values turned into the records a layout pass reads
// (`layout::Input`, its runs and their texts, its grid and inline tables), with no V8 crossing per element — the one
// path from style to layout. `build` walks the flat tree from the pass root and `layout.rs` lays the records out.
//
// The VALUES come from the style engine; the MODEL rules are the walk's own — a line height rounded to whole px, a
// baseline floored within its line box, a face matched by its weight, slant and stretch (font_faces.rs `Styling`) and resolved by the JS side
// (`Outcome::NeedsFaces`), a generated box given a slot before its record can name it (`Outcome::NeedsBoxes`).
//
// A pass that built a subtree's records exactly as the last one did reuses them: an unchanged subtree is spliced back
// from the last kept pass (`Walk::splice`), and its layout put back from the measure cache (`walk_reuse`).
//
// It builds only what it has been taught, and DECLINES the rest by name (`Outcome::Declined`) — a box no container
// arm lays out, an out-of-flow box whose containing block is outside the pass, a block-level box inside inline content
// it cannot split, a run in a face that is no system font, a math function past what a program can hold, a table shape
// it does not model, an edge whose percentages no pair or program reproduces at every basis. A declined walk declines
// the whole page: layout.js lays the root box out alone and counts the reason. So a shape it takes is one whose
// records say only what the page declares.

mod grid;
mod ruby;
pub(crate) use ruby::is_ruby_internal;

use crate::casing::{Cased, Language};
use crate::colour_glyph::{Base, Palette};
use crate::deep_stack::on_deep_stack;
use crate::font::central_ascent;
use crate::layout::justify::{ALIGN_END, ALIGN_JUSTIFY, ALIGN_LEFT, ALIGN_MIDDLE, ALIGN_RIGHT, ALIGN_START, Justify, LineAlign};
use crate::unicode::Strictness;
use std::cell::RefCell;
use std::rc::Rc;
use std::collections::HashMap;
use rustc_hash::FxHashMap;

use style::computed_value_flags::ComputedValueFlags;
use style::computed_values::{
    box_sizing::T as BoxSizing, clear::T as Clear, float::T as Float, hyphens::T as Hyphens,
    overflow_wrap::T as OverflowWrap, position::T as Position, text_align::T as TextAlign, text_align_last::T as TextAlignLast, text_justify::T as TextJustify,
    white_space_collapse::T as WhiteSpaceCollapse, word_break::T as WordBreak,
};
use style::properties::ComputedValues;
use style::servo_arc::Arc;
use style::values::computed::{FlexWrap, Length, LengthPercentage};
use style::values::specified::align::AlignFlags;
use style::values::specified::box_::Overflow;
use style::values::specified::box_::{Display, DisplayInside, DisplayOutside};
use style::values::specified::text::LineBreak;

// The display the walk lays a box out by: the style engine's, with a `-webkit-box` / `-webkit-inline-box` a FLEX /
// `inline-flex` container — the legacy box Chrome and Firefox lay out with their flex layout, by its own properties
// (`legacy_box`) — and a RUBY container an inline box (a `block ruby` a block), as its base container is, with its bases and
// its annotations boxes of their own on the line (walk/ruby.rs). (A `-webkit-box` that clamps
// its lines is none by now: the style engine has computed a `flow-root` / `inline-block` of it, `line_clamp`.) (A ruby
// display an AUTHOR gives any other element is inline-level too: that is what the spec and Chrome say, and which origin
// a display came from is no computed value.)
// …except on a `<button>`, laid out by HTML's button layout: an inline-level display is an inline-block there and any
// other a flow-root, and an internal ruby display is no inline-level one — a flow-root block, as Chrome lays it out
// (`button-layout/display-other`) — or on a `<fieldset>`, where that one is an inline-block too (HTML §15.3.12, "behave as
// 'inline-block'"; Firefox and WPT, Chrome's a block). `tag` is the element's `rendering_tag`.
pub(crate) trait WalkDisplay {
    fn walk_display(&self, tag: &str) -> Display;
}
impl WalkDisplay for style::properties::style_structs::Box {
    fn walk_display(&self, tag: &str) -> Display {
        let d = self.clone_display();
        match d.inside() {
            DisplayInside::WebkitBox if matches!(d.outside(), DisplayOutside::Inline) => Display::InlineFlex,
            DisplayInside::WebkitBox => Display::Flex,
            DisplayInside::Ruby
            | DisplayInside::RubyBase
            | DisplayInside::RubyText
            | DisplayInside::RubyBaseContainer
            | DisplayInside::RubyTextContainer => {
                let internal = is_ruby_internal(d.inside());
                match d.inside() {
                    _ if matches!(d.outside(), DisplayOutside::Block) || (internal && tag == "button") => Display::Block,
                    DisplayInside::Ruby | DisplayInside::RubyBaseContainer if !matches!(tag, "button" | "fieldset") => Display::Inline,
                    _ => Display::InlineBlock,
                }
            }
            DisplayInside::Flow if matches!(tag, "button" | "fieldset") && matches!(d.outside(), DisplayOutside::Inline) => Display::InlineBlock,
            // (…and a `<fieldset>` a list item a flow-root, and so no list item: HTML §15.3.12)
            DisplayInside::Flow if tag == "fieldset" && d.is_list_item() => Display::FlowRoot,
            _ => d,
        }
    }
}

// The lines a box clamps its content to, 0 for none: CSS Overflow 4 §5.1.1's `-webkit-legacy`, which `-webkit-line-clamp`
// sets, "only takes effect if the specified value of the 'display' property is '-webkit-box' or '-webkit-inline-box' and
// the value of the '-webkit-box-orient' property is 'vertical'" — the box the style engine has computed a `flow-root` /
// `inline-block` of for it (§5.3), its specified display kept as the ORIGINAL one. Such a box is a line-clamp container.
pub(crate) fn line_clamp(style: &ComputedValues) -> u32 {
    use style::computed_values::_webkit_box_orient::T as BoxOrient;
    let b = style.get_box();
    let lines = b.clone__webkit_line_clamp().0;
    if lines > 0 && matches!(b.original_display.inside(), DisplayInside::WebkitBox) && b.clone__webkit_box_orient() == BoxOrient::Vertical {
        lines as u32
    } else {
        0
    }
}

// Whether the lines of a block container of this style are cut at their end (CSS Overflow 4 §4.1).
fn cuts_lines(style: &ComputedValues) -> bool {
    let sides = &style.get_text().text_overflow;
    [&sides.first, &sides.second].iter().any(|side| !matches!(side, style::values::specified::text::TextOverflowSide::Clip)) && clips_lines(style)
}
// …which what goes past it shows past where its overflow along its lines is visible.
pub(crate) fn clips_lines(style: &ComputedValues) -> bool {
    use style::computed_values::overflow_x::T as Overflow;
    let own = style.get_box();
    let along = if style.writing_mode.is_vertical() { own.overflow_y } else { own.overflow_x };
    along != Overflow::Visible
}

// Whether a box of this style is a LEGACY `-webkit-box` / `-webkit-inline-box`, laid out as a flex container by the
// `-webkit-box-*` properties in place of flexbox's own (`FlexPlan::of`, `Walk::flex`). The Compat Standard maps them onto
// flexbox (§3.4.4, §3.4.5) and says itself that this "is known to not be web compatible"; Chrome and Firefox agree on
// what is: the orient and direction for the axis, `-webkit-box-pack` / `-webkit-box-align` for the alignment (no item's
// `align-self`), `-webkit-box-flex` for both factors and no automatic minimum, `-webkit-box-ordinal-group` for the
// order, one line, the gaps — and its INLINE-LEVEL children no items of their own: they are not blockified, and each run
// of them is one anonymous item with the text around it. Where they part, this is Firefox's: an item's `flex-basis` is
// none (Chrome's sizes a `-webkit-box-flex` item from it), and the white space between two inline-blocks in a run is a
// space on its line (Chrome's drops it).
pub(crate) fn legacy_box(style: &ComputedValues) -> bool {
    matches!(style.get_box().clone_display().inside(), DisplayInside::WebkitBox)
}

// …and whether a child of one, of this style, is content of an anonymous item rather than an item: one of any
// box but a block-level one, a part of a table or of a ruby too, in flow.
pub(crate) fn legacy_inline_child(own: &ComputedValues) -> bool {
    let b = own.get_box();
    !matches!(b.clone_display().outside(), DisplayOutside::Block | DisplayOutside::None)
        && !matches!(b.clone_position(), Position::Absolute | Position::Fixed)
}

use crate::dom::{DEFAULT_OBJECT_SIZE, NaturalSize, NodeId, NodeKind, RealmArena, BEFORE, CHECKMARK, DETAILS_CONTENT, FIRST_LETTER, IMAGE, MARKER, PICKER};
use crate::content_images::{Contents, ImageBox, Item};
use crate::anchors::Toward;
use crate::style::StyleEngine;
use crate::geometry::flat_children;
use crate::layout::{BLOCK_CENTER, BLOCK_END, BLOCK_UNSAFE};
use crate::layout::{MATH_LINE, MATH_MAX, MATH_MIN, MATH_NEG, MATH_SCALE, MATH_SUM};
use crate::layout::{KEEPS_CARET_LINE, KEEPS_LINE_BOX, KEEPS_NO_LINE};
use crate::layout::{InlineBox, Input, Run, RunText, NO_MARKER, DISPLAY_BLOCK, DISPLAY_TEXT_BLOCK, RUN_ATOMIC, RUN_BR, RUN_CLOSE, RUN_FLOAT, RUN_OOF, RUN_OPEN, RUN_TEXT, RUN_WBR};

// A face the walk measures a run in, as the JS side resolves it for the family and the weight, slant and stretch: the
// layout's font handle and the metrics the model rules read off it (per em — ascent, descent, line gap, and the
// advance of a space, or the face's average where it has none).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Face {
    pub(crate) handle: i32,
    pub(crate) asc: f64,
    pub(crate) desc: f64,
    pub(crate) gap: f64,
    pub(crate) space: f64,
    // (…and its x-height, CSS's half an em where the face carries none)
    pub(crate) xh: f64,
    // …and whether a style's `font-optical-sizing` and `font-variation-settings` move it (`varied`): a variable font of an
    // `@font-face`'s, or a stack with one.
    pub(crate) varies: bool,
}

impl Face {
    // The face at the instance `font` sets it at, its text `size` px, scaled by its `font-size-adjust` (font.rs
    // `register_varied`), with the metrics it has there.
    pub(crate) fn varied(self, font: &style::properties::style_structs::Font, size: f32) -> Face {
        use style::computed_values::font_optical_sizing::T as OpticalSizing;
        let adjust = crate::font::Adjust::of(font);
        if !self.varies && adjust.is_none() {
            return self;
        }
        let size = (font.clone_font_optical_sizing() == OpticalSizing::Auto).then_some(size);
        let settings: Vec<crate::font::Axis> = font.font_variation_settings.0.iter().map(|v| (skrifa::Tag::from_u32(v.tag.0), v.value)).collect();
        let handle = crate::font::register_varied(self.handle, size, &settings, adjust);
        let own = crate::font::with_font(handle, crate::font::FontMetrics::varied_overrides).flatten();
        own.and_then(|overrides| crate::walk_ops::measuring_face((handle, overrides))).unwrap_or_else(|| self.scaled(handle))
    }
    // …the face `handle` made of it, whose figures are its own at another size.
    fn scaled(self, handle: i32) -> Face {
        let k = crate::font::scale_from(self.handle, handle);
        Face { handle, asc: self.asc * k, desc: self.desc * k, gap: self.gap * k, space: self.space * k, xh: self.xh * k, varies: self.varies }
    }
    // …as a run of `style` is set in it: there, setting the capitals `font` asks for (`font-variant-caps`) and drawing the
    // bold and slant it synthesizes (`font-synthesis`): a handle of its own, its vertical metrics and its space the face's
    // — a space is caseless, never a capital, and a synthesized bold or slant moves no glyph's advance — but where its
    // characters stand upright in a vertical line, and its advances are down it.
    pub(crate) fn setting(self, style: &ComputedValues) -> Face {
        let font = style.get_font();
        let face = self.varied(font, font.font_size.computed_size().px());
        let handle = crate::font::register_setting(face.handle, crate::font::Caps::of(font), crate::font::Synthesis::wanted(font));
        if !style.writing_mode.is_upright() {
            return Face { handle, ..face };
        }
        let handle = crate::font::register_upright(handle);
        let space = crate::font::with_font(handle, |fm| fm.measure_run(&[0x20], 1.0, 0.0, 0.0, 0.0, 0.0, 0.0));
        Face { handle, space: space.unwrap_or(face.space), ..face }
    }
}

// Whether two answers for a face are the same face, to the bit: its handle (a `size-adjust` is a handle of its own) and
// its metrics.
fn same_face(a: Option<Face>, b: Option<Face>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.handle == b.handle
                && [a.asc, a.desc, a.gap, a.space, a.xh].iter().zip([b.asc, b.desc, b.gap, b.space, b.xh]).all(|(x, y)| x.to_bits() == y.to_bits())
        }
        _ => false,
    }
}

// Which face: the family list as the computed value serializes it, and its weight, slant and stretch.
pub(crate) type FaceKey = (String, crate::font_faces::Styling);

// A `@font-palette-values` rule: its name, the families it is for, in lower case, and what it says.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaletteRule {
    pub(crate) name: String,
    pub(crate) families: Vec<String>,
    pub(crate) palette: Palette,
}

// The faces a realm has been told of — ONE table, which the walk and the style engine's font metrics (`ex`, `ch`, `lh`) both
// read — and the ones asked for and not told: the walk's, which it names by declining with `Outcome::NeedsFaces` for the
// caller to resolve and walk again (or, its guess of each told as guessed, stands: `guesses`), and the style engine's,
// which a walk names as well and whose styles are computed again once they are told (`learn`). None is a face the
// family does not resolve to.
#[derive(Default, Debug)]
pub(crate) struct Faces {
    known: HashMap<FaceKey, Option<Face>>,
    pub(crate) missing: Vec<FaceKey>,
    // …and of those the walk named, the ones it went on with a GUESS of (`for_walk`): the face another realm of the thread
    // was told for the key last as far into its font loads (`TOLD_LAST`). A guess is never a face the realm was told — it
    // is told every key it named all the same, as one it did not guess is — but a walk that guessed every face it named,
    // each told as it was guessed, is the walk it would have been told first: what a new document of a page whose faces
    // a document before it resolved is spared walking twice (each document is a realm of its own, and learns its faces
    // afresh).
    guesses: Vec<(FaceKey, Face)>,
    metrics_missing: Vec<FaceKey>,
    // …and the faces it DID compute a metric from: what has to be asked for again, and its styles computed again, once
    // what they resolve by moves (`at_generation`).
    metrics_used: Vec<FaceKey>,
    // …and what each of those was before it was asked for again: told the same face, nothing it computed changes, and
    // nothing is restyled — the generation moves on every style sheet change, and a restyle of everything costs the
    // transitions their before-change styles.
    prior: HashMap<FaceKey, Option<Face>>,
    // The generation the faces were resolved at (font_resolve.rs `generation`: the rules, the FontFaceSet and the downloads
    // a family resolves by).
    generation: u64,
    // The face the root element's line height was computed from, and whether it was a stand-in for one not told yet.
    // The engine computes it on every restyle of the root whose font may have moved, for `rlh`, which hardly any page
    // reads: noted as any other metric, the root's face would cost every page a restyle of everything once its first
    // walk told it. So it is held here instead, and noted only once a style reads it (`root_line_read`); told, it is the
    // root's line height to compute again all the same (`learn`).
    root_line: Option<(FaceKey, bool)>,
    // …and the `normal` line heights asked while the root is restyled (`styling_root`), sorted when it is done
    // (`styled_root`): the root's own one held, every other — a unit's of its pseudo-elements, a `font-size` in `lh`
    // of its own, by the initial font — noted as `for_metrics` notes them.
    root_asks: Option<Vec<(FaceKey, bool)>>,
    // The document's `@font-palette-values` rules (style.rs `font_rules`), which its text is painted by.
    pub(crate) palettes: Vec<PaletteRule>,
}

// What telling a face (`Faces::learn`) leaves owing: the realm's styles computed again, and the root element's line
// height — the one `rlh` resolves against, which no restyle of a root whose font did not change computes again.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Told {
    pub(crate) restyle: bool,
    pub(crate) root_line: bool,
}

// A realm's faces, held by its arena and shared with its style engine's font metrics, which ask from inside a style
// traversal with no scope to find the arena by. The REALM's and nothing wider: a table keyed by realm id alone was one
// every isolate shared, so a second session's realm 1 found the first one's faces known and never fetched its web fonts.
#[derive(Default, Clone, Debug)]
pub(crate) struct SharedFaces(std::sync::Arc<std::sync::Mutex<Faces>>);
impl SharedFaces {
    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut Faces) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

// A style's face key: its family list as it serializes, and its weight, slant and stretch.
pub(crate) fn face_key(f: &style::properties::style_structs::Font) -> FaceKey {
    use style_traits::ToCss;
    (f.font_family.to_css_string(), styling_of(f))
}
fn styling_of(f: &style::properties::style_structs::Font) -> crate::font_faces::Styling {
    use crate::font_faces::{Slant, Styling};
    let stretch = f64::from(f.font_stretch.to_percentage().0) * 100.0;
    Styling::of(f64::from(f.font_weight.value()), Slant::of(f.font_style), stretch)
}

// The face each key was told last in any realm of the thread — whose face handles (font.rs) its realms share — as far
// into the realm's font loads (font_resolve.rs `loads`): what a walk guesses a face not told yet by (`Faces::for_walk`).
// A document's first pass is told the fallback of a face whose download is under way, its passes after the download
// landed the face itself, and a document of the same page after it is told the same at the same point. None that loads a
// member as a character asks for it (font.rs `asks_for_its_realm`): measuring with it asks THAT realm for the member, so
// a walk of another realm's that guessed it would have one realm load a face for the text of another (CSS Fonts 4 §4.5).
// (…each key's last only, and no more of them than `TOLD_KEPT`: a thread that runs page after page of fonts of their
// own starts again past that, as a guess is only ever what spares a walk)
thread_local! {
    static TOLD_LAST: RefCell<HashMap<(FaceKey, u32), Face>> = RefCell::new(HashMap::new());
}
const TOLD_KEPT: usize = 4096;
// How many faces a walk has at hand (`Walk::last_faces`).
const LAST_FACES: usize = 4;

impl Faces {
    // A face resolved (font_resolve.rs `teach`) — and whether the style engine had asked for it and computed with a stand-in, for
    // its styles to be computed again.
    pub(crate) fn learn(&mut self, key: FaceKey, face: Option<Face>) -> Told {
        let asked = self.metrics_missing.iter().position(|k| *k == key).map(|at| self.metrics_missing.remove(at)).is_some();
        let unchanged = self.prior.remove(&key).is_some_and(|was| same_face(was, face));
        // (…what was computed from it standing, and with it that it is to be asked for again)
        if asked && unchanged {
            self.note(&key, false);
        }
        // (…no stand-in from here on: the caller computes the line height again with it, unless the root declares one by now)
        let root_line = self.root_line.as_mut().filter(|(k, _)| *k == key).map(|(_, stood_in)| *stood_in = false).is_some();
        let realm_bound = |f: &Face| crate::font::with_font(f.handle, crate::font::FontMetrics::asks_for_its_realm).unwrap_or(false);
        if let Some(face) = face.filter(|f| !realm_bound(f)) {
            TOLD_LAST.with_borrow_mut(|told| {
                if told.len() >= TOLD_KEPT {
                    told.clear();
                }
                told.insert((key.clone(), crate::font_resolve::loads(self.generation)), face);
            });
        }
        self.known.insert(key, face);
        Told { restyle: asked && !unchanged, root_line }
    }
    // The face the style engine's font metrics are read from: its own where it is known, else None — noted, where it has
    // not been asked for yet, for the next walk to name.
    pub(crate) fn for_metrics(&mut self, key: FaceKey) -> Option<Face> {
        match self.known.get(&key) {
            Some(face) => {
                if !self.metrics_used.contains(&key) {
                    self.metrics_used.push(key);
                }
                *face
            }
            None => {
                if !self.metrics_missing.contains(&key) {
                    self.metrics_missing.push(key);
                }
                None
            }
        }
    }
    // The face a style's text was laid out with, as the walk was told it — None where it was told none, or not asked:
    // what the painter draws that text in (paint.rs), asking for nothing.
    pub(crate) fn laid_out(&self, key: &FaceKey) -> Option<Face> {
        self.known.get(key).copied().flatten()
    }
    // The handle of a face of `font` (`Face::setting`) as its text is painted: in the colours its `font-palette` has it in (CSS
    // Fonts 4 §9.1), a name's those of the last rule of that name for the family a face is one of (§9.2, "the last one in
    // document order wins, and all preceding ones are ignored" — Chrome's; Firefox puts them together).
    pub(crate) fn painted(&self, font: &style::properties::style_structs::Font, face: Face) -> i32 {
        use style::values::computed::font::FontPalette;
        let asked = &font.font_palette;
        if *asked == FontPalette::normal() {
            return face.handle;
        }
        let keyword = [(FontPalette::light(), Base::Light), (FontPalette::dark(), Base::Dark)].into_iter().find(|(keyword, _)| keyword == asked).map(|(_, base)| base);
        let name = style_traits::ToCss::to_css_string(asked);
        crate::font::register_palette(face.handle, &|family| match keyword {
            Some(base) => Some(Palette::plain(base)),
            None => self.palettes.iter().rfind(|rule| rule.name == name && family.is_some_and(|family| rule.families.iter().any(|f| f == family))).map(|rule| rule.palette.clone()),
        })
    }
    // The face the walk measures with (`Walk::face`) — where it has not been told, noted for the walk to name, and guessed
    // where another realm of the thread was told it (`guesses`), else None.
    fn for_walk(&mut self, key: FaceKey) -> Option<Option<Face>> {
        if let Some(&face) = self.known.get(&key) {
            return Some(face);
        }
        if let Some((_, guess)) = self.guesses.iter().find(|(k, _)| *k == key) {
            return Some(Some(*guess));
        }
        if self.missing.contains(&key) {
            return None;
        }
        self.missing.push(key.clone());
        let at = (key.clone(), crate::font_resolve::loads(self.generation));
        let guess = TOLD_LAST.with_borrow(|told| told.get(&at).copied())?;
        self.guesses.push((key, guess));
        Some(Some(guess))
    }
    // A walk begins: nothing named, nothing guessed.
    fn walking(&mut self) {
        self.missing.clear();
        self.guesses.clear();
    }
    // Whether the walk went on with a guess of a face (`for_walk`)…
    pub(crate) fn guessed(&self) -> bool {
        !self.guesses.is_empty()
    }
    // …and, those faces told, whether every one was told as it was guessed: the walk the one it would have been told first.
    pub(crate) fn told_as_guessed(&self) -> bool {
        self.guesses.iter().all(|(key, guess)| self.known.get(key).is_some_and(|&told| same_face(told, Some(*guess))))
    }
    // Whether the walk has to be walked again once what it named is told: a face it named that it had no guess of, or one
    // the style engine computed a font metric with a stand-in for — told, whatever its guess was, what the styles were
    // computed from moves.
    fn walk_again(&self) -> bool {
        !self.metrics_missing.is_empty() || self.missing.len() > self.guesses.len()
    }
    // The face a `normal` line height is read from (style_fonts.rs): as `for_metrics`, but while the root element is
    // restyled, when it is put by until the restyle is done (`styled_root`).
    pub(crate) fn for_line_height(&mut self, key: FaceKey) -> Option<Face> {
        let face = self.known.get(&key).copied();
        match &mut self.root_asks {
            None => return self.for_metrics(key),
            Some(asks) => match asks.iter_mut().find(|(k, _)| *k == key) {
                Some(asked) => asked.1 = face.is_none(),
                None => asks.push((key, face.is_none())),
            },
        }
        face.flatten()
    }
    // The root element's restyle begins…
    pub(crate) fn styling_root(&mut self) {
        self.root_asks = Some(Vec::new());
    }
    // …and is done, its font's face `own` (None where it has no style), and whether a style of it — its own or a
    // pseudo-element's — computed a font metric (`read`). A restyle of a root whose font did not change asks nothing of
    // its own, and the line height it was computed from stays the one before.
    pub(crate) fn styled_root(&mut self, own: Option<FaceKey>, read: bool) {
        for (key, stood_in) in self.root_asks.take().unwrap_or_default() {
            if own.as_ref() == Some(&key) {
                if read {
                    self.note(&key, stood_in);
                }
                self.root_line = Some((key, stood_in));
            } else {
                self.note(&key, stood_in);
            }
        }
    }
    // A style read the line height the root's restyle computed — an `rlh`: its face noted as `for_metrics` notes it, a
    // stand-in's to be told, and one told to be asked again when what it resolves by moves. (…and held on: told, it is
    // still the root's line height to compute again)
    pub(crate) fn root_line_read(&mut self) {
        if let Some((key, stood_in)) = self.root_line.clone() {
            self.note(&key, stood_in);
        }
    }
    fn note(&mut self, key: &FaceKey, stood_in: bool) {
        let noted = if stood_in { &mut self.metrics_missing } else { &mut self.metrics_used };
        if !noted.contains(key) {
            noted.push(key.clone());
        }
    }
    // The faces the style engine asked for and has not been told of (font_resolve.rs `teach_style_faces` tells them).
    pub(crate) fn metrics_missing(&self) -> &[FaceKey] {
        &self.metrics_missing
    }
    // Forget every face once what they resolve by has moved — and ask again for each one the style engine computed a
    // metric from: a face whose `size-adjust` or source changed would otherwise go on giving the `ch` / `ex` of the old
    // one, since nothing computed from it is computed again until it is told (`learn`, then a restyle).
    pub(crate) fn at_generation(&mut self, generation: u64) {
        if self.generation != generation {
            for key in std::mem::take(&mut self.metrics_used) {
                if let Some(&was) = self.known.get(&key) {
                    self.prior.insert(key.clone(), was);
                }
                if !self.metrics_missing.contains(&key) {
                    self.metrics_missing.push(key);
                }
            }
            // (…a face the root's line height was computed from is no longer one it knows: a stand-in, as of now)
            if let Some(held) = &mut self.root_line {
                held.1 = true;
            }
            self.known.clear();
            self.generation = generation;
        }
    }
}

// What a walk hands the layout pass: its records, its runs and their texts, and the math table its programs are in.
pub(crate) struct Built {
    pub(crate) inputs: Vec<Input>,
    pub(crate) runs: Vec<Run>,
    pub(crate) run_texts: Vec<RunText>,
    pub(crate) inlines: Vec<InlineBox>,
    pub(crate) grids: Vec<f64>,
    // …and the element each inline table entry is of, by nid.
    pub(crate) inline_nids: Vec<f64>,
    // …and what each record's subtree was (`Extent`), the subtrees spliced back from the last pass rather than walked
    // (`Splice`), and the layout epoch the walk began at (`RealmArena::begin_layout_walk`) — for `walk_reuse`.
    pub(crate) extents: Vec<Extent>,
    pub(crate) spliced: Vec<Splice>,
    pub(crate) walked: u64,
    // …and what a painter and the text geometry need of each TEXT run, beside its text (`PaintMark`), in run order — a
    // run spliced back from the last pass with the mark it had there.
    pub(crate) paint: Vec<PaintMark>,
    // …and the tree-order texts it drew (counters.rs), where it drew any: what a subtree it splices back next time is held
    // to (`Walk::splice`).
    pub(crate) counted: Option<Rc<crate::counters::Counted>>,
}
// A text run as a painter draws it: its run index, its baseline shift, its font's content box (its ascent and height,
// `FontInfo`), and the element each part of it was written in (`[(offset, nid)]`) — or whose `::placeholder` it is, for
// a control showing its placeholder (`control_text`) — and what each part of its text IS (`Source`), which a caret from a
// point maps a place in it back to.
#[derive(Clone)]
pub(crate) struct PaintMark {
    pub(crate) run: usize,
    pub(crate) shift: f64,
    pub(crate) content: [f64; 2],
    // (…shared, so a pass splicing the run back from the last carries them on for a count, not a copy)
    pub(crate) owners: std::rc::Rc<[(u32, f64)]>,
    pub(crate) sources: std::rc::Rc<[Source]>,
    pub(crate) placeholder: bool,
    pub(crate) first: Option<std::rc::Rc<FirstMark>>,
}
// …and what a `::first-line` makes of the run, of those two and of its text — none where it is as on any line — on the first
// line, where it styles its font or its case.
pub(crate) struct FirstMark {
    run: Run,
    shift: f64,
    content: [f64; 2],
    text: crate::layout::RunText,
}
impl PaintMark {
    // What the run is on the first line, where that is the line of `piece`.
    fn first_of(&self, piece: &crate::layout::TextRow) -> Option<&FirstMark> {
        self.first.as_deref().filter(|_| piece[10] as u8 & crate::layout::ON_FIRST_LINE != 0)
    }
    // How far the run's glyphs are raised there,
    pub(crate) fn shift_of(&self, piece: &crate::layout::TextRow) -> f64 {
        self.first_of(piece).map_or(self.shift, |first| first.shift)
    }
    // …and where across its line, in the frame of the piece, the run's content box starts there, and how tall it is.
    pub(crate) fn band_of(&self, piece: &crate::layout::TextRow) -> [f64; 2] {
        let [ascent, h] = self.first_of(piece).map_or(self.content, |first| first.content);
        [crate::layout::text_row_top(piece, self.shift_of(piece) + ascent, h), h]
    }
}
// The mark of run `run` among `marks`, which are in run order.
pub(crate) fn mark_of(marks: &[PaintMark], run: usize) -> Option<&PaintMark> {
    marks.binary_search_by_key(&run, |m| m.run).ok().map(|k| &marks[k])
}
// The run of a piece as its line has it: one of `runs`, or what a `::first-line` makes of it.
pub(crate) fn run_of<'a>(marks: &'a [PaintMark], runs: &'a [Run], piece: &crate::layout::TextRow) -> Option<&'a Run> {
    first_mark(marks, piece).map(|first| &first.run).or_else(|| runs.get(piece[0] as usize))
}
// …and that run's text, of `texts`.
pub(crate) fn text_of<'a>(marks: &'a [PaintMark], texts: &'a [crate::layout::RunText], piece: &crate::layout::TextRow) -> &'a [u16] {
    first_mark(marks, piece).and_then(|first| first.text.as_deref()).or_else(|| texts.get(piece[0] as usize)?.as_deref()).unwrap_or_default()
}
fn first_mark<'a>(marks: &'a [PaintMark], piece: &crate::layout::TextRow) -> Option<&'a FirstMark> {
    let styled = piece[10] as u8 & crate::layout::ON_FIRST_LINE != 0;
    styled.then(|| mark_of(marks, piece[0] as usize)?.first_of(piece)).flatten()
}
// Where a part of a run's text, from its `offset` in the run on, came from: a text node's data — less what the walk took
// out of it (`STRIPPED_CR_FF`, `STRIPPED_SHY`) — or a form control's shown value (`CONTROL_VALUE`), `node` the control.
// …and which of that data it is, `start..end`: all of it, but of a text a `::first-letter` is taken out of.
#[derive(Clone)]
pub(crate) struct Source {
    pub(crate) offset: u32,
    pub(crate) node: NodeId,
    pub(crate) start: u32,
    pub(crate) end: u32,
    pub(crate) flags: u8,
    // (…where in what was taken of it each unit of the run is from, where its case has another number of them: `casing::Cased`)
    pub(crate) cased_from: Option<Rc<[u32]>>,
}
impl Source {
    fn whole(node: NodeId, flags: u8) -> Source {
        Source { offset: 0, node, start: 0, end: u32::MAX, flags, cased_from: None }
    }
}
pub(crate) const STRIPPED_CR_FF: u8 = 1;
pub(crate) const STRIPPED_SHY: u8 = 2;
pub(crate) const CONTROL_VALUE: u8 = 4;

// What the walk knows of a record beyond the record: where the run, grid and inline streams stood as it went in, and —
// for one a subtree was walked from — where its records and streams ended when the walk returned from it; for a block
// child of a block container, what its walk read from outside it (`Ctx`), which a splice shares. A subtree emits all it emits
// between its root going in and the walk returning from it.
// …and what the geometry asks of its box that no layout reads (`Traits`).
#[derive(Clone)]
pub(crate) struct Extent {
    pub(crate) start: [usize; 3],
    pub(crate) end: Option<[usize; 4]>,
    pub(crate) ctx: Option<Rc<Ctx>>,
    pub(crate) traits: Traits,
}

// What the geometry asks of every box's style, read once as its record goes in — a box's own then (`layout::Box`), where a
// look-up of its style for each cost a page that measures its overflow a twentieth of its layout: its computed `position`
// and the `TRAIT_*` it has. (…no change of one goes without a walk of its record: each is a change of its style's
// that `layout_relevant_change` has it stamped for)
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Traits {
    pub(crate) position: u8,
    pub(crate) flags: u8,
}
impl Traits {
    fn of(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> Traits {
        use crate::layout::{TRAIT_LEFT_OUT, TRAIT_NO_MARGINS, TRAIT_ORDERS, TRAIT_SKIPS, TRAIT_SNAPS, TRAIT_TRANSFORMS};
        let b = style.get_box();
        let foreign = arena.get(id).is_some_and(crate::svg_geometry::is_foreign_object);
        let mut flags = 0;
        if foreign || crate::geometry::has_transform(b) {
            flags |= TRAIT_TRANSFORMS;
        }
        if !crate::geometry::margin_box_applies(arena, id, style) {
            flags |= TRAIT_NO_MARGINS;
        }
        if crate::content_visibility::skips(arena, id, style) {
            flags |= TRAIT_SKIPS;
            if crate::content_visibility::leaves_out(arena, id, style) {
                flags |= TRAIT_LEFT_OUT;
            }
        }
        if matches!(b.clone_display().inside(), DisplayInside::Flex | DisplayInside::Grid | DisplayInside::WebkitBox) {
            flags |= TRAIT_ORDERS;
        }
        if crate::scroll_snap::declares(b) {
            flags |= TRAIT_SNAPS;
        }
        Traits { position: position_code(b.clone_position()), flags }
    }
}

// What the walk of a container's child box (`Part`) reads from outside the child's subtree, which splicing it back from
// the last pass needs to be what it was (`Walk::splice`): whether it is a multi-column container's (what a
// `column-span: all` box in it spans), the parent's direction,
// its writing mode (whether the child, of a `writing-mode` of its own, is an orthogonal flow in it), and the one a
// flow-relative `float` / `clear` of its own is read in (`flow_relative_rtl`: no box between is its parent — an
// anonymous cell's is the row's, a `display: contents` element's is none), whether it makes its children items, each of
// a context of its own, though it skips them and lays them out as blocks (`establishes_bfc`), the kind of box its
// record is (whether a table sizes itself, `self_sizes`), what the child is to it, the viewport (a fixed box's
// containing block) and the flow it has, the principal one, and the root font size (an `<svg>`'s em attributes).
#[derive(PartialEq)]
pub(crate) struct Ctx {
    columned: bool,
    parent_rtl: bool,
    parent_wm: u8,
    flow_rtl: bool,
    items: bool,
    parent_display: u8,
    part: Part,
    basis: [u64; 2],
    principal: Flow,
    root_font_size: u64,
    firsts: Firsts,
}
// What the first line walked next takes of a `::first-line` and a `::first-letter`: those of the block it is in, or of a block
// that one is the first box of (CSS Pseudo-Elements 4 §2.1.1, §2.2).
#[derive(Clone, Default, PartialEq)]
struct Firsts {
    line: Option<FirstLine>,
    letter: Option<FirstLetter>,
}
impl Firsts {
    fn any(&self) -> bool {
        self.line.is_some() || self.letter.is_some()
    }
}
// A block's `::first-letter`: the block, and the style the engine gives the pseudo-element.
#[derive(Clone)]
struct FirstLetter {
    block: NodeId,
    pseudo: Arc<ComputedValues>,
}
impl PartialEq for FirstLetter {
    fn eq(&self, other: &Self) -> bool {
        self.block == other.block && Arc::ptr_eq(&self.pseudo, &other.pseudo)
    }
}
// …and the text node that holds it on the line, as `Walk::find_letter` found it.
struct Lettered {
    of: FirstLetter,
    text: NodeId,
    range: std::ops::Range<usize>,
}
// …and what it has found so far: the text node with a letter, and the first before it with punctuation alone.
#[derive(Default)]
struct LetterSearch {
    punctuation: Option<(NodeId, std::ops::Range<usize>)>,
    found: Option<(NodeId, std::ops::Range<usize>)>,
}
// What a `::first-line` makes of a block's first line — the block's own, or that of a block it is the first box in: the
// style the engine gives the pseudo-element, and the one the root inline box of the line has by it, which inherits from
// the block the line is in (CSS Pseudo-Elements 4 §2.1.3).
#[derive(Clone)]
struct FirstLine {
    pseudo: Arc<ComputedValues>,
    root: Arc<ComputedValues>,
}
// (…as a box in the block reads it from outside, whose own root it makes)
impl PartialEq for FirstLine {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.pseudo, &other.pseudo)
    }
}
// …as the gather of its lines reads it: that style, and each inline box's, which inherits from its parent's.
struct FirstStyles {
    root: Arc<ComputedValues>,
    boxes: FxHashMap<NodeId, Arc<ComputedValues>>,
}
// What a child box is to its container, and what its walk reads of the container as that: a block in its flow, a float,
// or an atomic inline on its lines; a flex item; a grid item, with its container's `justify-items` and `align-items` and
// whether the container's inline axis starts at the right (`grid_self`); or a table cell, with the borders it collapses to
// with its neighbours, where it does (`Walk::collapse`).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Part {
    Flow,
    FlexItem,
    GridItem([u8; 3]),
    Cell(Option<[u64; 4]>),
}

// A subtree spliced back: the record it went in at, the record it was at in the last pass, and how many records it holds.
#[derive(Clone, Copy)]
pub(crate) struct Splice {
    pub(crate) at: usize,
    pub(crate) was: usize,
    pub(crate) n: usize,
}

// The last kept pass (`walk_reuse`) as a walk splices from it and `walk_reuse` holds the next against it: its streams
// as the walk built them — before the layout wrote into its records — what it knew of each record, each element's
// record by nid, where each record's subtree ends, the chunk each was the root of (0: none), which subtrees can be spliced
// (none whose out-of-flow box names a containing block outside it), and the epoch it was walked at.
pub(crate) struct Prior {
    pub(crate) inputs: Vec<Input>,
    pub(crate) runs: Vec<Run>,
    pub(crate) run_texts: Vec<RunText>,
    pub(crate) grids: Vec<f64>,
    pub(crate) inlines: Vec<InlineBox>,
    pub(crate) extents: Vec<Extent>,
    pub(crate) inline_nids: Vec<f64>,
    pub(crate) by_nid: FxHashMap<u64, usize>,
    pub(crate) ends: Vec<usize>,
    pub(crate) ids: Vec<u32>,
    pub(crate) reach: Vec<crate::walk_reuse::Reach>,
    pub(crate) walked: u64,
    // …and the marks of its text runs (`PaintMark`, in run order), and the tree-order texts it drew (`Built::counted`).
    pub(crate) paint: Vec<PaintMark>,
    pub(crate) counted: Option<Rc<crate::counters::Counted>>,
}

// The pass root's containing block, which a percentage in the ROOT's own record resolves against: the viewport, for the
// page's root element.
#[derive(Clone, Copy)]
pub(crate) struct Basis {
    pub(crate) w: f64,
    pub(crate) h: f64,
}
impl Basis {
    // …in the frame of writing mode `wm`: its inline size `w`, its block size `h`.
    fn in_frame(self, wm: u8) -> Basis {
        if crate::writing_modes::is_vertical(wm) { Basis { w: self.h, h: self.w } } else { self }
    }
}

pub(crate) enum Outcome {
    Built(Built),
    Declined(&'static str),
    NeedsFaces,
    // …and the generated boxes that render with no slot made for them yet — each as its element's nid and 0 for
    // `::before`, 1 for `::after` — for the op to make (`RealmArena::link_generated`) and walk again.
    NeedsBoxes(Vec<Unlinked>),
}

// The programs a pass's records name (`[length, op, a, b, …]` at each one's offset), each once — the REALM's, kept
// from pass to pass so a program keeps its offset: an offset then names one program for good, which is what lets a
// record be held against the last pass's by its offsets alone, and a measure be keyed on one (`walk_reuse`). Built
// afresh per pass, `min(50%, 100px)` edited to `min(50%, 120px)` sat at the same offset with other constants, and the
// width measured for the first was put back for the second.
#[derive(Default)]
pub(crate) struct MathTable {
    pub(crate) values: Vec<f64>,
    index: HashMap<Vec<u64>, u32>,
}

// The direction the ROOT element USES — the principal writing mode's (CSS Writing Modes 3 §8): its `<body>` child's where
// it has one, else its own. `<body dir=rtl>` in an ltr document lays the body out from the right, and scrolls the
// viewport from there (Chrome and Firefox alike); the root's COMPUTED `direction`, which `getComputedStyle` reports, is
// its own either way.
pub(crate) fn principal_rtl(arena: &RealmArena, root: NodeId) -> bool {
    principal_style(arena, root).is_some_and(|s| !s.writing_mode.is_bidi_ltr())
}
// …and its writing mode (writing_modes.rs `WM_*`), the initial containing block's: the frame the root is laid out in.
pub(crate) fn principal_wm(arena: &RealmArena, root: NodeId) -> u8 {
    principal_style(arena, root).map_or(crate::writing_modes::WM_HORIZONTAL_TB, |s| crate::writing_modes::wm_of(&s))
}
// …and the edges the initial containing block STARTS at, `[left, top]` (each true for that edge, false for the far one),
// which is where the root then sits: its block start and its inline start, from the principal writing mode's sides
// (Chrome puts a `vertical-rl` html against the right edge, a `vertical-lr` one with `dir=rtl` against the left: in a
// vertical mode the horizontal axis is the block axis, which `direction` has no say in).
pub(crate) fn principal_starts(arena: &RealmArena, root: NodeId) -> [bool; 2] {
    principal_style(arena, root).map_or([true; 2], |s| starts_of(&s))
}
// …and those a box of `style` starts its flow at, its block start's and its inline start's.
pub(crate) fn starts_of(style: &ComputedValues) -> [bool; 2] {
    let [block_start, _, inline_start, _] = flow_sides(style);
    [block_start != Side::Right && inline_start != Side::Right, block_start != Side::Bottom && inline_start != Side::Bottom]
}
pub(crate) fn principal_style(arena: &RealmArena, root: NodeId) -> Option<Arc<ComputedValues>> {
    let body = arena.get(root).filter(|r| r.is_html_named("html")).and_then(|r| {
        r.children.iter().copied().find(|&c| arena.get(c).is_some_and(|n| matches!(n.rendering_tag(), "body" | "frameset")))
    });
    crate::style::primary_style(arena, body.unwrap_or(root))
}

// A computed `position` as a box answers it (`layout::Box::position`).
pub(crate) fn position_code(position: Position) -> u8 {
    match position {
        Position::Static => crate::layout::POSITION_STATIC,
        Position::Relative => crate::layout::POSITION_RELATIVE,
        Position::Absolute => crate::layout::POSITION_ABSOLUTE,
        Position::Fixed => crate::layout::POSITION_FIXED,
        Position::Sticky => crate::layout::POSITION_STICKY,
    }
}

// (…its text runs each keeping what a painter draws them by and the text geometry reads them by — `PaintMark`)
// (…`faces` locked for no longer than a look at them: a style the walk has the engine compute — a `::placeholder`'s —
// asks them for its `ex` or `lh` as it is computed)
pub(crate) fn build(arena: &RealmArena, engine: Option<&StyleEngine>, root: NodeId, basis: Basis, faces: &SharedFaces, maths: &mut MathTable, prior: Option<&Prior>) -> Outcome {
    faces.with(Faces::walking);
    let walked = arena.begin_layout_walk();
    let texts = typed_arena::Arena::new();
    let generated = Generated { arena, engine, root, walked, texts: &texts, state: Default::default() };
    let principal = principal_style(arena, root);
    if principal.as_ref().is_some_and(|s| s.writing_mode.is_vertical()) {
        arena.vertical_seen.set(true);
    }
    let doc = arena.shadow_including_root(root);
    let mut walk = Walk {
        arena,
        engine,
        generated: &generated,
        faces,
        last_faces: Vec::with_capacity(LAST_FACES),
        basis,
        principal,
        inputs: Vec::new(),
        runs: Vec::new(),
        run_texts: Vec::new(),
        paint: Vec::new(),
        grids: Vec::new(),
        maths: &mut maths.values,
        math_index: &mut maths.index,
        inlines: Vec::new(),
        entries: Vec::new(),
        rec_index: FxHashMap::default(),
        root,
        columned: false,
        entry_el: Vec::new(),
        inline_nids: Vec::new(),
        inline_of: FxHashMap::default(),
        inline_cbs: Vec::new(),
        collapse: FxHashMap::default(),
        extents: Vec::new(),
        prior,
        spliced: Vec::new(),
        ruby_segment: None,
        ruby_merged: Vec::new(),
        ruby_marks: [0.0; 2],
        root_font_size: None,
        firsts: Firsts::default(),
        hoists: None,
        floats_of_ruby: Vec::new(),
        hoisted: Vec::new(),
        holds_block: RefCell::new(FxHashMap::default()),
        counted_moved: None,
        quirky_lines: arena.is_document(doc) && arena.document_states.mode(doc) != 0,
        quirks: arena.document_mode(Some(doc)).0,
        logical: RefCell::new(FxHashMap::default()),
    };
    let done = walk.root(root).and_then(|()| walk.resolve_inline_cbs());
    // (…the generated boxes it met that render with no node to name them by: made, and the pass walked again)
    let unlinked = std::mem::take(&mut generated.state.borrow_mut().unlinked);
    if !unlinked.is_empty() {
        return Outcome::NeedsBoxes(unlinked);
    }
    // (…and the faces the style engine computed a font metric with a stand-in for, which it computes again once told)
    if let Some(engine) = engine {
        engine.note_root_line_read(arena);
    }
    let needs_faces = faces.with(|faces| {
        let again = faces.walk_again();
        for key in faces.metrics_missing.clone() {
            if !faces.missing.contains(&key) {
                faces.missing.push(key);
            }
        }
        again
    });
    if needs_faces {
        return Outcome::NeedsFaces;
    }
    // (…and the marker styles of the items no longer in a document forgotten)
    arena.marker_styles.borrow_mut().retain(|&item, _| arena.is_connected(item));
    match done {
        Ok(()) => Outcome::Built(Built {
            inputs: walk.inputs,
            runs: walk.runs,
            run_texts: walk.run_texts,
            paint: walk.paint,
            inlines: walk.inlines,
            grids: walk.grids,
            inline_nids: walk.inline_nids,
            extents: walk.extents,
            spliced: walk.spliced,
            walked,
            counted: generated.state.borrow().counted.clone(),
        }),
        Err(why) => Outcome::Declined(why),
    }
}

type Step = Result<(), &'static str>;

// A pass's GENERATED CONTENT: each `::before` / `::after` box that renders, and each list item's `::marker` box, the
// element it is of, and the text its `content` (a marker's `list-style-type`) makes of the style engine's value. The
// box is a slot of its own, made the first time it renders (`RealmArena::link_generated`), so the record names a node
// the geometry keeps; its text is the one node the walk makes itself, since no tree holds one — an id of its own
// generation, which no arena node has. A text that reads the tree around it — a counter, the quote depth — is the
// tree-order pass's (counters.rs), asked of once per walk and only by a walk that meets one.
//
// An element's boxes are resolved the first time the walk asks for its children (`boxes_of`, from `push_children`) —
// never for a subtree the walk does not enter — and a box that renders with no slot made for it is noted then, for the
// pass to make once the walk is done and walk again (`Outcome::NeedsBoxes`).
struct Generated<'a> {
    arena: &'a RealmArena,
    engine: Option<&'a StyleEngine>,
    // (…the pass root, and the epoch the walk began at: what the tree-order texts are made over, and stand for)
    root: NodeId,
    walked: u64,
    // (…the texts' home, which hands out references for as long as the walk runs)
    texts: &'a typed_arena::Arena<crate::dom::NodeData>,
    state: std::cell::RefCell<GeneratedState<'a>>,
}
pub(crate) type Unlinked = (NodeId, usize, usize);
#[derive(Default)]
struct GeneratedState<'a> {
    // Each element resolved so far that may have one (`may_generate`), with its rendering boxes, by which each is (`dom::BEFORE`…)…
    of: FxHashMap<NodeId, [Option<NodeId>; PICKER]>,
    // …and each box's element, which of them it is, and its text (none for an empty one) — or the first of what it holds, one
    // with images in it, `more` the rest.
    boxes: FxHashMap<NodeId, (NodeId, usize, Option<NodeId>)>,
    more: FxHashMap<NodeId, Vec<NodeId>>,
    texts: Vec<&'a crate::dom::NodeData>,
    // …and the markers placed OUTSIDE their item's box (`list-style-position: outside`), which no line holds: a record of
    // their own beside the item's content (`Walk::marker_record`).
    outside: rustc_hash::FxHashSet<NodeId>,
    // The boxes that render with no slot made for them yet — none to name the record by — each its element and which
    // (`dom::BEFORE`…), and how many images are in it.
    unlinked: Vec<Unlinked>,
    // Each `<img>`, image button and `<option>` resolved so far, with the node of the text it renders instead of an image
    // (`fallback_text`) or of its content (`option_label`) — its one child, as no tree says — or none where it renders no
    // such text.
    alts: FxHashMap<NodeId, Option<NodeId>>,
    // …and each part of a text a `::first-letter` is taken out of (`Walk::place_letter`), by the node made for it.
    parts: FxHashMap<NodeId, Source>,
    // The tree-order texts, once asked for.
    counted: Option<Rc<crate::counters::Counted>>,
}
const GENERATED_TEXT: u32 = u32::MAX;
// The pseudo-elements the traversal styles, by the generated box each is (`dom::BEFORE`, `dom::AFTER`) — a marker's is
// the engine's to compute when asked (`counters::marker_style`).
pub(crate) const PSEUDOS: [style::selector_parser::PseudoElement; 2] =
    [style::selector_parser::PseudoElement::Before, style::selector_parser::PseudoElement::After];
// The HTML elements whose `display: contents` computes to `none` (CSS Display 3 Appendix B, "Unusual elements"): those
// a box of their own renders — replaced, a control, a break.
const CONTENTS_IS_NONE: [&str; 16] = [
    "br", "wbr", "meter", "progress", "canvas", "embed", "object", "audio", "iframe", "img", "video", "frame", "frameset",
    "input", "textarea", "select",
];
// …whether `id`'s does, an SVG element's too: an `<svg>`'s with a CSS box, and any's but a rendered container's, a `<use>`'s
// and a text content child's; and every MathML element's.
pub(crate) fn contents_is_none(arena: &RealmArena, id: NodeId) -> bool {
    use crate::svg_geometry::{has_css_box, is_svg, renders_children};
    let Some(n) = arena.get(id) else { return false };
    if is_svg(n) {
        return has_css_box(arena, n) || !(renders_children(n) || matches!(&*n.local_name, "use" | "tspan" | "textPath"));
    }
    n.ns == web_atoms::ns!(mathml) || CONTENTS_IS_NONE.contains(&n.rendering_tag()) || n.is_html_named("select")
}
// The elements that generate no content whatever they declare (`NO_GENERATED_CONTENT`): the replaced ones, the
// controls, and the breaks — and a `<progress>` / `<meter>`, which the walk lays out as a leaf of its own size, so no
// box it could generate is ever there (Chrome draws none either).
const NO_GENERATED_CONTENT: [&str; 18] = [
    "img", "input", "textarea", "select", "iframe", "video", "audio", "canvas", "object", "embed", "svg", "br", "wbr", "frame",
    "progress", "meter", crate::content_images::TAG, crate::view_transitions::TAG,
];

impl<'a> Generated<'a> {
    // An element's rendering boxes, by which each is — but a select's picker, a box as its elements' are — resolved the first
    // time it is asked, but for one that can have none.
    fn boxes_of(&self, id: NodeId) -> [Option<NodeId>; PICKER] {
        let mut boxes = [None; PICKER];
        // (…on a page with no customizable select no element has a part of one)
        let has_parts = !self.arena.part_styles.borrow().is_empty();
        if !has_parts && !self.may_generate(id) {
            return boxes;
        }
        let kinds = if has_parts { PICKER } else { CHECKMARK };
        if let Some(&boxes) = self.state.borrow().of.get(&id) {
            return boxes;
        }
        if let Some(node) = self.arena.get(id) {
            for which in 0..kinds {
                let contents = if which == MARKER { self.marker_contents(id) } else { self.pseudo_contents(id, which) };
                let Some(Contents { text, images }) = contents else { continue };
                let outside = which == MARKER && crate::style::primary_style(self.arena, id).is_some_and(|item| marker_outside(&item));
                let slot = node.pseudo_box(which).filter(|&b| self.arena.get(b).is_some());
                let Some(at) = slot.filter(|&at| images.is_empty() || self.arena.get(at).is_some_and(|n| n.image_boxes(self.arena).count() >= images.len())) else {
                    self.state.borrow_mut().unlinked.push((id, which, images.len()));
                    continue;
                };
                boxes[which] = Some(at);
                let first = if images.is_empty() {
                    (!text.is_empty()).then(|| self.add_text(at, text))
                } else {
                    let mut held = self.with_images(at, which, id, &text, &images).into_iter();
                    let first = held.next();
                    self.state.borrow_mut().more.insert(at, held.collect());
                    first
                };
                let mut st = self.state.borrow_mut();
                st.boxes.insert(at, (id, which, first));
                if outside {
                    st.outside.insert(at);
                }
            }
        }
        self.state.borrow_mut().of.insert(id, boxes);
        boxes
    }
    // Whether an element may have a `::before`, an `::after` or a `::marker` to render, as few do: the page styles a pseudo-element of
    // its — any, a `::first-line` too — or it is a list item.
    fn may_generate(&self, id: NodeId) -> bool {
        crate::style::element_styles(self.arena, id)
            .is_some_and(|data| !data.styles.pseudos.is_empty() || data.styles.get_primary().is_some_and(|item| is_list_item(self.arena, id, item)))
    }
    // A text node of `parent`'s.
    fn add_text(&self, parent: NodeId, text: Vec<u16>) -> NodeId {
        let mut st = self.state.borrow_mut();
        let tid = NodeId { idx: st.texts.len() as u32, generation: GENERATED_TEXT };
        st.texts.push(self.texts.alloc(crate::dom::NodeData { parent: Some(parent), ..crate::dom::NodeData::of_kind(NodeKind::Text, text) }));
        tid
    }
    // What `holder`, the generated box `which` of `id`, holds, one with images: each in the slot linked for it, between the
    // texts around it.
    fn with_images(&self, holder: NodeId, which: usize, id: NodeId, text: &[u16], images: &[(usize, Item)]) -> Vec<NodeId> {
        let (mut held, mut from) = (Vec::new(), 0);
        let around = if which == MARKER { self.marker_style(id) } else { crate::style::generated_style(self.arena, id, which) };
        let (Some(around), Some(engine)) = (around, self.engine) else { return held };
        let slots = self.arena.get(holder).into_iter().flat_map(|n| n.image_boxes(self.arena));
        for (slot, &(at, item)) in slots.zip(images) {
            if at > from {
                held.push(self.add_text(holder, text[from..at].to_vec()));
                from = at;
            }
            let of = match item {
                Item::Content(_) => Some(around.clone()),
                Item::ListStyle => crate::style::primary_style(self.arena, id),
            };
            let Some(of) = of else { continue };
            let mut boxes = self.arena.content_images.borrow_mut();
            let style = match boxes.get(&slot).filter(|made| Arc::ptr_eq(&made.around, &around)) {
                Some(made) => made.style.clone(),
                None => engine.anonymous_style(self.arena, &around),
            };
            boxes.insert(slot, ImageBox { item, of, around: around.clone(), style });
            self.state.borrow_mut().boxes.insert(slot, (holder, IMAGE, None));
            held.push(slot);
        }
        if from < text.len() {
            held.push(self.add_text(holder, text[from..].to_vec()));
        }
        held
    }
    // What `id`'s generated box `which` renders (`generated_contents`), but a marker, a counter's or a quote's from the tree.
    fn pseudo_contents(&self, id: NodeId, which: usize) -> Option<Contents> {
        let style = pseudo_rendered(self.arena, id, which)?;
        if crate::counters::reads_tree(&style.get_counters().content) {
            return Some(self.counted_contents(id, which));
        }
        generated_contents(&style, self.arena, id)
    }
    // …and what a list item's `::marker` renders (`counters::marker_of`): its `content`, else its `list-style-type`'s
    // representation of the item's `list-item` counter — or nothing, where it generates no box.
    fn marker_contents(&self, id: NodeId) -> Option<Contents> {
        use crate::counters::Marker;
        let item = crate::style::primary_style(self.arena, id)?;
        if !is_list_item(self.arena, id, &item) || !generates_content(self.arena, id) {
            return None;
        }
        let marker = crate::counters::marker_of(self.arena, self.engine, id, &item, self.walked);
        let names = crate::counters::names(self.arena, self.engine, id, &item, style::properties::LonghandId::ListStyleType);
        match marker {
            Marker::None => None,
            Marker::Image => Some(Contents::list_image()),
            _ if marker.reads_tree(&names) => Some(self.counted_contents(id, MARKER)),
            Marker::Content(m) => generated_contents(&m, self.arena, id),
            Marker::Type(style) => Some(Contents::text(crate::counters::type_text(style, &item, 0, &names))),
        }
    }
    // …and its `::marker` style (`counters::marker_style`).
    fn marker_style(&self, id: NodeId) -> Option<Arc<ComputedValues>> {
        crate::counters::marker_style(self.arena, self.engine, id, self.walked)
    }
    // The tree-order contents of `id`'s generated box `which` — the pass over the tree made the first time a walk asks, or
    // the one made before it, where nothing in the tree has been stamped since (`Counted::walked`).
    fn counted_contents(&self, id: NodeId, which: usize) -> Contents {
        self.counted().texts.get(&(id, which)).cloned().unwrap_or_default()
    }
    fn counted(&self) -> Rc<crate::counters::Counted> {
        if let Some(counted) = &self.state.borrow().counted {
            return counted.clone();
        }
        let counted = crate::counters::counted(self.arena, self.engine, self.root, || self.walked);
        self.state.borrow_mut().counted = Some(counted.clone());
        counted
    }
    // The node of the text an `<img>` or an image button renders instead of an image (`fallback_text`), or an `<option>`
    // instead of its content (`option_label`), made the first time it is asked for.
    fn alt_text(&self, id: NodeId, node: &crate::dom::NodeData) -> Option<NodeId> {
        if !matches!(&*node.local_name, "img" | "input" | "option" | "select") || !node.is_html() {
            return None;
        }
        if let Some(&text) = self.state.borrow().alts.get(&id) {
            return text;
        }
        let alt = match &*node.local_name {
            "option" => option_label(self.arena, id, node),
            "select" => button_text(self.arena, id, node),
            _ => fallback_text(self.arena, id, node),
        };
        let text = alt.map(|t| self.add_text(id, t));
        self.state.borrow_mut().alts.insert(id, text);
        text
    }
    // The box of the `::first-letter` in the text `holder` holds, noted where it has no slot yet.
    fn letter_box(&self, holder: NodeId) -> Option<NodeId> {
        let at = self.arena.get(holder)?.pseudo_box(FIRST_LETTER).filter(|&b| self.arena.get(b).is_some());
        if at.is_none() {
            self.state.borrow_mut().unlinked.push((holder, FIRST_LETTER, 0));
        }
        at
    }
    // A text node of `parent`'s of the part `range` of the text `of`, and what a part is.
    fn add_part(&self, parent: NodeId, of: NodeId, range: std::ops::Range<u32>) -> NodeId {
        let node = if of.generation == GENERATED_TEXT { self.text(of) } else { self.arena.get(of) };
        let data = node.map_or(Vec::new(), |n| n.data[range.start as usize..range.end as usize].to_vec());
        let tid = self.add_text(parent, data);
        self.state.borrow_mut().parts.insert(tid, Source { start: range.start, end: range.end, ..Source::whole(of, 0) });
        tid
    }
    fn part(&self, id: NodeId) -> Option<Source> {
        if id.generation == GENERATED_TEXT { self.state.borrow().parts.get(&id).cloned() } else { None }
    }
    // A generated box's element, which of the two it is and its text — None for any other node. (A box is only ever
    // met through its element's children, by when its element is resolved.)
    fn box_info(&self, id: NodeId) -> Option<(NodeId, usize, Option<NodeId>)> {
        self.state.borrow().boxes.get(&id).copied()
    }
    // A generated box's text node.
    fn text(&self, id: NodeId) -> Option<&'a crate::dom::NodeData> {
        self.state.borrow().texts.get(id.idx as usize).copied()
    }
}
// Whether `id`'s `::before` (0) or `::after` (1) renders as the style engine styled it.
// (…an `<img>` rendering its alt text, a non-replaced element, among those that do: Chrome draws both, Firefox `::after`;
// an image button rendering its is a control still, and neither draws one)
pub(crate) fn generates(arena: &RealmArena, id: NodeId, which: usize) -> bool {
    pseudo_rendered(arena, id, which).is_some()
}
// …and its text, a counter's or a quote's from the tree, whether or not a walk has met it.
pub(crate) fn rendered_generated_text(arena: &RealmArena, engine: &StyleEngine, id: NodeId, which: usize) -> Option<Vec<u16>> {
    let style = pseudo_rendered(arena, id, which)?;
    if !crate::counters::reads_tree(&style.get_counters().content) {
        return Some(generated_contents(&style, arena, id)?.text);
    }
    let root = std::iter::successors(Some(id), |&n| crate::geometry::flat_parent(arena, n).filter(|&p| arena.is_element(p))).last()?;
    crate::counters::counted(arena, Some(engine), root, || arena.begin_layout_walk()).texts.get(&(id, which)).map(|contents| contents.text.clone())
}
// Whether a list item's marker goes OUTSIDE its box: `list-style-position: outside` on a block-level item — on an inline one it
// is `inside` (CSS Lists 3 §3.5).
fn marker_outside(item: &ComputedValues) -> bool {
    item.get_list().list_style_position == style::computed_values::list_style_position::T::Outside && !matches!(item.get_box().clone_display().outside(), DisplayOutside::Inline)
}
// …of `id`, where it is one that has a marker.
pub(crate) fn has_marker_outside(arena: &RealmArena, engine: &StyleEngine, id: NodeId) -> bool {
    crate::style::primary_style(arena, id).is_some_and(|item| {
        is_list_item(arena, id, &item)
            && marker_outside(&item)
            && generates_content(arena, id)
            && !matches!(crate::counters::marker_of(arena, Some(engine), id, &item, 0), crate::counters::Marker::None)
    })
}
// Whether an element is a LIST ITEM as the walk lays it out (`walk_display`): one that has a `::marker` and increments
// the `list-item` counter (CSS Lists 3 §3, §4.6).
pub(crate) fn is_list_item(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> bool {
    arena.get(id).is_some_and(|n| style.get_box().walk_display(n.rendering_tag()).is_list_item())
}
// The style of `id`'s generated box `which`, no marker, where the element generates content and the pseudo-element is given some.
pub(crate) fn pseudo_rendered(arena: &RealmArena, id: NodeId, which: usize) -> Option<Arc<ComputedValues>> {
    use style::values::generics::counters::GenericContent;
    if !generates_content(arena, id) {
        return None;
    }
    let style = crate::style::generated_style(arena, id, which)?;
    let GenericContent::Items(content) = &style.get_counters().content else { return None };
    (!(which == BEFORE && is_label(&content.items) && shows_legend(arena, id))).then(|| style.clone())
}
// Is `content` the UA sheet's of an `<optgroup>`'s `::before`, its `label`, and no page's?
fn is_label<I>(content: &[style::values::generics::counters::GenericContentItem<I>]) -> bool {
    matches!(content, [_, style::values::generics::counters::GenericContentItem::String(end)] if end.is_empty())
}
// Whether `id` is an `<optgroup>` whose first child is a `<legend>`, which a select shows in the place of its `label`.
fn shows_legend(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).filter(|n| n.is_html_named("optgroup")).is_some_and(|n| {
        let first = n.children.iter().filter_map(|&c| arena.get(c)).find(|c| c.kind == NodeKind::Element);
        first.is_some_and(|c| c.is_html_named("legend"))
    })
}
// Whether an element generates content at all — not one of `NO_GENERATED_CONTENT`, but for an `<img>` rendering its alt
// text and a checkbox or a radio button of no native appearance.
pub(crate) fn generates_content(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| {
        n.kind == NodeKind::Element
            && match n.rendering_tag() {
                "img" => fallback_text(arena, id, n).is_some(),
                "input" => plain_toggle(arena, id, n),
                tag => !NO_GENERATED_CONTENT.contains(&tag),
            }
    })
}
// What a generated box's `content` renders where it reads nothing of the tree, or None for none: its strings and an
// `attr()` of its element (its fallback where the element has none), and its images — and nothing for the alternative text
// past `/`.
fn generated_contents(style: &ComputedValues, arena: &RealmArena, element: NodeId) -> Option<Contents> {
    use style::values::generics::counters::GenericContent;
    let GenericContent::Items(items) = &style.get_counters().content else { return None };
    let mut out = Contents::default();
    for (at, item) in items.items[..items.alt_start.min(items.items.len())].iter().enumerate() {
        crate::counters::plain_contents(at, item, arena, element, &mut out);
    }
    Some(out)
}

struct Walk<'a> {
    arena: &'a RealmArena,
    // (…its style engine, for the styles no traversal computed: a `::placeholder`'s)
    engine: Option<&'a StyleEngine>,
    generated: &'a Generated<'a>,
    faces: &'a SharedFaces,
    // …and those it asked for last, which nearly every box is of one of.
    last_faces: Vec<(style::values::computed::FontFamily, crate::font_faces::Styling, Face)>,
    basis: Basis,
    // The ruby segment whose base container's box is being gathered (`Walk::segment`).
    ruby_segment: Option<ruby::Segment>,
    // …and the annotations `ruby-merge` has in one box, each an inline box of its lines.
    ruby_merged: Vec<NodeId>,
    // …and how tall the emphasis marks over and under the base or the annotation made last are.
    ruby_marks: [f64; 2],
    // The record of the ruby's base or annotation walked next, whose lines are in its ruby's block and so are its floats; those of the
    // last block of lines walked, and those of the ruby's unit so far.
    hoists: Option<i32>,
    hoisted: Vec<NodeId>,
    floats_of_ruby: Vec<NodeId>,
    // …and the principal writing mode's style, whose flow is that block's.
    principal: Option<Arc<ComputedValues>>,
    inputs: Vec<Input>,
    runs: Vec<Run>,
    run_texts: Vec<RunText>,
    paint: Vec<PaintMark>,
    // The grid stream a table's (or a grid's) record names its columns in (`grid_start`).
    grids: Vec<f64>,
    // The programs the records name, each once (`[length, op, a, b, …]` at its offset), and where each one is — the
    // realm's table (`MathTable`).
    maths: &'a mut Vec<f64>,
    math_index: &'a mut HashMap<Vec<u64>, u32>,
    // The inline table (`InlineBox` per inline box the runs open, in the order they open them), and the entries the
    // gathers made, which a text block tables when its runs are committed.
    inlines: Vec<InlineBox>,
    entries: Vec<InlineBox>,
    // Each element's record, for an out-of-flow box to name its containing block by.
    rec_index: FxHashMap<NodeId, i32>,
    // The pass root.
    root: NodeId,
    // Whether the formatting context being walked is a multi-column container's own, where a `column-span: all` box spans.
    columned: bool,
    // The element each gathered entry is of, the element each tabled one is of (`Built::inline_nids`) — an inline box
    // broken around a block-level box is tabled once for each piece and once for each run of blocks it is broken
    // around (`mixed_block`) — each element's first and last tabled entries, and the out-of-flow records whose
    // containing block is an inline box (`layout::CB_INLINE`), named by those once the pass has tabled it.
    entry_el: Vec<NodeId>,
    inline_nids: Vec<f64>,
    inline_of: FxHashMap<NodeId, [usize; 2]>,
    inline_cbs: Vec<(i32, NodeId)>,
    // A collapsing table's cells, each with the half-borders the grid resolved for it (`ensureCollapseBorders`), top
    // right bottom left: what its record carries in place of its own borders.
    collapse: FxHashMap<NodeId, [f64; 4]>,
    // What each record's subtree was (`Built::extents`).
    extents: Vec<Extent>,
    // The last kept pass, which an unchanged subtree is spliced back from (`splice`) — None where there is none, or
    // where the pass has to be walked whole (a pass that paints, the reuse check's second walk).
    prior: Option<&'a Prior>,
    spliced: Vec<Splice>,
    root_font_size: Option<f64>,
    // What the first line walked next takes of the pseudo-elements that style one. Taken by it.
    firsts: Firsts,
    // Which inline boxes hold a block-level one (`holds_block_level`), asked of each by every box up and down from it.
    holds_block: RefCell<FxHashMap<NodeId, bool>>,
    // The elements a tree-order text has moved under since the last kept pass (`counted_moved`), once asked.
    counted_moved: Option<rustc_hash::FxHashSet<NodeId>>,
    // Whether the document is in quirks or limited-quirks mode, where the line height calculation quirk takes the strut
    // of an inline box with no edges and no text of its own (Quirks §3.3; `inline_child`).
    quirky_lines: bool,
    // …and whether it is in quirks mode, where a percentage height looks past boxes of an automatic one (Quirks §3.5;
    // `looked_past`).
    quirks: bool,
    // The styles read in a box's frame (`style`), by the style and the writing mode of the flow it is laid out in.
    logical: RefCell<FxHashMap<(usize, u8), (Arc<ComputedValues>, Arc<ComputedValues>)>>,
}

// An alignment keyword as the walk reads it: `safe` / `unsafe` dropped, `first baseline` the baseline.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kw {
    Auto,
    Normal,
    Start,
    End,
    FlexStart,
    FlexEnd,
    Center,
    Left,
    Right,
    Baseline,
    LastBaseline,
    Stretch,
    SelfStart,
    SelfEnd,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    Other,
}
// Whether the lines of a box of writing mode `wm` and style `style` align on the central baseline (`Walk::central_baseline`).
pub(crate) fn central_lines(wm: u8, style: &ComputedValues) -> bool {
    use crate::writing_modes::{WM_VERTICAL_LR, WM_VERTICAL_RL};
    use style::computed_values::text_orientation::T as TextOrientation;
    matches!(wm, WM_VERTICAL_RL | WM_VERTICAL_LR) && style.get_inherited_box().text_orientation != TextOrientation::Sideways
}
// A box's self-alignment keyword in one axis as layout.rs `GRID_*`, a PHYSICAL side of the room it is aligned in: `normal`
// stretch but on a box that keeps its own size (`sized`), at the start. Whether that axis runs back from the right:
// `reversed` the room's, `own_reversed` the box's.
fn self_code(kw: Kw, sized: bool, reversed: bool, own_reversed: bool) -> u8 {
    use crate::layout::{GRID_BASELINE, GRID_CENTER, GRID_END, GRID_LAST, GRID_SAFE, GRID_START, GRID_STRETCH};
    let side = |end: bool| if end { GRID_END } else { GRID_START };
    match kw {
        Kw::Stretch => GRID_STRETCH,
        Kw::Normal | Kw::Auto | Kw::Other if !sized => GRID_STRETCH,
        Kw::Center => GRID_CENTER,
        Kw::Left => GRID_START,
        Kw::Right => GRID_END,
        Kw::End | Kw::FlexEnd => side(!reversed),
        // (…falling back to `safe self-start` and `safe self-end`, §4.2)
        Kw::Baseline => side(own_reversed) | GRID_SAFE | GRID_BASELINE,
        Kw::LastBaseline => side(!own_reversed) | GRID_SAFE | GRID_BASELINE | GRID_LAST,
        Kw::SelfStart => side(own_reversed),
        Kw::SelfEnd => side(!own_reversed),
        _ => side(reversed),
    }
}
// …`safe` (CSS Box Alignment 3 §5.4): not past the room's start where the box does not fit in it.
fn safe_code(flags: AlignFlags, code: u8) -> u8 {
    use crate::layout::{GRID_CENTER, GRID_END, GRID_SAFE};
    let safe = flags.contains(AlignFlags::SAFE) && matches!(code, GRID_CENTER | GRID_END);
    if safe { code | GRID_SAFE } else { code }
}
// …a grid's anonymous item's, `auto` in both axes: its container's `justify-items` / `align-items`.
fn anonymous_self(container: &ComputedValues) -> [u8; 2] {
    let pos = container.get_position();
    let reversed = starts_at_right(container);
    let (across, down) = (pos.justify_items.computed.0.0, pos.align_items.0);
    [safe_code(across, self_code(align_kw(across), false, reversed, reversed)), safe_code(down, self_code(align_kw(down), false, false, false))]
}
// A flex item's cross size, where it is one its line may stretch.
#[derive(Clone, Copy, PartialEq)]
enum CrossSize {
    Auto,
    Stretch,
    Own,
}
impl CrossSize {
    fn of(size: &style::values::computed::Size) -> CrossSize {
        use style::values::generics::length::GenericSize as Size;
        match size {
            Size::Auto => CrossSize::Auto,
            Size::Stretch | Size::WebkitFillAvailable => CrossSize::Stretch,
            _ => CrossSize::Own,
        }
    }
}
// A size's intrinsic-size KEYWORD as a record codes it (layout.rs `Input::width_kw`, `Input::bound_kw`): 1 `min-content`,
// 2 `max-content`, 3 `fit-content`, 4 `stretch` in either spelling, 0 none — a length, `auto`, an `anchor-size()`, or
// `fit-content(<length>)`, which Chrome and Firefox take for invalid.
fn size_kw(size: &style::values::computed::Size) -> u8 {
    use style::values::generics::length::GenericSize as Size;
    match size {
        Size::MinContent => 1,
        Size::MaxContent => 2,
        Size::FitContent => 3,
        Size::Stretch | Size::WebkitFillAvailable => STRETCH_KW,
        _ => 0,
    }
}
const STRETCH_KW: u8 = 4;
// …that keyword where it is one of the content's, `stretch` none, being of the room as a percentage is
// (`Input::stretch_sizes`). `fit-content(<length>)` is the `auto` Chrome and Firefox give it: CSS Sizing 3's
// min(max-content, max(min-content, <length>)) wants its argument on the record, which has none.
fn content_kw(kw: u8) -> u8 {
    if kw == STRETCH_KW { 0 } else { kw }
}
// …and a maximum size's.
fn max_size_kw(size: &style::values::computed::MaxSize) -> u8 {
    use style::values::generics::length::GenericMaxSize as MaxSize;
    match size {
        MaxSize::MinContent => 1,
        MaxSize::MaxContent => 2,
        MaxSize::FitContent => 3,
        MaxSize::Stretch | MaxSize::WebkitFillAvailable => STRETCH_KW,
        _ => 0,
    }
}
fn align_kw(flags: AlignFlags) -> Kw {
    use style::values::specified::align::AlignFlags as F;
    match flags.value() {
        F::AUTO => Kw::Auto,
        F::NORMAL => Kw::Normal,
        F::START => Kw::Start,
        F::END => Kw::End,
        F::FLEX_START => Kw::FlexStart,
        F::FLEX_END => Kw::FlexEnd,
        // (…`anchor-center` with no anchor behaves as it: CSS Anchor Positioning 1 §4.2)
        F::CENTER | F::ANCHOR_CENTER => Kw::Center,
        F::LEFT => Kw::Left,
        F::RIGHT => Kw::Right,
        F::BASELINE => Kw::Baseline,
        F::LAST_BASELINE => Kw::LastBaseline,
        F::STRETCH => Kw::Stretch,
        F::SELF_START => Kw::SelfStart,
        F::SELF_END => Kw::SelfEnd,
        F::SPACE_BETWEEN => Kw::SpaceBetween,
        F::SPACE_AROUND => Kw::SpaceAround,
        F::SPACE_EVENLY => Kw::SpaceEvenly,
        _ => Kw::Other,
    }
}
// `align-content` as the code the layout reads.
fn align_content_code(flags: AlignFlags) -> u8 {
    match align_kw(flags) {
        Kw::FlexStart | Kw::Baseline => 0,
        Kw::Center => 1,
        Kw::FlexEnd => 2,
        Kw::SpaceBetween => 3,
        Kw::SpaceAround => 4,
        Kw::SpaceEvenly => 5,
        Kw::Start => 7,
        Kw::End => 8,
        _ => 6,
    }
}

// A physical side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Side {
    Left,
    Right,
    Top,
    Bottom,
}
// An element's flow as the physical sides it runs between (`flowSides` / `FLOW_SIDES`): block-start, block-end,
// inline-start, inline-end — the inline pair turned round by `direction: rtl`.
pub(crate) fn flow_sides(style: &ComputedValues) -> [Side; 4] {
    use style::computed_values::writing_mode::T as WritingMode;
    let [bs, be, is, ie] = match style.get_inherited_box().writing_mode {
        WritingMode::HorizontalTb => [Side::Top, Side::Bottom, Side::Left, Side::Right],
        WritingMode::VerticalRl | WritingMode::SidewaysRl => [Side::Right, Side::Left, Side::Top, Side::Bottom],
        WritingMode::VerticalLr => [Side::Left, Side::Right, Side::Top, Side::Bottom],
        WritingMode::SidewaysLr => [Side::Left, Side::Right, Side::Bottom, Side::Top],
    };
    if style.writing_mode.is_bidi_ltr() { [bs, be, is, ie] } else { [bs, be, ie, is] }
}
// …and a PHYSICAL side as the frame of a box of writing mode `wm` names it (writing_modes.rs: its inline axis across, its
// block axis down) — what a side of one box is in the frame of another, whose own style reads its sides that way.
pub(crate) fn frame_side(wm: u8, side: Side) -> Side {
    use crate::writing_modes::{WM_HORIZONTAL_TB, WM_SIDEWAYS_LR};
    match (wm, side) {
        (WM_HORIZONTAL_TB, side) => side,
        (WM_SIDEWAYS_LR, Side::Bottom) => Side::Left,
        (WM_SIDEWAYS_LR, Side::Top) => Side::Right,
        (WM_SIDEWAYS_LR, Side::Left) => Side::Top,
        (WM_SIDEWAYS_LR, Side::Right) => Side::Bottom,
        (_, Side::Top) => Side::Left,
        (_, Side::Bottom) => Side::Right,
        // (…a vertical frame's block axis runs from the right in `vertical-rl` / `sideways-rl`, from the left in `vertical-lr`)
        (crate::writing_modes::WM_VERTICAL_LR, Side::Left) | (crate::writing_modes::WM_VERTICAL_RL | crate::writing_modes::WM_SIDEWAYS_RL, Side::Right) => Side::Top,
        _ => Side::Bottom,
    }
}
// …and the flow sides of a box of COMPUTED style `raw` (its own, not the logical view `Walk::style` reads) as the frame of
// a box of writing mode `frame` names them: the sides of a child in its parent's frame, of a containing block in the frame
// of the parent its out-of-flow box is laid out in.
pub(crate) fn flow_sides_in(raw: &ComputedValues, frame: u8) -> [Side; 4] {
    flow_sides(raw).map(|side| frame_side(frame, side))
}
// …and a containing block's, as the alignment of a box between its insets asks of it: the side each PHYSICAL axis starts
// from, across and down, whether its block axis is the horizontal one, and where a line's left is (`line_left`).
#[derive(Clone, Copy, PartialEq)]
struct Flow {
    starts: [Side; 2],
    vertical: bool,
    line_left: Side,
}
impl Flow {
    // The flow of a box of COMPUTED style `raw`, as the frame of writing mode `frame` has it (`flow_sides_in`).
    fn in_frame(raw: &ComputedValues, frame: u8) -> Flow {
        let [block, _, inline, _] = flow_sides_in(raw, frame);
        let vertical = matches!(inline, Side::Top | Side::Bottom);
        let line_left = if raw.writing_mode.is_horizontal() { Side::Left } else { line_left(raw) };
        Flow { starts: if vertical { [block, inline] } else { [inline, block] }, vertical, line_left: frame_side(frame, line_left) }
    }
}
// The side a line's LEFT is on in a vertical writing mode: the top, but `sideways-lr`'s bottom.
fn line_left(style: &ComputedValues) -> Side {
    use style::computed_values::writing_mode::T as WritingMode;
    if style.get_inherited_box().writing_mode == WritingMode::SidewaysLr { Side::Bottom } else { Side::Top }
}
// Does the element's inline axis start at the RIGHT — what moves a line's alignment: `rtl` in a
// horizontal writing mode, never in a vertical one, whose lines run down.
// Whether a box floats or clears to a flow-relative side (`flow_relative_rtl`).
fn flow_relative(b: &style::properties::style_structs::Box) -> bool {
    matches!(b.clone_float(), Float::InlineStart | Float::InlineEnd) || matches!(b.clone_clear(), Clear::InlineStart | Clear::InlineEnd)
}
fn starts_at_right(style: &ComputedValues) -> bool {
    matches!(flow_sides(style)[2], Side::Right)
}

// A flex container's axes, in a horizontal writing mode: where the main axis starts, the
// cross axis starts, whether that is the far edge, and how the lines wrap (0 nowrap, 1 wrap, 2 wrap-reverse).
pub(crate) struct FlexPlan {
    column: bool,
    flex_reverse: bool,
    pub(crate) main_start: Side,
    cross_start: Side,
    pub(crate) main_is_x: bool,
    main_reverse: bool,
    pub(crate) cross_far: bool,
    cross_flip: bool,
    wrap: FlexWrap,
}
impl FlexPlan {
    pub(crate) fn of(style: &ComputedValues) -> FlexPlan {
        use style::computed_values::flex_direction::T as Dir;
        let pos = style.get_position();
        // (…`row` is the INLINE axis and `column` the BLOCK one, whichever physical way the flow runs: `flowSides`)
        let [block_start, block_end, inline_start, inline_end] = flow_sides(style);
        // (…a legacy box's by its `-webkit-box-orient` and `-webkit-box-direction`, on one line: `legacy_box`)
        let (column, flex_reverse, wrap) = if legacy_box(style) {
            use style::computed_values::_webkit_box_direction::T as BoxDirection;
            use style::computed_values::_webkit_box_orient::T as BoxOrient;
            let b = style.get_box();
            (b.clone__webkit_box_orient() == BoxOrient::Vertical, b.clone__webkit_box_direction() == BoxDirection::Reverse, FlexWrap::Nowrap)
        } else {
            (matches!(pos.flex_direction, Dir::Column | Dir::ColumnReverse), matches!(pos.flex_direction, Dir::RowReverse | Dir::ColumnReverse), pos.flex_wrap)
        };
        let cross_flip = wrap.is_reverse();
        let main_start = match (column, flex_reverse) {
            (true, false) => block_start,
            (true, true) => block_end,
            (false, false) => inline_start,
            (false, true) => inline_end,
        };
        let cross_start = match (column, cross_flip) {
            (true, false) => inline_start,
            (true, true) => inline_end,
            (false, false) => block_start,
            (false, true) => block_end,
        };
        FlexPlan {
            column,
            flex_reverse,
            main_start,
            cross_start,
            main_is_x: matches!(main_start, Side::Left | Side::Right),
            main_reverse: matches!(main_start, Side::Right | Side::Bottom),
            cross_far: matches!(cross_start, Side::Right | Side::Bottom),
            cross_flip,
            wrap,
        }
    }
    // `justify-content` as the code the layout reads: `left` / `right` resolved against the
    // main axis, a flow-relative keyword turned by a reversed direction — of a container of writing mode `wm`.
    fn justify_code(&self, flags: AlignFlags, wm: u8) -> u8 {
        let mut k = align_kw(flags);
        let mut physical = false;
        if matches!(k, Kw::Left | Kw::Right) {
            // (…the line's own on an inline axis, the physical ones on a horizontal block axis, and nothing on a vertical
            // one, where they behave as `start`)
            let side = if k == Kw::Left { Side::Left } else { Side::Right };
            let target = match self.column {
                false => Some(side),
                true if crate::writing_modes::is_vertical(wm) => Some(frame_side(wm, side)),
                true => None,
            };
            match target {
                Some(target) => {
                    k = if target == self.main_start { Kw::FlexStart } else { Kw::FlexEnd };
                    physical = true;
                }
                None => k = Kw::Start,
            }
        }
        if self.flex_reverse && !physical {
            k = match k {
                Kw::Start => Kw::FlexEnd,
                Kw::End => Kw::FlexStart,
                k => k,
            };
        }
        match k {
            Kw::Center => 1,
            Kw::End | Kw::FlexEnd | Kw::Right => 2,
            Kw::SpaceBetween => 3,
            Kw::SpaceAround => 4,
            Kw::SpaceEvenly => 5,
            _ => 0,
        }
    }
    // An item's cross alignment — PHYSICAL where it is `in_flow`, along the flow where it is an out-of-flow box's static
    // position, which no baseline takes part in: its `align-self` (`own`),
    // else the container's `align-items`, as a keyword along the cross axis — `self-start` / `self-end` by the item's
    // own flow (`own_sides`, its `flow_sides`).
    fn cross_align(&self, items: Kw, own: Kw, own_sides: [Side; 4], in_flow: bool) -> Kw {
        let align = if own != Kw::Auto { own } else { items };
        let (at_start, at_end) = if self.cross_flip { (Kw::FlexEnd, Kw::FlexStart) } else { (Kw::FlexStart, Kw::FlexEnd) };
        let a = match align {
            Kw::Normal | Kw::Auto | Kw::Left | Kw::Right | Kw::Other => Kw::Stretch,
            Kw::SelfStart | Kw::SelfEnd => {
                // (…by the item's OWN flow: its inline-start where that runs along the cross axis, else its block-start —
                // a `vertical-rl` item's right, where its inline axis runs down a row's cross axis across)
                let cross_is_x = matches!(self.cross_start, Side::Left | Side::Right);
                let [block_start, _, inline_start, _] = own_sides;
                let inline_is_x = matches!(inline_start, Side::Left | Side::Right);
                let mut side = if inline_is_x == cross_is_x { inline_start } else { block_start };
                if align == Kw::SelfEnd {
                    side = match side {
                        Side::Left => Side::Right,
                        Side::Right => Side::Left,
                        Side::Top => Side::Bottom,
                        Side::Bottom => Side::Top,
                    };
                }
                if side == self.cross_start { Kw::FlexStart } else { Kw::FlexEnd }
            }
            Kw::Start => at_start,
            Kw::End => at_end,
            Kw::LastBaseline if !in_flow => at_end,
            Kw::Baseline if !in_flow => at_start,
            a => a,
        };
        if in_flow && self.cross_far {
            return match a {
                Kw::FlexStart => Kw::FlexEnd,
                Kw::FlexEnd => Kw::FlexStart,
                a => a,
            };
        }
        a
    }
    // An item's `auto` margins as the layout reads them (`flex_item_auto`): 1 main-lead, 2 main-trail, 4 cross-lead,
    // 8 cross-trail —
    // the main pair along the axis, the cross pair PHYSICALLY (top / bottom across a row, left / right across a column).
    fn auto_margin_bits(&self, auto: u8) -> u8 {
        // (`auto` is `auto_margins`' mask: 1 left, 2 right, 4 top, 8 bottom)
        let bit = |side: Side| match side {
            Side::Left => auto & 1 != 0,
            Side::Right => auto & 2 != 0,
            Side::Top => auto & 4 != 0,
            Side::Bottom => auto & 8 != 0,
        };
        let (lead, trail) = if self.main_is_x {
            if self.main_reverse { (Side::Right, Side::Left) } else { (Side::Left, Side::Right) }
        } else if self.main_reverse {
            (Side::Bottom, Side::Top)
        } else {
            (Side::Top, Side::Bottom)
        };
        let (cross_lead, cross_trail) = if self.main_is_x { (Side::Top, Side::Bottom) } else { (Side::Left, Side::Right) };
        (bit(lead) as u8) | (bit(trail) as u8) << 1 | (bit(cross_lead) as u8) << 2 | (bit(cross_trail) as u8) << 3
    }
}

// Whether a box is a multi-column container, which only a block container is, and whether it spans the columns of the one it
// is in the formatting context of, where it is a block-level box in that one's flow.
fn multicol(style: &ComputedValues) -> bool {
    let col = style.get_column();
    (!col.column_count.is_auto() || !col.column_width.is_auto())
        && !matches!(style.get_box().clone_display().inside(), DisplayInside::Table | DisplayInside::Flex | DisplayInside::Grid)
}
// The content size a multi-column container has with nothing in it, `[width, height]`: its columns' declared widths and the
// gaps between them, a percentage of no size nothing (CSS Multi-column 1 §3.4; Chrome and Firefox).
fn empty_columns(style: &ComputedValues) -> [f64; 2] {
    use style::values::generics::{column::GenericColumnCount, length::{GenericLengthPercentageOrAuto, GenericLengthPercentageOrNormal}};
    if !multicol(style) {
        return [0.0; 2];
    }
    let col = style.get_column();
    let count = match col.column_count {
        GenericColumnCount::Integer(n) => f64::from(n.0.max(1)),
        GenericColumnCount::Auto => 1.0,
    };
    let width = match &col.column_width {
        GenericLengthPercentageOrAuto::LengthPercentage(w) => f64::from(w.0.px()),
        GenericLengthPercentageOrAuto::Auto => 0.0,
    };
    let gap = match &style.get_position().column_gap {
        GenericLengthPercentageOrNormal::Normal => font_size(style).into(),
        GenericLengthPercentageOrNormal::LengthPercentage(gap) => f64::from(gap.0.resolve(style::values::computed::Length::new(0.0)).px()),
    };
    let inline = count * width + (count - 1.0) * gap;
    if style.writing_mode.is_vertical() { [0.0, inline] } else { [inline, 0.0] }
}
fn spans_columns(style: &ComputedValues) -> bool {
    style.get_column().column_span == style::computed_values::column_span::T::All && !matches!(style.get_box().clone_display().outside(), DisplayOutside::Inline)
}
// What a box says of the breaks around it and in it (columns.rs `BREAK_*`): one forced for a page breaks no column, nor is
// one avoided there avoided here (CSS Fragmentation 3 §3.1).
fn breaks(style: &ComputedValues) -> u8 {
    use crate::layout::columns::{AVOID_AFTER, AVOID_BEFORE, AVOID_INSIDE, BREAK_AFTER, BREAK_BEFORE, CLONED};
    use style::values::computed::{BreakBetween, BreakWithin};
    let b = style.get_box();
    let between = |v: BreakBetween, forced: u8, avoid: u8| match v {
        BreakBetween::Always | BreakBetween::Column => forced,
        BreakBetween::Avoid | BreakBetween::AvoidColumn => avoid,
        _ => 0,
    };
    between(b.break_before, BREAK_BEFORE, AVOID_BEFORE)
        | between(b.break_after, BREAK_AFTER, AVOID_AFTER)
        | if matches!(b.break_inside, BreakWithin::Avoid | BreakWithin::AvoidColumn) { AVOID_INSIDE } else { 0 }
        | if clones(style) { CLONED } else { 0 }
}
// Whether a box of `display` has paint containment, of `contain` or of a `content-visibility` that turns it on (CSS Contain
// 2 §4): any but an inline box and a table's row or column boxes (§3.5).
fn contains_paint(style: &ComputedValues, display: &style::values::specified::Display) -> bool {
    use style::computed_values::content_visibility::T as ContentVisibility;
    let b = style.get_box();
    (b.contain.contains(style::values::computed::Contain::PAINT) || b.content_visibility != ContentVisibility::Visible)
        && match display.outside() {
            DisplayOutside::Inline => !matches!(display.inside(), DisplayInside::Flow),
            DisplayOutside::InternalTable => matches!(display.inside(), DisplayInside::TableCell),
            _ => true,
        }
}
// The fewest lines of a paragraph a break may leave before it and after it (CSS Fragmentation 3 §3.3).
fn lines_kept(style: &ComputedValues) -> [u16; 2] {
    let text = style.get_inherited_text();
    [text.orphans, text.widows].map(|n| n.0.clamp(1, i32::from(u16::MAX)) as u16)
}
// A gap as the layout resolves it: `normal` none, else its pair or program.
fn gap(v: &style::values::computed::length::NonNegativeLengthPercentageOrNormal) -> Result<Spec, &'static str> {
    use style::values::generics::length::GenericLengthPercentageOrNormal as OrNormal;
    match v {
        OrNormal::Normal => Ok(Spec { px: 0.0, frac: 0.0, prog: None }),
        OrNormal::LengthPercentage(lp) => spec(&lp.0),
    }
}

// An item's `flex-basis` as the layout resolves it against the main size (`flex_basis_cb` / `flex_basis_frac` /
// `flex_basis_math` / `flex_basis_kw`): none
// for `auto`, a keyword by its code (1 content, 2 min-content, 3 max-content, 4 fit-content), else its pair.
struct FlexBasisSpec {
    px: f64,
    frac: f64,
    prog: Option<Vec<f64>>,
    keyword: u8,
}
impl FlexBasisSpec {
    const AUTO: FlexBasisSpec = FlexBasisSpec { px: f64::NAN, frac: f64::NAN, prog: None, keyword: 0 };
    // …`fit-content`, which an item of a horizontal legacy box is as wide as, whatever else is in the box, where it declares no
    // width: it wraps in a box narrower than its text (Chrome and Firefox).
    const FIT: FlexBasisSpec = FlexBasisSpec { keyword: 4, ..FlexBasisSpec::AUTO };
    fn of(style: &ComputedValues) -> Result<FlexBasisSpec, &'static str> {
        use style::values::generics::flex::GenericFlexBasis as FlexBasis;
        use style::values::generics::length::GenericSize as Size;
        let none = |keyword| FlexBasisSpec { px: f64::NAN, frac: f64::NAN, prog: None, keyword };
        Ok(match &style.get_position().flex_basis {
            FlexBasis::Content => none(1),
            FlexBasis::Size(Size::MinContent) => none(2),
            FlexBasis::Size(Size::MaxContent) => none(3),
            FlexBasis::Size(Size::FitContent) => none(4),
            FlexBasis::Size(Size::LengthPercentage(lp)) if lp.0.has_percentage() => {
                let s = spec(&lp.0)?;
                FlexBasisSpec { px: s.px, frac: s.frac, prog: s.prog, keyword: 0 }
            }
            FlexBasis::Size(Size::LengthPercentage(lp)) => FlexBasisSpec { px: length(&lp.0)?, frac: f64::NAN, prog: None, keyword: 0 },
            // (…`stretch` fills the container's main size — the 100% it resolves to, Chrome's 300 in a 300px row before it
            // shrinks — and what is no size here, an `anchor-size()`, the `auto` it falls back to)
            FlexBasis::Size(Size::Stretch | Size::WebkitFillAvailable) => FlexBasisSpec { px: 0.0, frac: 1.0, prog: None, keyword: 0 },
            _ => none(0),
        })
    }
}

// A replaced element's intrinsic size: its figures, whether they carry a ratio, and whether ONLY the ratio does (an
// svg with a viewBox and no size) — and a list box's height at its width, where that is one (`Input::rows_math`).
#[derive(Clone, Copy)]
struct Intrinsic {
    w: f64,
    h: f64,
    ratio: bool,
    ratio_only: bool,
    rows_math: u32,
}

impl Intrinsic {
    // …of no ratio.
    fn sized(w: f64, h: f64) -> Intrinsic {
        Intrinsic { w, h, ratio: false, ratio_only: false, rows_math: crate::layout::NO_MATH }
    }
    // …of a ratio alone.
    fn of_ratio(ratio: f64) -> Intrinsic {
        Intrinsic { ratio: true, ratio_only: true, ..Intrinsic::sized(ratio, 1.0) }
    }
    // An image's — an `<img>`'s decoded one, an inline `<svg>` — from its natural size: its dimensions, a missing one
    // through the view box's ratio else the default object size's, by the box's `zoom`; with no dimension, the view box as a
    // ratio only.
    fn of(n: NaturalSize, zoom: f64) -> Intrinsic {
        let i = |w: f64, h: f64, ratio: bool, ratio_only: bool| Intrinsic { ratio, ratio_only, ..Intrinsic::sized(w, h) };
        let [w, h] = n.sized_in(DEFAULT_OBJECT_SIZE.map(|v| v * zoom));
        match (n.width, n.height, n.view_box) {
            // (…none of a dimension of 0: its `aspect-ratio` stands in, an `auto && <ratio>` too, in Chrome and Firefox)
            (Some(_), Some(_), _) => i(w, h, n.ratio().is_some(), false),
            (None, None, Some((vw, vh))) => i(vw, vh, true, true),
            (_, _, vb) => i(w, h, vb.is_some(), false),
        }
    }
}
// What a list box's rows come to: the widest and the tallest, percentages of its width counted for nothing — and each row
// of percentage padding above and below, as the program of its height at that width.
#[derive(Default)]
struct Rows {
    widest: f64,
    tallest: f64,
    percent: Vec<Vec<f64>>,
}
// A label's lines, at each line break it holds (CR LF, CR or LF: `LABEL_BREAK_RE`).
fn split_label_lines(label: &[u16]) -> Vec<&[u16]> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < label.len() {
        if label[i] == 0x0D || label[i] == 0x0A {
            lines.push(&label[start..i]);
            i += if label[i] == 0x0D && label.get(i + 1) == Some(&0x0A) { 2 } else { 1 };
            start = i;
        } else {
            i += 1;
        }
    }
    lines.push(&label[start..]);
    lines
}
// Text collapsed as a line start (`collapseRun(text, el, true)`): a preserving mode drops its newlines, any other runs
// of white space to one space, none leading.
fn collapse_run(text: &[u16], mode: u8) -> Vec<u16> {
    if preserving(mode) {
        return text.iter().copied().filter(|&u| !matches!(u, 0x0A | 0x0D | 0x0C)).collect();
    }
    let mut out = Vec::with_capacity(text.len());
    for &u in text {
        if matches!(u, 0x20 | 0x09 | 0x0A | 0x0D | 0x0C) {
            if !out.is_empty() && out.last() != Some(&0x20) {
                out.push(0x20);
            } else if out.is_empty() {
                continue;
            }
        } else {
            out.push(u);
        }
    }
    out
}
// An svg `viewBox`: its width and height, where all four numbers are and both are positive (`parseViewBox`).
pub(crate) fn view_box(v: &str) -> Option<(f64, f64)> {
    let n: Vec<f64> = v.trim().split(|c: char| c.is_whitespace() || c == ',').filter(|p| !p.is_empty()).map(|p| p.parse::<f64>()).collect::<Result<_, _>>().ok()?;
    (n.len() == 4 && n.iter().all(|v| v.is_finite()) && n[2] > 0.0 && n[3] > 0.0).then(|| (n[2], n[3]))
}

// A table's structure (`tableGrid`): its rows in render order, its groups, captions and columns, and how many columns it
// has.
struct TableGrid {
    // (…the table's element — None for an ANONYMOUS table around misparented table boxes (CSS 2.1 §17.2.1), which has
    // none — and the element whose style it inherits and whose alignment its cells take: the table, or the block the
    // anonymous one is in)
    table: Option<NodeId>,
    container: NodeId,
    rows: Vec<GridRow>,
    groups: Vec<GridGroup>,
    captions: Vec<NodeId>,
    columns: Vec<NodeId>,
    // (…and each `<colgroup>` that defines its columns through `<col>` children, with them: its own border collapses
    // at the group's rim)
    column_groups: Vec<(NodeId, Vec<NodeId>)>,
    col_count: usize,
}
// A row — an element's, or an anonymous one around stray content — its group, its content, and its cells placed.
struct GridRow {
    el: Option<NodeId>,
    group: Option<usize>,
    nodes: Vec<NodeId>,
    pending: Vec<CellEl>,
    cells: Vec<GridCell>,
}
struct GridGroup {
    el: NodeId,
    first: i32,
    last: i32,
    // (…and, of an empty one, how many rows come before it: before the render order is made, the ones written before it)
    above: usize,
    // (…0 header, 1 body, 2 footer: the order a table renders its groups in, `rowGroupRankOf`)
    rank: u8,
}
#[derive(Clone)]
enum CellEl {
    El(NodeId),
    Anon(Vec<NodeId>),
}
struct GridCell {
    el: CellEl,
    col: usize,
    col_span: usize,
    row_span: usize,
    // (…in a collapsing table, the half-borders the grid resolves for it, top right bottom left)
    halves: Option<[f64; 4]>,
}
// A `span` / `colspan` / `rowspan` attribute (`spanAttr`): its integer, clamped to at least `min` (1 where `min` is 0 and
// there is none) and at most `max` — HTML's table processing model clamps a `colspan` and a `<col span>` to `SPAN_MAX`, a
// `rowspan` to `ROWSPAN_MAX`.
const SPAN_MAX: usize = 1000;
const ROWSPAN_MAX: usize = 65534;
fn span_attr(raw: Option<&str>, min: usize, max: usize) -> usize {
    let fallback = if min > 0 { min } else { 1 };
    let Some(raw) = raw else { return fallback };
    // (…JavaScript's `parseInt`: leading white space and a sign, then digits)
    let t = raw.trim_start();
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return fallback;
    }
    // (…past `max` the count is `max`, however many digits say so)
    let significant = t[..digits].trim_start_matches('0');
    let n = if significant.len() > 5 { usize::MAX } else { significant.parse::<usize>().unwrap_or(0) };
    if neg && n > 0 {
        return fallback;
    }
    n.max(min).min(max)
}
// A box's four sides as a collapsing table weighs them (`collapseSideW`), top right bottom left: the used width, 0 for
// `none`, and -1 for `hidden`, which suppresses whatever edge it meets on.
fn collapse_sides(style: &ComputedValues) -> [f64; 4] {
    use style::values::specified::BorderStyle;
    let bd = style.get_border();
    let side = |w: &style::values::computed::BorderSideWidth, s: BorderStyle| match s {
        BorderStyle::Hidden => -1.0,
        BorderStyle::None => 0.0,
        _ => w.0.to_f64_px(),
    };
    [
        side(&bd.border_top_width, bd.border_top_style),
        side(&bd.border_right_width, bd.border_right_style),
        side(&bd.border_bottom_width, bd.border_bottom_style),
        side(&bd.border_left_width, bd.border_left_style),
    ]
}
// Two borders meeting on one edge (`combineW`): a `hidden` either side suppresses it, else the wider wins.
fn combine(a: f64, b: f64) -> f64 {
    if a < 0.0 || b < 0.0 { -1.0 } else { a.max(b) }
}
// The half of an edge a box owns: none of a suppressed one.
fn half(w: f64) -> f64 {
    if w < 0.0 { 0.0 } else { w / 2.0 }
}
// A plain percentage — `50%`, no math function — as its fraction.
fn plain_percentage(lp: &LengthPercentage) -> Option<f64> {
    use style::values::computed::length_percentage::Unpacked;
    match lp.unpack() {
        Unpacked::Percentage(p) => Some(f32_exact(p.0)),
        _ => None,
    }
}
// How a block container's `align-content` places its contents (`Input::block_align`), a distributed value by its fallback
// alignment: `normal` at their start — and in the middle of a button, as Firefox and WebKit ship what csswg-drafts#14190
// resolved ("overrideable […] rules for centering contents of form controls via align-content"). HTML §15.5.2 declares
// `align-content: center` in the UA sheet for that, which would centre the rows of a `display: grid` button too, and leave
// one of `all: unset` uncentred; `getComputedStyle` reports `normal` in every engine.
fn block_align(style: &ComputedValues, button: bool) -> u8 {
    let flags = style.get_position().align_content.primary();
    let at = match align_kw(flags) {
        Kw::Normal if button => BLOCK_CENTER,
        Kw::Center | Kw::SpaceAround | Kw::SpaceEvenly => BLOCK_CENTER,
        Kw::End | Kw::FlexEnd | Kw::LastBaseline => BLOCK_END,
        _ => return 0,
    };
    at | if flags.flags().contains(AlignFlags::UNSAFE) { BLOCK_UNSAFE } else { 0 }
}
// How a cell's content sits in its row-tall box: 0 baseline, 1 top, 2 middle, 3 bottom — as its `align-content` says, and
// where that is `normal`, its `vertical-align` (CSS Box Alignment 3 §5.1.1).
fn cell_valign(style: &ComputedValues) -> u8 {
    match align_kw(style.get_position().align_content.primary()) {
        Kw::Normal => {}
        Kw::Baseline => return 0,
        _ => match block_align(style, false) & !BLOCK_UNSAFE {
            BLOCK_CENTER => return 2,
            BLOCK_END => return 3,
            _ => return 1,
        },
    }
    use style::values::generics::box_::{BaselineShiftKeyword, GenericBaselineShift as BaselineShift};
    use style::values::specified::box_::AlignmentBaseline;
    let b = style.get_box();
    match (&b.baseline_shift, b.alignment_baseline) {
        (BaselineShift::Keyword(BaselineShiftKeyword::Top), _) => 1,
        (BaselineShift::Keyword(BaselineShiftKeyword::Bottom), _) => 3,
        (_, AlignmentBaseline::Middle) => 2,
        _ => 0,
    }
}
// Is a text node white space alone to JavaScript's `trim` (the white space and line terminators it strips)?
fn js_trim_empty(text: &[u16]) -> bool {
    text.iter().all(|&u| matches!(u, 0x09 | 0x0A | 0x0B | 0x0C | 0x0D | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF))
}

// A flex or grid item: an element, an anonymous one around a run of bare text, or the line of the summary a `<details>`
// lacks.
enum FlexItem {
    Element(NodeId),
    SummaryLine,
    Text(Vec<NodeId>),
}

// How far the baseline of what is in an inline box is above its line's — and on a first line a `::first-line` styles,
// where a box aligned by its line height is elsewhere (`Walk::raise`): of that one the line's height is made, and the
// boxes are placed by the other.
type Raise = [f64; 2];
// A resolved `vertical-align`: its mode and the shift it declares.
#[derive(Clone, Copy)]
struct Va {
    mode: VaMode,
    px: f64,
}
impl Va {
    // …as the layout codes one from an edge of the LINE box, which its place on the baseline does not say
    // (`Run::line_mode`).
    fn line_mode(self) -> u8 {
        match self.mode {
            VaMode::Top => 1,
            VaMode::Bottom => 2,
            _ => 0,
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum VaMode {
    Shift,
    Top,
    Bottom,
    Middle,
    TextTop,
    TextBottom,
    // `-webkit-baseline-middle`: the box's own middle on the baseline
    BaselineMiddle,
}

// What `record_as` settles about a box before its record is built: its `clear` (0 none, 1 left, 2
// right, 3 both), which side it floats to (0 none, 1 left, 2 right), and whether it
// establishes a formatting context and spans the columns of the one it is in.
struct Fresh {
    clear: u8,
    floated: u8,
    bfc: bool,
    spans: bool,
}

// What a record is to the box that walks it: a box in flow, an out-of-flow one, a cell or a caption a table lays out.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Flow,
    OutOfFlow,
    Cell,
    Caption,
}

// What a block's element child is to its flow.
#[derive(Clone, Copy, PartialEq)]
enum Kid {
    Block,
    Float,
    OutOfFlow,
    // (…the first of a run of table boxes with no table around them — the `n`th of the block's anonymous tables — and
    // one of the rest of it)
    Table(usize),
    InTable,
    // (…an inline box holding a block-level box, which is broken around it: CSS 2.1 §9.2.1.1, `mixed_block`)
    Split,
    // (…the line of the summary a broken inline `<details>` lacks: `summary_line`)
    SummaryLine,
}

// What a block's child is to its flow (`flow_part`): nothing, white space that collapses away, inline content, or a box
// of its own there.
#[derive(Clone, Copy, PartialEq)]
enum FlowPart {
    Nothing,
    Space,
    Inline,
    Kid(Kid),
}

// One PIECE of an inline box broken around block-level boxes (CSS 2.1 §9.2.1.1): the children it holds — some of them
// pieces themselves — and whether it is the first piece and the last, which hold the box's start and end edges.
struct Piece {
    kids: Vec<NodeId>,
    first: bool,
    last: bool,
}

// What a mixed block's runs of inline content take from it (`mixed_block`): its font, its white space and wrap modes,
// its first-line indent and its line alignment.
struct RunLines {
    font: FontInfo,
    ws_mode: u8,
    wrap: u8,
    indent: Spec,
    indent_bits: u32,
    align: LineAlign,
}

// A mixed block's content as `mixed_block` breaks it up: runs of inline content, each with the pieces of broken inline
// boxes it holds, and the block-level boxes between them, each with the inline boxes it is broken out of, the outermost
// first.
enum Seg {
    Inline(Vec<NodeId>, Vec<(NodeId, Piece)>),
    Box(NodeId, Kid, Vec<NodeId>),
}

// …as it goes: the segments so far, the run of inline content it is in — whether there is anything in it to lay out —
// the inline boxes it is inside, and the block's runs of table boxes with no table around them.
#[derive(Default)]
struct Splitting {
    segs: Vec<Seg>,
    run: Vec<NodeId>,
    pieces: Vec<(NodeId, Piece)>,
    solid: bool,
    path: Vec<NodeId>,
    tables: Vec<Vec<NodeId>>,
    open_table: bool,
}

impl Splitting {
    fn piece(&mut self, el: NodeId) -> &mut Piece {
        &mut self.pieces.iter_mut().rev().find(|(p, _)| *p == el).expect("an open piece").1
    }
    // A child in the run, in the piece of the innermost inline box it is in.
    fn place(&mut self, c: NodeId) {
        match self.path.last().copied() {
            Some(el) => self.piece(el).kids.push(c),
            None => self.run.push(c),
        }
    }
    // The run ended by a block-level box: a segment, unless nothing in it is laid out — white space that collapses in
    // the middle pieces of the boxes it is inside — and the next run opened in the next pieces of those boxes.
    fn break_run(&mut self) {
        let run = std::mem::take(&mut self.run);
        let pieces = std::mem::take(&mut self.pieces);
        if self.solid {
            self.segs.push(Seg::Inline(run, pieces));
        }
        self.solid = false;
        for (k, &el) in self.path.iter().enumerate() {
            if k == 0 {
                self.run.push(el);
            }
            self.pieces.push((el, Piece { kids: self.path.get(k + 1).copied().into_iter().collect(), first: false, last: false }));
        }
    }
}

// Where the streams stood, for an attempt to be taken back to.
#[derive(Clone)]
struct Mark {
    inputs: usize,
    runs: usize,
    grids: usize,
    spliced: usize,
    entries: usize,
    inlines: usize,
    maths: usize,
    math_index: usize,
}

// A text block's inline content as its gather builds it: the block's style (its tab stops, what an inline's font is
// taken against), the runs so far, and whether any of them makes a line.
struct Gather<'s> {
    block: &'s ComputedValues,
    // (…the text block's record, which an out-of-flow box among the lines hangs under)
    idx: i32,
    runs: Vec<Pending>,
    makes_line: bool,
    // (…the floats among them, which an anonymous run that makes no line hands back to its block)
    floats: Vec<NodeId>,
    // The `position: relative` offsets of the inline boxes the gather is inside, summed.
    rel: Option<Rel>,
    // …and whether one of them isolates its content (`isolates`).
    isolated: bool,
    // The pieces of the inline boxes broken around block-level boxes (`mixed_block`) the run holds, by element.
    pieces: Vec<(NodeId, Piece)>,
    // Whether the lines' dominant baseline is `central` (`Walk::central_baseline`).
    central: bool,
    // What a `::first-line` makes of the first of them, and the `::first-letter` on it.
    first: Option<FirstStyles>,
    letter: Option<Lettered>,
    // Of a ruby's base or annotation, the floats in it, which are the block's its line is in (CSS Ruby 1 §2: "trapped by the ruby
    // container's containing block").
    hoisted: Option<Vec<NodeId>>,
}

// What `first_line` makes of the lines of a block.
fn first_styles(first_line: Option<&FirstLine>) -> Option<FirstStyles> {
    Some(FirstStyles { root: first_line?.root.clone(), boxes: FxHashMap::default() })
}
// Whether text is as wide and as tall in one style as in another: its font, its spacing and the marks beside it.
fn same_type(a: &ComputedValues, b: &ComputedValues) -> bool {
    let (s, t) = (a.get_inherited_text(), b.get_inherited_text());
    a.get_font() == b.get_font() && s.letter_spacing == t.letter_spacing && s.word_spacing == t.word_spacing && s.text_emphasis_style == t.text_emphasis_style && s.text_emphasis_position == t.text_emphasis_position
}

// A chain of relative offsets as the layout resolves it against the block laying the lines out: `x + xf × W` across, and
// down `y + yf × H` where H is definite and `yi` where it is not, with a comparison's share as a program per axis.
#[derive(Clone, Default)]
struct Rel {
    x: f64,
    xf: f64,
    y: f64,
    yf: f64,
    yi: f64,
    xm: Option<Vec<f64>>,
    ym: Option<Vec<f64>>,
}

impl Rel {
    fn plus(&self, o: &Rel) -> Rel {
        let sum = |a: &Option<Vec<f64>>, b: &Option<Vec<f64>>| match (a, b) {
            (Some(a), Some(b)) => Some([&a[..], &b[..], &[MATH_SUM, 0.0, 0.0]].concat()),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        Rel {
            x: self.x + o.x,
            xf: self.xf + o.xf,
            y: self.y + o.y,
            yf: self.yf + o.yf,
            yi: self.yi + o.yi,
            xm: sum(&self.xm, &o.xm),
            ym: sum(&self.ym, &o.ym),
        }
    }
}

// A run before its block commits it: its inline box is named by the gather's entry, tabled at the commit.
enum Pending {
    // (…with the element each part of it was written in, as `[(offset, nid)]` — the painter's colour and font — and
    // where each part came from: `Source`)
    // (…and whether some of its characters are set in faces other than its own, which raise the lines they are on:
    // `other_faces`)
    // (…and whether an inline box around it isolates it: `Run::isolated`)
    // (…and its text on a first line, where a `::first-line` has another `text-transform`)
    // (…and where a justified line has its room: `Run::justify`)
    Text { font: FontInfo, text: Vec<u16>, first: Option<Vec<u16>>, wrap: u8, ws: u8, shift: Raise, faces: bool, owners: Vec<(u32, f64)>, sources: Vec<Source>, isolated: bool, justify: Justify },
    // (…and its strut on a first line a `::first-line` styles: `FontInfo::first`)
    Open { plain: f64, ws: u8, entry: usize, first: Option<[f64; 2]> },
    Close { plain: f64, ws: u8, entry: usize, lands: bool },
    Br { ws: u8, clear: u8, entry: usize },
    Wbr { ws: u8, entry: usize },
    // An out-of-flow box's static position: where the flow reached it, on this line.
    Oof { ws: u8, rec: i32, rel: Option<Rel> },
    // A float, placed where the lines reach it.
    Float { ws: u8, rec: i32 },
    // An atomic inline, hung by its `vertical-align`: a baseline shift, an alignment against the parent's font (its
    // code and the parent-font figure it reads), or a line-relative mode (1 top, 2 bottom).
    // (…and, a ruby's, the text of its base, which the line breaks beside: `layout::ruby`)
    Atomic { ws: u8, rec: i32, shift: f64, moved: f64, code: u8, figure: f64, line_mode: u8, text: RunText },
}

// An inline box's edges as its entry and its runs carry them (`Walk::entry`): the margins, the border + padding
// sides, the borders, each side's fraction of the
// block's width, each side's program in the table's order (ml, left, right, mr, top, bottom), and the four horizontal
// ones at NO basis.
#[derive(Default)]
struct Edges {
    ml: f64,
    mr: f64,
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
    bt: f64,
    br: f64,
    bb: f64,
    bl: f64,
    f_ml: f64,
    f_left: f64,
    f_right: f64,
    f_mr: f64,
    f_top: f64,
    f_bottom: f64,
    math: [Option<Vec<f64>>; 6],
    plain_ml: f64,
    plain_left: f64,
    plain_right: f64,
    plain_mr: f64,
}

impl Edges {
    fn of(style: &ComputedValues) -> Result<Edges, &'static str> {
        let (edges, _) = edge_lps(style)?;
        let [bt, br, bb, bl] = used_borders(style);
        let parts = if !edges.iter().flatten().any(|lp| lp.has_percentage()) {
            EdgeParts::at(&edges, 0.0)?
        } else {
            EdgeParts::linear(&edges)?.map_or_else(|| EdgeParts::clamped(&edges), Ok)?
        };
        let plain = EdgeParts::values(&edges, 0.0)?;
        // (…a padding's program carries its border back in, as the table's sides are border + padding.)
        let side = |k: usize, border: f64| {
            parts.prog[k].as_ref().map(|prog| {
                let mut prog = prog.clone();
                if border != 0.0 {
                    prog.extend([MATH_LINE, border, 0.0, MATH_SUM, 0.0, 0.0]);
                }
                prog
            })
        };
        Ok(Edges {
            ml: parts.px[3],
            mr: parts.px[1],
            left: parts.px[7] + bl,
            right: parts.px[5] + br,
            top: parts.px[4] + bt,
            bottom: parts.px[6] + bb,
            bt,
            br,
            bb,
            bl,
            f_ml: parts.frac[3],
            f_left: parts.frac[7],
            f_right: parts.frac[5],
            f_mr: parts.frac[1],
            f_top: parts.frac[4],
            f_bottom: parts.frac[6],
            math: [side(3, 0.0), side(7, bl), side(5, br), side(1, 0.0), side(4, bt), side(6, bb)],
            plain_ml: plain[3],
            plain_left: plain[7] + bl,
            plain_right: plain[5] + br,
            plain_mr: plain[1],
        })
    }
    // …those of one piece of a box broken in pieces: its start edges on the first and its end edges on the last, by its
    // own direction (CSS Break 3 `box-decoration-break: slice`, the initial value).
    fn slice(mut self, first: bool, last: bool, rtl: bool) -> Edges {
        let (keep_left, keep_right) = if rtl { (last, first) } else { (first, last) };
        if !keep_left {
            (self.ml, self.left, self.bl, self.f_ml, self.f_left, self.plain_ml, self.plain_left) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            (self.math[0], self.math[1]) = (None, None);
        }
        if !keep_right {
            (self.mr, self.right, self.br, self.f_mr, self.f_right, self.plain_mr, self.plain_right) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            (self.math[2], self.math[3]) = (None, None);
        }
        self
    }
}

// Whether each piece of a box broken in pieces has all its edges.
fn clones(cs: &ComputedValues) -> bool {
    cs.get_border().box_decoration_break == style::computed_values::box_decoration_break::T::Clone
}

// A block's font as its runs and its line box take it.
#[derive(Clone, Copy, PartialEq)]
struct FontInfo {
    face: i32,
    size: f64,
    ls: f64,
    ws: f64,
    lh: f64,
    // (…and whether that line-height is `normal`: only then do the faces other than its own raise a line, `other_faces`)
    lh_normal: bool,
    asc: f64,
    // …its CONTENT box's ascent and height (the face's ascent and descent at its size, each rounded): where its text's
    // glyphs are, which a range's rects of it report.
    content_asc: f64,
    content_h: f64,
    tab_px: f64,
    tab_min: f64,
    // (…and whether `asc` reaches to the middle of its content box rather than to its alphabetic baseline: on a line
    // whose dominant baseline is `central`, `centred`)
    central: bool,
    // How far over and under its baseline the marks beside its text need the line to reach (emphasis.rs `room`).
    marks: crate::emphasis::Room,
    // …and what it is on a first line a `::first-line` styles (`FirstLine`): none elsewhere.
    first: Option<FirstFont>,
}
// …which is as much of a font as a first line has of its own.
#[derive(Clone, Copy, PartialEq)]
struct FirstFont {
    face: i32,
    size: f64,
    ls: f64,
    ws: f64,
    lh: f64,
    asc: f64,
    content_asc: f64,
    content_h: f64,
    tab_px: f64,
    tab_min: f64,
    marks: crate::emphasis::Room,
}
impl FirstFont {
    // …a text's figures there, raised by `shift` (`Run::on_first_line`).
    fn figures(&self, shift: f64) -> [f64; crate::layout::FIRST_FIGURES] {
        let [lh, asc] = self.marks.line(self.lh, self.asc);
        [lh, asc + shift, f64::from(self.face), self.size, self.ls, self.ws, self.tab_px, self.tab_min, shift, f64::NAN]
    }
}
impl FontInfo {
    // What it is on such a first line, in a box raised by `raise`: none where that is what it is on any line.
    fn first_font(&self, raise: Raise) -> Option<FirstFont> {
        self.first.or_else(|| (raise[0] != raise[1]).then(|| self.as_first()))
    }
    // It as a first line's.
    fn as_first(&self) -> FirstFont {
        let FontInfo { face, size, ls, ws, lh, asc, content_asc, content_h, tab_px, tab_min, marks, .. } = *self;
        FirstFont { face, size, ls, ws, lh, asc, content_asc, content_h, tab_px, tab_min, marks }
    }
    // …its line height and its ascent there,
    fn on_first_line(&self, raise: Raise) -> Option<[f64; 2]> {
        self.first_font(raise).map(|f| [f.lh, f.asc + raise[1]])
    }
    // …and the height and the ascent of its content box.
    fn content_on_first_line(&self, raise: Raise) -> Option<[f64; 2]> {
        self.first_font(raise).map(|f| {
            let [h, asc] = self.content_as(&f);
            [h, raise[1] + asc]
        })
    }
    fn content_as(&self, first: &FirstFont) -> [f64; 2] {
        [first.content_h, if self.central { central_ascent(first.content_h) } else { first.content_asc }]
    }
    // The same font with a content box of no height, on its baseline.
    fn of_no_height(self) -> FontInfo {
        FontInfo { content_asc: 0.0, content_h: 0.0, first: self.first.map(|f| FirstFont { content_asc: 0.0, content_h: 0.0, ..f }), ..self }
    }
    // How tall a line of `text` is in it: its own, raised where that is `normal` to the other faces the characters are set in.
    fn line_of(&self, text: &[u16], ws_mode: u8) -> f64 {
        if !self.lh_normal || !(has_content(text) || white_space_only_is_content(text, ws_mode)) {
            return self.lh;
        }
        let others = crate::font::with_font(self.face, |m| m.run_vmax(text, self.size, self.central)).flatten();
        others.map_or(self.lh, |(asc, desc)| asc.max(self.asc) + desc.max(self.lh - self.asc))
    }
    // The same font on a line whose dominant baseline is `central` (`Walk::central_baseline`), where a box's baseline is
    // the middle of its content box (CSS Inline 3 §4.1) — split as Blink's `FontMetrics` splits it, the odd pixel above.
    fn centred(self, central: bool) -> FontInfo {
        if !central {
            return self;
        }
        let drop = self.content_asc - central_ascent(self.content_h);
        let first = self.first.map(|f| FirstFont {
            asc: f.asc - (f.content_asc - central_ascent(f.content_h)),
            marks: f.marks.central(f.size),
            ..f
        });
        FontInfo { asc: self.asc - drop, central, marks: self.marks.central(self.size), first, ..self }
    }
    // How far below the baseline its line aligns its glyphs' alphabetic baseline is, which they are drawn on.
    fn alphabetic_drop(&self) -> f64 {
        if self.central { self.content_asc - central_ascent(self.content_h) } else { 0.0 }
    }
}

// The white-space modes a record and a run carry.
const WS_NORMAL: u8 = 0;
const WS_NOWRAP: u8 = 1;
const WS_PRE: u8 = 2;
const WS_PRE_WRAP: u8 = 3;
pub(crate) const WS_PRE_LINE: u8 = 4;
pub(crate) const WS_BREAK_SPACES: u8 = 5;

// The elements HTML gives a formatting context of their own whatever their `display`: the widgets and the replaced
// elements.
const OWN_CONTEXT_TAGS: &[&str] = &[
    "button", "input", "select", "textarea", "fieldset", "meter", "progress", "marquee", "img", "canvas", "video", "audio",
    "object", "embed", "iframe", "frame", "svg", crate::content_images::TAG, crate::view_transitions::TAG,
];
// Whether an element has an INTRINSIC size — a replaced element or a control, sized from data or UA rules — which is
// what makes a box replaced: by its tag, but an `<object>` showing its fallback content is no replaced element at all.
pub(crate) fn replaced_or_control(arena: &RealmArena, id: NodeId, node: &crate::dom::NodeData) -> bool {
    match node.rendering_tag() {
        "object" => !crate::rendered::object_shows_fallback(node),
        "img" | "input" => fallback_text(arena, id, node).is_none() && !plain_toggle(arena, id, node),
        tag => matches!(
            tag,
            "select" | "textarea" | "meter" | "progress" | "canvas" | "video" | "audio" | "embed" | "iframe" | "frame" | "svg" | crate::content_images::TAG | crate::view_transitions::TAG
        ),
    }
}
// Whether an element is a checkbox or a radio button, and of `appearance: none`: a box like any other, whose content is its
// `::before` and `::after` (HTML leaves the primitive appearance of one to be detailed; Chrome and Firefox) — a native
// one's widget is all there is of it.
fn plain_toggle(arena: &RealmArena, id: NodeId, node: &crate::dom::NodeData) -> bool {
    is_toggle(node) && crate::style::primary_style(arena, id).is_some_and(|s| s.get_box().clone_appearance() == style::values::computed::Appearance::None)
}
fn is_toggle(node: &crate::dom::NodeData) -> bool {
    is_input(node, &["checkbox", "radio"])
}
// …and a select, one that draws the arrow of a drop-down: of its native appearance.
pub(crate) fn native_drop_down(node: &crate::dom::NodeData, style: &ComputedValues) -> bool {
    node.is_html_named("select") && style.get_box().clone_appearance() != style::values::computed::Appearance::None
}
// The room a drop-down's arrow takes beside its widest option, and at the end of the line of the one it shows.
const SELECT_ARROW: f64 = 20.0;
pub(crate) const DROP_DOWN_ARROW: f64 = 16.0;
// …a textarea's scroll bar.
const SCROLL_BAR: f64 = 15.0;
// …and a number field's spinner beside its digits.
const NUMBER_SPINNER: f64 = 15.0;
// The room beside the line of the control `id`, of style `style`, a spinner takes: a number field's, but of `appearance:
// textfield`, or where its `::-webkit-inner-spin-button` is of no appearance or no box, as the walk found that — what pages ask for
// in Firefox and in Chrome to have none, most of them at once. (CSS UI and HTML say nothing of it; Chrome leaves the room of a
// `textfield` empty, and Firefox knows no such pseudo-element.)
pub(crate) fn spinner_room(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> f64 {
    use style::values::computed::Appearance;
    if !arena.get(id).is_some_and(|n| is_input(n, &["number"])) || style.get_box().clone_appearance() == Appearance::Textfield {
        return 0.0;
    }
    let walked = arena.walked_lazily.borrow();
    let spinner = walked.get(&id).and_then(|styles| styles.iter().find(|(pseudo, _)| *pseudo == style::selector_parser::PseudoElement::InnerSpinButton));
    let hidden = spinner.is_some_and(|(_, s)| s.get_box().clone_appearance() == Appearance::None || s.get_box().clone_display().is_none());
    if hidden { 0.0 } else { NUMBER_SPINNER * f64::from(style.effective_zoom.value()) }
}
// The characters the numbers a number field takes are written in: the longest integer part of its `min`, `max` and `step`
// and the longest fraction, with the point before it — of a number JavaScript writes with a positive exponent, its
// significant digits. None where one of the bounds is missing or its step is `any`: such a field is as wide as one without
// bounds. (HTML leaves it to the engine; Chrome and Firefox alike.)
fn number_columns(node: &crate::dom::NodeData) -> Option<f64> {
    let number = |name: &str| node.get_attr(name).and_then(crate::input_value::parse_float);
    if node.get_attr("step").is_some_and(|s| s.eq_ignore_ascii_case("any")) {
        return None;
    }
    let written = [number("min")?, number("max")?, number("step").unwrap_or(1.0)].map(|n| {
        // (…a −0 as the 0 it is)
        if n.abs() < 1e21 { (n + 0.0).to_string() } else { format!("{n:e}").split('e').next().unwrap_or_default().replace('.', "") }
    });
    let parts = written.iter().map(|n| n.split_once('.').unwrap_or((n, "")));
    let (whole, fraction) = parts.fold((0, 0), |(w, f), (whole, fraction)| (w.max(whole.len()), f.max(fraction.len())));
    Some((whole + fraction + usize::from(fraction > 0)) as f64)
}
// …and whether that size is its content's, which size containment sets aside: a control's is its label's, its options' or
// its image's, where it has any, and otherwise the UA's own (Chrome and Firefox: a contained text field or checkbox is as
// large as any).
fn sized_by_content(node: &crate::dom::NodeData, style: &ComputedValues) -> bool {
    match node.rendering_tag() {
        "textarea" => false,
        "input" => labelled_input(node) || fits_field(node, style),
        _ => true,
    }
}
// Whether an `<input>` shows a label of its own, an image or a button beside the names of its files, no line of text to edit.
fn labelled_input(node: &crate::dom::NodeData) -> bool {
    is_input(node, &["submit", "reset", "button", "image", "file"])
}
// Whether a control is an "element with default preferred size" (HTML §15.5) that takes its content's instead: CSS Forms 1
// §7.1 `field-sizing: content`, on a field that shows text, a `<select>` and a `<textarea>`. (HTML leaves a file field to
// the engine: Firefox's is as wide either way.)
fn fits_field(node: &crate::dom::NodeData, style: &ComputedValues) -> bool {
    style.get_ui().clone_field_sizing() == style::computed_values::field_sizing::T::Content
        && match node.rendering_tag() {
            "input" => edits_line(node),
            tag => matches!(tag, "select" | "textarea"),
        }
}
// Whether an `<input>` holds a line of text to edit, which its inner editor scrolls.
pub(crate) fn edits_line(node: &crate::dom::NodeData) -> bool {
    node.rendering_tag() == "input" && matches!(node.input_type(), "text" | "search" | "url" | "tel" | "email" | "password" | "number")
}
// The least a field sized to its content is across, its caret's width, whatever it shows (Chrome; HTML §15.5.6 and §15.5.18
// let it count, and Firefox counts none).
const CARET: f64 = 1.0;
// …or no natural size at all but the one the UA style declares for it (HTML §15.5; Chrome and Firefox).
fn sized_by_style(node: &crate::dom::NodeData) -> bool {
    matches!(node.rendering_tag(), "progress" | "meter") || is_input(node, &["color"])
}
fn is_input(node: &crate::dom::NodeData, types: &[&str]) -> bool {
    node.rendering_tag() == "input" && node.get_attr("type").is_some_and(|t| types.iter().any(|of| t.eq_ignore_ascii_case(of)))
}
// What an `<img>` that does not represent an image renders instead (HTML §15.4.4 "Images"): with alt text, a
// NON-REPLACED phrasing element whose content is that text — its dimension attributes and `width` ignored as an inline's
// are — or None where it is a replaced element all the same: one that represents an image; one whose image is coming
// (img-replaced-box-while-loading: a replaced box while it loads, sized or not); one whose two dimensions are both given
// (its attributes' or its style's) in a document in quirks mode; and one with no alt text, which renders as a replaced
// box of no natural size where it represents nothing (`img_represents_nothing`) and Chrome's 16x16 where its image is
// broken. Chrome and Firefox both: `<img alt="hello" width=100 height=50 style="width:30px">` broken is a run of
// "hello" (Chrome 48x18 with its icon, Firefox 38x22).
// An image button (`<input type=image>`) likewise, an inline-block its size properties do apply to — labelled by its
// `title`, else `Submit`, where it has no `alt` at all (Chrome; Firefox says `Submit Query` whatever its title).
pub(crate) fn fallback_text(arena: &RealmArena, id: NodeId, node: &crate::dom::NodeData) -> Option<Vec<u16>> {
    let button = match node.rendering_tag() {
        "img" => false,
        "input" if node.input_type() == "image" => true,
        _ => return None,
    };
    if node.natural_size.is_some() {
        return None;
    }
    let text = match node.plain_attr_units("alt") {
        None if button => node.plain_attr_units("title").filter(|t| !t.is_empty()).unwrap_or_else(|| "Submit".encode_utf16().collect()),
        alt => alt?,
    };
    if text.is_empty() {
        return None;
    }
    if arena.image_pending(id) {
        return None;
    }
    use style::values::generics::length::GenericSize as Size;
    let sized = || {
        crate::style::primary_style(arena, id).is_some_and(|s| {
            let p = s.get_position();
            !matches!(p.width, Size::Auto) && !matches!(p.height, Size::Auto)
        })
    };
    let quirks = || arena.document_mode(Some(arena.shadow_including_root(id))).0;
    (!(sized() && quirks())).then_some(text)
}
// The `label` an `<option>` in a list box shows in place of its text (HTML §15.5.16: "rendered by displaying the element's
// label").
fn option_label(arena: &RealmArena, id: NodeId, node: &crate::dom::NodeData) -> Option<Vec<u16>> {
    let label = node.plain_attr_units("label").filter(|l| !l.is_empty())?;
    arena.option_select(id).is_some_and(|select| arena.is_list_box(select) || arena.base_picker_of(select).is_some()).then_some(label)
}
// …and the text of a customizable select's button, where the page gives it none: the label of the option it shows (HTML
// §15.5.16 "select fallback button text").
fn button_text(arena: &RealmArena, id: NodeId, node: &crate::dom::NodeData) -> Option<Vec<u16>> {
    let picker = node.pseudo_box(PICKER)?;
    let text = (node.assigned.first() == Some(&picker)).then(|| arena.shown_text(id))?.map(|(text, _)| text).unwrap_or_default();
    if !text.is_empty() {
        return Some(text);
    }
    // (…a box of its own where that is empty too, with the gap between it and the icon: Chrome)
    let icon = crate::style::generated_style(arena, id, crate::dom::PICKER_ICON)?;
    (!icon.get_box().clone_display().is_none()).then(|| vec![0x200B])
}
// Whether an `<img>` with no image REPRESENTS NOTHING (HTML §4.8.4.4): its alt text empty, or none and no source — a
// replaced box of no natural size, as Chrome lays it out: 0x0 with no sizes given, a declared axis kept and the other 0
// (Chrome: `width: 100px` 100x0, `height: 40px` 0x40), atomic on its line.
fn img_represents_nothing(node: &crate::dom::NodeData) -> bool {
    match node.plain_attr("alt") {
        Some(alt) => alt.is_empty(),
        None => node.get_attr("src").is_none_or(str::is_empty),
    }
}
// …and HTML's WIDGETS, whose box the UA decides however the page spells a block-level `display` (a
// `<button style="display: table">` is a flow-root block).
pub(crate) fn widget_tag(tag: &str) -> bool {
    matches!(tag, "button" | "input" | "select" | "textarea" | "fieldset" | "meter" | "progress" | "marquee")
}

// In which axes, [x, y], a replaced box is COMPRESSIBLE (CSS Sizing 3 §5.2.2): sized by a percentage width or height there —
// or across, any but a form control, a `<meter>` or a `<progress>`, as Chrome and Firefox have it, by a percentage `max-width`,
// whatever width it declares; a percentage `max-height` compresses nothing in either (an image of `max-height: 40%` in a
// 100px column is 40 tall in both, wherever its siblings crowd it) — and no control like a button, whose label is its content,
// nor one sized to its content (CSS Forms 1 §7.1: "the UA must stop treating the element as a replaced element for
// min-content contribution"; Chrome, where Firefox compresses it).
fn compressible(rec: &Input, node: &crate::dom::NodeData, style: &ComputedValues) -> [bool; 2] {
    let percentage = |k: usize| !rec.stretch_sizes[k] && !rec.pct_sizes[k].is_nan() || rec.pct_math[k] != crate::layout::NO_MATH;
    let incompressible = is_input(node, &["button", "reset", "submit", "color"]) || fits_field(node, style);
    // (…`pct_sizes` holds width, height, min-width, max-width, min-height, max-height)
    [!incompressible && (percentage(0) || (!rec.form_control && percentage(3))), !incompressible && percentage(1)]
}

impl<'a> Walk<'a> {
    // A record goes in — and where each stream stands as it does (`Extent`).
    fn push_record(&mut self, rec: Input) {
        // (…an anonymous box's none)
        let element = NodeId::from_i64(rec.nid as i64).filter(|_| rec.nid >= 0.0);
        let traits = element.and_then(|id| Some(Traits::of(self.arena, id, &*self.raw_style(id).ok()?)));
        self.extents.push(Extent { start: self.stream_ends(), end: None, ctx: None, traits: traits.unwrap_or_default() });
        self.inputs.push(rec);
    }
    // Where the run, grid and inline streams stand.
    fn stream_ends(&self) -> [usize; 3] {
        [self.runs.len(), self.grids.len(), self.inlines.len()]
    }

    // The root element's box. A floated or absolutely positioned root is no float and no out-of-flow box of anything —
    // there is nothing around it — but it is sized and placed as one in the viewport: shrink-to-fit, at the side it
    // floats to, or by its insets as an absolutely positioned box is (Chrome: `html { position: absolute; top: 10px;
    // left: 20px }` holding "hello world" is 121.61 wide at (20, 10); with `inset: 0` it is the viewport).
    fn root(&mut self, root: NodeId) -> Step {
        let style = self.style(root)?;
        let b = style.get_box();
        let positioned = matches!(b.clone_position(), Position::Absolute | Position::Fixed);
        self.record(root, -1)?;
        let fits = if positioned {
            crate::layout::ROOT_POSITIONED
        } else {
            match b.clone_float() {
                Float::None => return Ok(()),
                Float::Right | Float::InlineEnd if !starts_at_right(&style) => crate::layout::ROOT_FLOAT_RIGHT,
                Float::Left | Float::InlineStart if starts_at_right(&style) => crate::layout::ROOT_FLOAT_RIGHT,
                _ => crate::layout::ROOT_FLOAT_LEFT,
            }
        };
        if positioned {
            self.positioned(root, 0, None, &style)?;
        }
        self.inputs[0].fits_content = fits;
        Ok(())
    }

    // The offset of `prog` in the pass's math table, entered once; NO_MATH for none.
    fn math(&mut self, prog: Option<&[f64]>) -> u32 {
        let Some(prog) = prog else { return crate::layout::NO_MATH };
        let key: Vec<u64> = prog.iter().map(|v| v.to_bits()).collect();
        if let Some(&at) = self.math_index.get(&key) {
            return at;
        }
        let at = self.maths.len() as u32;
        self.maths.push((prog.len() / 3) as f64);
        self.maths.extend_from_slice(prog);
        self.math_index.insert(key, at);
        at
    }

    // A node's style — an element's, or a generated box's: its element's `::before` / `::after` / `::marker` — as the walk
    // reads it: in the frame of its box (writing_modes.rs `logical_view`), and the computed style itself on a page no
    // vertical writing mode has reached (`RealmArena::vertical_seen`). The flag is safe to read per node because the walk
    // reads a box's style before any of its descendants', so the first vertical one is seen before a box laid out in it is
    // asked for — and a vertical principal writing mode, which the root is laid out in, raises it before the walk begins.
    fn style(&self, id: NodeId) -> Result<Arc<ComputedValues>, &'static str> {
        let raw = self.raw_style(id)?;
        if !raw.writing_mode.is_vertical() && !self.arena.vertical_seen.get() {
            return Ok(raw);
        }
        self.arena.vertical_seen.set(true);
        let outer = self.outer_wm(id);
        let key = (&*raw as *const ComputedValues as usize, outer);
        if let Some((_, view)) = self.logical.borrow().get(&key).filter(|(held, _)| Arc::ptr_eq(held, &raw)) {
            return Ok(view.clone());
        }
        let Some(engine) = self.engine else { return Ok(raw) };
        let view = crate::writing_modes::logical_view(engine.device(), &raw, outer);
        self.logical.borrow_mut().insert(key, (raw, view.clone()));
        Ok(view)
    }
    // …as the style engine computed it, its properties physical.
    fn raw_style(&self, id: NodeId) -> Result<Arc<ComputedValues>, &'static str> {
        match self.generated.box_info(id) {
            Some((origin, MARKER, _)) => self.generated.marker_style(origin).ok_or("unstyled"),
            Some((_, FIRST_LETTER, _)) => crate::style::letter_style(self.arena, id).ok_or("unstyled"),
            Some((_, IMAGE, _)) => crate::style::image_style(self.arena, id).ok_or("unstyled"),
            Some((origin, which, _)) => crate::style::generated_style(self.arena, origin, which).ok_or("unstyled"),
            None => crate::style::primary_style(self.arena, id).ok_or("unstyled"),
        }
    }
    // The writing mode of a node's box (writing_modes.rs `WM_*`), and of the flow it is laid out in: its parent's — the
    // initial containing block's, the principal writing mode, for the pass root.
    fn wm(&self, id: NodeId) -> u8 {
        self.raw_style(id).map_or(crate::writing_modes::WM_HORIZONTAL_TB, |s| crate::writing_modes::wm_of(&s))
    }
    fn outer_wm(&self, id: NodeId) -> u8 {
        if !self.arena.vertical_seen.get() {
            return crate::writing_modes::WM_HORIZONTAL_TB;
        }
        match self.layout_parent(id) {
            _ if id == self.root => principal_wm(self.arena, id),
            Some(p) => self.wm(p),
            None => crate::writing_modes::WM_HORIZONTAL_TB,
        }
    }
    // Whether the lines of the block of record `idx` and (logical) style `style` align on the `central` baseline: the
    // dominant baseline of a vertical typographic mode — `vertical-rl` / `vertical-lr` under a `text-orientation` of
    // `mixed` or `upright` — where every other mode's is the alphabetic one (CSS Inline 3 §4.1 `dominant-baseline: auto`;
    // Chrome and Firefox line up the middles of a 16px and a 32px run's boxes there).
    fn central_baseline(&self, idx: i32, style: &ComputedValues) -> bool {
        central_lines(self.inputs[idx as usize].wm, style)
    }
    // The principal writing mode's flow, the initial containing block's, in the frame of writing mode `frame`.
    fn principal_flow(&self, frame: u8) -> Flow {
        self.principal.as_deref().map_or(Flow { starts: [Side::Left, Side::Top], vertical: false, line_left: Side::Left }, |s| Flow::in_frame(s, frame))
    }
    // …and the sides its flow starts and ends at, in that flow's frame (`flow_sides_in`).
    fn own_sides(&self, id: NodeId) -> [Side; 4] {
        self.raw_style(id).map_or([Side::Top, Side::Bottom, Side::Left, Side::Right], |raw| flow_sides_in(&raw, self.outer_wm(id)))
    }

    // A node the walk lays out: the arena's, or the text a generated box holds.
    fn get(&self, id: NodeId) -> Option<&'a crate::dom::NodeData> {
        if id.generation == GENERATED_TEXT {
            return self.generated.text(id);
        }
        self.arena.get(id)
    }
    fn node(&self, id: NodeId) -> &'a crate::dom::NodeData {
        self.get(id).expect("a walked node is live")
    }
    // …and its parent in the FLAT tree (the style engine's `traversal_parent`): a slotted node's slot,
    // a shadow tree's top-level node's host — none for a host's child no slot takes — and a generated box's the
    // element it is of, which no tree says.
    fn parent_of(&self, id: NodeId) -> Option<NodeId> {
        if let Some((origin, ..)) = self.generated.box_info(id) {
            return Some(origin);
        }
        // (…a generated box's text, which the arena does not hold, is its box's)
        if id.generation == GENERATED_TEXT {
            return self.node(id).parent;
        }
        crate::geometry::flat_parent(self.arena, id)
    }

    // The element's children the flow lays out, in order (`layoutChildren`) — its FLAT tree's: a host's shadow tree, a
    // slot's assigned nodes (its own children where it has none) — its `::before` box first and its `::after` box last,
    // and a generated box's, its text. A
    // `display: contents` child generates NO box: it is replaced by its own children, in its place (CSS Display 3
    // §3.1), so the plain name is the one that looks through — every box-level enumeration asks it.
    // (…but a fieldset's rendered legend, which is no part of its content: `legend_record`; nor is text beside its options
    // a select's: Chrome and Firefox — and none of a box that skips them, until something asks for one: content_visibility.rs)
    fn children(&self, id: NodeId) -> std::vec::IntoIter<NodeId> {
        let mut out = Vec::new();
        if self.arena.content_visibility.may_skip() && self.raw_style(id).is_ok_and(|s| crate::content_visibility::leaves_out(self.arena, id, &s)) {
            return out.into_iter();
        }
        self.push_children(id, &mut out);
        match self.node(id).rendering_tag() {
            "fieldset" => out.retain(|&c| !self.rendered_legend(c)),
            "select" => out.retain(|&c| self.node(c).kind != NodeKind::Text),
            _ => {}
        }
        out.into_iter()
    }
    fn push_children(&self, id: NodeId, out: &mut Vec<NodeId>) {
        let (first, kids, last) = match self.generated.box_info(id) {
            Some((.., text)) => {
                let st = self.generated.state.borrow();
                if let Some(more) = st.more.get(&id) {
                    return out.extend(text.iter().chain(more));
                }
                ([text, None, None], &[][..], [None; 2])
            }
            None => {
                let [before, after, marker, checkmark, picker_icon] = self.generated.boxes_of(id);
                // (…an INSIDE marker first, an inline box at the start of the item's content: CSS Lists 3 §3.5)
                let inside = marker.filter(|m| !self.generated.state.borrow().outside.contains(m));
                ([checkmark, inside, before], flat_children(self.arena, self.node(id)), [after, picker_icon])
            }
        };
        // (…an image's alt text, its content where it renders it — and an option's label, in place of its own)
        let alt = self.generated.alt_text(id, self.node(id));
        // (…and a customizable select's, before its picker, where it has no button)
        let kids = if alt.is_some() && self.arena.picker_of(id).is_none() { &[] } else { kids };
        for c in first.into_iter().flatten().chain(alt).chain(kids.iter().copied().filter(|&c| self.arena.get(c).is_some())).chain(last.into_iter().flatten()) {
            if self.not_rendered(c) {
                continue;
            }
            if self.boxless(c) {
                on_deep_stack(|| self.push_children(c, out));
            } else {
                out.push(c);
            }
        }
    }
    // An element no UA renders though its style says it is there, and so no child of any box here: an `<embed>` of nothing; an
    // SVG element outside an `<svg>`'s content; and one of the top layer in contents that are hidden.
    fn not_rendered(&self, c: NodeId) -> bool {
        let n = self.node(c);
        n.embeds_nothing()
            || crate::svg_geometry::unrendered(self.arena, n)
            || crate::content_visibility::hidden_from_top_layer(self.arena, c)
    }
    // The `white-space` a text node collapses by: the box-less element's it is spliced out of where it is (the one
    // inherited property it takes from there that decides whether its white space is content), else `ws_mode`, its box's.
    fn text_ws_mode(&self, c: NodeId, ws_mode: u8) -> Result<u8, &'static str> {
        match self.parent_of(c).filter(|&p| self.boxless(p)) {
            Some(p) => ws_mode_of(&*self.style(p)?),
            None => Ok(ws_mode),
        }
    }
    // Is `c` an element that generates no box of its own, but whose children stand in for it (`display: contents`)?
    // (…its display, which no frame turns, read off the style as computed: the frame's view asks for the box's parent)
    fn boxless(&self, c: NodeId) -> bool {
        self.node(c).kind == NodeKind::Element && self.raw_style(c).is_ok_and(|s| s.get_box().walk_display(self.node(c).rendering_tag()).is_contents())
    }
    // …and the box that lays an element out: its nearest ancestor that generates one (`layoutParent`).
    fn layout_parent(&self, id: NodeId) -> Option<NodeId> {
        let mut p = self.parent_of(id);
        while let Some(at) = p.filter(|&at| self.boxless(at)) {
            p = self.parent_of(at);
        }
        p
    }

    // A GRID ITEM's self-alignment in its area, `[inline, block]` (layout.rs `GRID_*`; `[0, 0]` for any other box): its
    // `justify-self` / `align-self`, `auto` its container's `justify-items` / `align-items` (CSS Box Alignment 3 §6) —
    // `normal` STRETCH but on a replaced box, which keeps its own size at the start, and in the block axis of one with
    // a preferred aspect ratio, whose height its width gives it (Chrome: an `aspect-ratio: 1` item fills its 100px
    // column and is 100 tall); a baseline the side it falls back to, flagged (`GRID_BASELINE`).
    fn grid_self(&self, id: NodeId, style: &ComputedValues) -> [u8; 2] {
        let Some(ps) = self.items_container(id, DisplayInside::Grid) else { return [crate::layout::GRID_STRETCH; 2] };
        // (…a REPLACED element's, not a form control's, which stretches as any box does — Chrome's list box fills its row
        // — but for one the UA style sizes, and an image button showing its image: Chrome's keeps its 50x30 at the start
        // of a 200px area)
        let node = self.node(id);
        let replaced = replaced_or_control(self.arena, id, node) && (!widget_tag(node.rendering_tag()) || sized_by_style(node) || is_input(node, &["image"]));
        let ratio = preferred_ratio(style).is_some();
        let (pos, ppos) = (style.get_position(), ps.get_position());
        // (…at its start beside an `auto` margin, which takes the room itself, CSS Grid 2 §10.2 — none for an out-of-flow
        // box's static position, where it is 0)
        let margin = style.get_margin();
        let in_flow = !matches!(style.get_box().clone_position(), Position::Absolute | Position::Fixed);
        let own = |own: AlignFlags, items: AlignFlags, auto_margin: bool| match own.value() {
            _ if auto_margin && in_flow => AlignFlags::START,
            AlignFlags::AUTO => items,
            _ => own,
        };
        let across = own(pos.justify_self.0, ppos.justify_items.computed.0.0, margin.margin_left.is_auto() || margin.margin_right.is_auto());
        let down = own(pos.align_self.0, ppos.align_items.0, margin.margin_top.is_auto() || margin.margin_bottom.is_auto());
        // (…`self-start` / `self-end` the item's own start side in each axis of its container's: its inline-start where
        // that axis is its inline axis, its block-start where the item is orthogonal to it)
        let [block_start, _, inline_start, _] = self.own_sides(id);
        let start_of = |near: Side, far: Side| [inline_start, block_start].into_iter().find(|&s| s == near || s == far) == Some(far);
        [
            safe_code(across, self_code(align_kw(across), replaced, starts_at_right(&ps), start_of(Side::Left, Side::Right))),
            match align_kw(down) {
                Kw::Normal | Kw::Auto | Kw::Other if ratio && !replaced => crate::layout::GRID_BY_RATIO,
                kw => safe_code(down, self_code(kw, replaced, false, start_of(Side::Top, Side::Bottom))),
            }
        ]
    }

    // …and that of the out-of-flow box `id`, of record `at`, at its static position in a BLOCK CONTAINER, which `justify-self`
    // moves along the lines and `align-self` across them (CSS Positioned Layout 3 §3.5.3: Chrome; Firefox has none of it),
    // `auto` as `items` has it, its container's `justify-items` between blocks — and nothing in a line, nor by `align-items`,
    // against the text of CSS Box Alignment 3 §6: Chrome and Firefox. A `left` or a `baseline` is the start whichever way
    // the lines run, in both; and among text, `in_line`, a `self-start` or a `self-end` goes by the box's own direction as if the
    // lines ran from the left (Chrome, and Firefox where that is the start).
    fn static_self(&mut self, at: i32, id: NodeId, items: AlignFlags, in_line: bool) -> Step {
        let style = self.raw_style(id)?;
        let pos = style.get_position();
        let across = if pos.justify_self.0.value() == AlignFlags::AUTO { items } else { pos.justify_self.0 };
        let at_start = |flags| matches!(align_kw(flags), Kw::Normal | Kw::Auto | Kw::Other | Kw::Stretch | Kw::Start | Kw::FlexStart | Kw::Left | Kw::Baseline);
        if at_start(across) && at_start(pos.align_self.0) {
            return Ok(());
        }
        let frame = self.outer_wm(id);
        let container = self.raw_style(self.layout_parent(id).ok_or("staticParent")?)?;
        let (flow, own) = (Flow::in_frame(&container, frame), Flow::in_frame(&style, frame));
        let far = |side| matches!(side, Side::Right | Side::Bottom);
        let own_far = far(own.starts[0]);
        // (…`safe` whichever side its alignment comes to: the room may start at the other)
        let code = |flags: AlignFlags, code: u8| if flags.contains(AlignFlags::SAFE) { code | crate::layout::GRID_SAFE } else { code };
        let aligned = [(across, 0), (pos.align_self.0, 1)].map(|(flags, axis)| match align_kw(flags) {
            _ if at_start(flags) => crate::layout::GRID_STRETCH,
            kw @ (Kw::SelfStart | Kw::SelfEnd) if in_line && axis == 0 => match (kw == Kw::SelfEnd) != own_far {
                true => code(flags, self_code(Kw::End, false, far(flow.starts[0]), own_far)),
                false => crate::layout::GRID_STRETCH,
            },
            Kw::Right if flow.line_left == Side::Bottom => crate::layout::GRID_START,
            kw => code(flags, self_code(kw, false, far(flow.starts[axis]), far(own.starts[axis]))),
        });
        self.inputs[at as usize].grid_self = aligned;
        Ok(())
    }

    // Whether `id` is a GRID ITEM stretched explicitly, across and down its container: `justify-self: stretch`, or `auto`
    // under its container's `justify-items: stretch`, and `align-self` / `align-items` likewise (`Input::stretch`).
    fn grid_stretched(&self, id: NodeId, style: &ComputedValues) -> [bool; 2] {
        let Some(ps) = self.items_container(id, DisplayInside::Grid) else { return [false; 2] };
        let (pos, ppos) = (style.get_position(), ps.get_position());
        let stretched = |own: AlignFlags, items: AlignFlags| match own.value() {
            AlignFlags::STRETCH => true,
            AlignFlags::AUTO => items.value() == AlignFlags::STRETCH,
            _ => false,
        };
        [stretched(pos.justify_self.0, ppos.justify_items.computed.0.0), stretched(pos.align_self.0, ppos.align_items.0)]
    }

    // The record of the rendered legend of the fieldset `id`, at record `idx`, where it has one: the first of its children
    // wherever it is in the tree, and out of the flow of the others, whose formatting context — the anonymous fieldset
    // content box's (HTML §15.3.12) — it is no part of. The layout puts it over the block-start border (`Input::legend_spill`).
    fn legend_record(&mut self, id: NodeId, idx: i32, style: &ComputedValues) -> Step {
        let mut boxes = Vec::new();
        self.push_children(id, &mut boxes);
        let Some(legend) = boxes.into_iter().find(|&c| self.rendered_legend(c)) else { return Ok(()) };
        let at = self.inputs.len();
        self.child_box(legend, idx, style, Part::Flow)?;
        self.inputs[at].out_of_flow = crate::layout::OOF_LEGEND;
        Ok(())
    }

    // How a rendered legend sits across its fieldset (`Input::legend_align`): by its `justify-self`
    // where that is `left` / `center` / `right`, by its margins otherwise; 0 for any other element.
    fn legend_align(&self, id: NodeId, style: &ComputedValues) -> u8 {
        if !self.rendered_legend(id) {
            return 0;
        }
        match style.get_position().justify_self.0.value() {
            AlignFlags::LEFT => 2,
            AlignFlags::CENTER => 3,
            AlignFlags::RIGHT => 4,
            _ => 1,
        }
    }

    // Whether `id` is a fieldset's RENDERED LEGEND (HTML §15.3.12, geometry.rs `rendered_legend`): the first child BOX of the
    // fieldset's box that is a `<legend>`, neither floated nor absolutely positioned — so one that generates no box is
    // passed over, one reached through a `display: contents` wrapper or a slot counts, and a box-less fieldset has none.
    fn rendered_legend(&self, id: NodeId) -> bool {
        crate::geometry::rendered_legend(self.arena, id)
    }

    // The display the walk lays the element `id` out by (`WalkDisplay`) — and a fieldset's RENDERED legend blockified
    // whatever inline-level display it declares, as HTML lays it out (Chrome: `display: inline; width: 100px` is 104 wide
    // and an `auto` margin pushes it across): its own width and margins apply, as a block's do.
    // (…not asked by `boxless`, which `rendered_legend` walks the fieldset's children through: whether a box is
    // `contents` no blockification changes)
    // …and no table box what can be none: a REPLACED element or a control with a table display is an inline-level box
    // (CSS Tables 3 §2.1, "a breaking change from CSS 2.1 but matches implementations" — Chrome and Firefox put an
    // `<img style="display: table-cell">` on the line, 20 x 20), and a `<button>` or a `<fieldset>` the flow-root
    // block HTML lays one out as whatever display is not inline-level. An `<svg>`'s `<foreignObject>` is a flow root
    // whatever it declares (Chrome and Firefox stack the children of a `display: flex` one).
    fn laid_display(&self, id: NodeId, b: &style::properties::style_structs::Box) -> Display {
        // (…an OUTSIDE marker is a block container of its own beside its item's lines, sized to its content: CSS Lists 3
        // §3.5 — Chrome's and Firefox's an inline-block's box)
        if self.generated.state.borrow().outside.contains(&id) {
            return Display::InlineBlock;
        }
        let node = self.node(id);
        if crate::svg_geometry::is_foreign_object(node) {
            return Display::FlowRoot;
        }
        if self.ruby_merged.contains(&id) {
            return Display::Inline;
        }
        let d = b.walk_display(node.rendering_tag());
        // (…an image in a generated box that is a flex or grid container is an item of it)
        if self.is_item_image(id) {
            return Display::Block;
        }
        if matches!(d.outside(), DisplayOutside::Block) && self.is_inlinified(id, node, b) {
            return match d.inside() {
                DisplayInside::Flex => Display::InlineFlex,
                DisplayInside::Grid => Display::InlineGrid,
                DisplayInside::Table => Display::InlineTable,
                _ => Display::InlineBlock,
            };
        }
        // (…a table display included: no anonymous table takes a rendered legend in)
        if matches!(d.outside(), DisplayOutside::Inline | DisplayOutside::InternalTable | DisplayOutside::TableCaption)
            && node.is_html_named("legend")
            && self.rendered_legend(id)
        {
            return d.equivalent_block_display(false);
        }
        if matches!(d.outside(), DisplayOutside::InternalTable | DisplayOutside::TableCaption) {
            if replaced_or_control(self.arena, id, node) {
                return Display::InlineBlock;
            }
            if widget_tag(node.rendering_tag()) {
                return Display::Block;
            }
        }
        d
    }

    // Whether `id` is the summary or the `::details-content` of a `<details>` that is a ruby, in flow: inline-level, as CSS Ruby 1
    // §2.1 has what a ruby holds inlinified, the two on one line (Chrome and Firefox).
    fn is_inlinified(&self, id: NodeId, node: &crate::dom::NodeData, b: &style::properties::style_structs::Box) -> bool {
        let details = match node.generated_of {
            Some((details, which)) => Some(details).filter(|_| usize::from(which) == DETAILS_CONTENT),
            None if node.is_html_named("summary") => self.parent_of(id).filter(|&p| self.node(p).is_html_named("details")),
            None => None,
        };
        let in_flow = || b.clone_float() == Float::None && !matches!(b.clone_position(), Position::Absolute | Position::Fixed);
        details.is_some_and(|details| self.is_ruby(details) && in_flow())
    }
    fn is_ruby(&self, id: NodeId) -> bool {
        self.raw_style(id).is_ok_and(|s| matches!(s.get_box().clone_display().inside(), DisplayInside::Ruby))
    }

    fn is_item_image(&self, id: NodeId) -> bool {
        match self.generated.box_info(id) {
            Some((holder, IMAGE, _)) => self.raw_style(holder).is_ok_and(|s| s.get_box().clone_display().is_item_container()),
            _ => false,
        }
    }

    // An item's OUTSIDE marker (`marker_outside`): a record of its own under the item's, out of its flow, which
    // the layout places on the item's start side, against its content edge, on its first baseline — or its content's
    // top, where it has none (`STATIC_CORNER_MARKER`). CSS Lists 3 §3.5 leaves where to the UA; Chrome and Firefox put it
    // there whatever the item's `text-indent` and `text-align`, and however deep the line its first baseline is on — a
    // block's, a flex item's, a cell's.
    fn marker_record(&mut self, item: NodeId, idx: i32) -> Step {
        if self.generated.box_info(item).is_some() {
            return Ok(());
        }
        let marker = self.generated.boxes_of(item)[MARKER];
        let Some(marker) = marker.filter(|m| self.generated.state.borrow().outside.contains(m)) else { return Ok(()) };
        let at = self.inputs.len();
        self.record(marker, idx)?;
        let r = &mut self.inputs[at];
        r.out_of_flow = 1;
        r.static_corner = crate::layout::STATIC_CORNER_MARKER;
        r.cb_index = idx;
        r.block_level = false;
        r.item_auto_height = false;
        self.inputs[idx as usize].marker_line = self.marker_line(item, marker, idx)?;
        Ok(())
    }
    // How far over and under its baseline the line of an item's outside marker reaches, where that can be further than the
    // item's own: the item's first line is as tall — Chrome and Firefox, CSS Lists 3 §3.5 leaving it to the UA — where it is
    // the item's (a block child's first line is Chrome's alone, and stays as it is: Firefox).
    fn marker_line(&mut self, item: NodeId, marker: NodeId, idx: i32) -> Result<[f64; 2], &'static str> {
        let (of, style) = (self.style(item)?, self.style(marker)?);
        let tallest = self.children(marker).map(|child| self.arena.marker_image_height(child)).fold(0.0, f64::max);
        if tallest == 0.0 && same_type(&style, &of) {
            return Ok(NO_MARKER);
        }
        let font = self.line_font(&style, &style, self.central_baseline(idx, &of), None)?;
        Ok([font.asc.max(tallest), font.lh - font.asc])
    }

    // One element's record, and its subtree's — an in-flow box's, or an out-of-flow one's that `oof`
    // emits.
    fn record(&mut self, id: NodeId, parent: i32) -> Step {
        self.record_as(id, parent, Role::Flow)
    }
    fn record_as(&mut self, id: NodeId, parent: i32, role: Role) -> Step {
        let style = self.style(id)?;
        let clear = self.clear_code(id, &style)?;
        // (…the root is no float, whatever it declares: `root`)
        let floated = if parent < 0 { 0 } else { self.float_code(id, &style)? };
        let bfc = self.establishes_bfc(id, &style);
        let spans = self.columned && role == Role::Flow && floated == 0 && spans_columns(&style);
        let outer = self.columned;
        if bfc {
            self.columned = multicol(&style);
        } else if self.columned && contains_out_of_flow(&style, self.arena, id, self.node(id)) {
            // (…nor does a box span the columns out of one that everything in it is placed against: a transformed one, a
            // filtered one — Chrome, and WPT css/css-multicol/multicol-span-all-010)
            self.columned = false;
        }
        let firsts = self.engine.is_some_and(StyleEngine::styles_firsts).then(|| {
            let inner = self.firsts_in(id, &style);
            std::mem::replace(&mut self.firsts, inner)
        });
        let at = self.inputs.len();
        let done = on_deep_stack(|| self.record_body(id, parent, role, Fresh { clear, floated, bfc, spans }));
        self.columned = outer;
        if let Some(firsts) = firsts {
            self.firsts = if firsts.any() && self.holds_first_line(id, &style) { Firsts::default() } else { firsts };
        }
        if done.is_ok() && at < self.inputs.len() {
            let [runs, grids, inls] = self.stream_ends();
            self.extents[at].end = Some([self.inputs.len(), runs, grids, inls]);
        }
        done
    }
    // What the first line in the box `id` takes of the pseudo-elements that style one: the box's own, or those of the blocks
    // it is the first in.
    fn firsts_in(&self, id: NodeId, style: &ComputedValues) -> Firsts {
        // (…a ruby's bases and annotations what `Walk::ruby_box` has for them)
        if self.ruby_inside(id, style).is_some() {
            return self.firsts.clone();
        }
        if !matches!(self.laid_display(id, style.get_box()).inside(), DisplayInside::Flow | DisplayInside::FlowRoot | DisplayInside::TableCell) {
            return Firsts::default();
        }
        Firsts { line: self.first_line_in(id, style), letter: self.first_letter_in(id, style) }
    }
    fn first_line_in(&self, id: NodeId, style: &ComputedValues) -> Option<FirstLine> {
        let engine = self.engine?;
        if let Some(own) = engine.first_line_style(id) {
            return Some(FirstLine { pseudo: own.clone(), root: own.clone() });
        }
        let pseudo = self.firsts.line.as_ref().filter(|_| self.holds_first_line(id, style))?.pseudo.clone();
        let root = engine.inheriting(self.arena, id, &pseudo, style, style);
        Some(FirstLine { pseudo, root })
    }
    // (…the innermost block's where several have one, and none of a control or of a block whose lines run across its own: Chrome
    // and Firefox, and Chrome)
    fn first_letter_in(&self, id: NodeId, style: &ComputedValues) -> Option<FirstLetter> {
        if let Some(own) = self.engine?.first_letter_style(id) {
            return Some(FirstLetter { block: id, pseudo: own.clone() });
        }
        let along = || crate::writing_modes::is_vertical(self.wm(id)) == crate::writing_modes::is_vertical(self.outer_wm(id));
        let control = || self.node(id).rendering_tag() == "button" || replaced_or_control(self.arena, id, self.node(id));
        self.firsts.letter.as_ref().filter(|_| self.holds_first_line(id, style) && !control() && along()).cloned()
    }
    // Whether the first line of the block the box `id` is in may be in it: one in its flow, not a float's or a positioned
    // box's.
    fn holds_first_line(&self, id: NodeId, style: &ComputedValues) -> bool {
        let b = style.get_box();
        matches!(self.laid_display(id, b).outside(), DisplayOutside::Block)
            && b.float == style::values::computed::Float::None
            && !matches!(b.clone_position(), Position::Absolute | Position::Fixed)
    }
    // Whether the lines of a block of style `style` have no strut (`Input::ignores_strut`): a list item's have one, whatever its
    // marker (Chrome and Firefox).
    fn ignores_strut(&self, style: &ComputedValues) -> bool {
        self.quirky_lines && !style.get_box().clone_display().is_list_item()
    }
    // What an automatic height of `id` is to the percentage heights in it in quirks mode (`Input::looked_past`): a block
    // container's is looked past — but a table cell's, a caption's, a multi-column container's and an out-of-flow box's
    // (Chrome and Firefox) — or a table's.
    fn looked_past(&self, id: NodeId, style: &ComputedValues) -> u8 {
        use crate::layout::{PAST, PAST_LESS_EDGES, PAST_NONE, PAST_NONE_QUIRKY_TABLE, PAST_NONE_TO};
        use style::values::generics::length::GenericSize as Size;
        let display = style.get_box().clone_display();
        if matches!(display.inside(), DisplayInside::TableCell) {
            return PAST_NONE_TO;
        }
        if matches!(display.inside(), DisplayInside::Table) {
            return PAST_NONE_QUIRKY_TABLE;
        }
        if !matches!(display.inside(), DisplayInside::Flow | DisplayInside::FlowRoot)
            || display.outside() == DisplayOutside::TableCaption
            || !matches!(style.get_position().height, Size::Auto)
            || style.get_box().clone_position().is_absolutely_positioned()
            || style.get_column().is_multicol()
        {
            return PAST_NONE;
        }
        let doc = self.arena.shadow_including_root(id);
        let fills = self.arena.body_element(doc) == Some(id) || self.arena.parent_of(id) == Some(doc);
        if fills { PAST_LESS_EDGES } else { PAST }
    }
    fn record_body(&mut self, id: NodeId, parent: i32, role: Role, fresh: Fresh) -> Step {
        let out_of_flow = role == Role::OutOfFlow;
        let node = self.node(id);
        let tag = node.rendering_tag();
        if tag == "frameset" {
            return self.frameset(id, parent, [0.0, 0.0, self.basis.w, self.basis.h], None);
        }
        let style = self.style(id)?;
        // (…an `<svg>` in HTML is a replaced element here, the SVG inside it its own business; any other element is the
        // box its style makes it — `rendering_tag` — MathML's included: its `display: math` is no value the style engine
        // has, so a MathML element is the inline its style makes it, a `display=block` `<math>` a block (ua.css), as
        // MathML Core's math boxes are on the line or a line of their own)
        let b = style.get_box();
        let display = self.laid_display(id, b);
        // (…a block container: a block-level one, or an `inline-block`, which the gather walks as an ATOMIC)
        // (…a widget's block-level displays other than flex and grid are a flow-root block's, `WIDGET_BLOCK_DISPLAYS`)
        // (…a control that flows its content one of neither: its editor or its rows are in a block, whatever its display)
        let flows = self.flows_content(id, &style);
        let items = !flows && matches!(display.inside(), DisplayInside::Flex | DisplayInside::Grid);
        let widget_block = widget_tag(tag) && !items && !matches!(display.outside(), DisplayOutside::Inline);
        // (…and a REPLACED element — a control, an image, a frame — is a box of its own intrinsic size, whatever it holds)
        let intrinsic = self.intrinsic(id)?;
        // (…a cell or a caption only where a table lays it out, as the walk's role for it says)
        let container = intrinsic.is_some() || widget_block || flows || match (role, display.outside()) {
            (Role::Cell, _) => matches!(display.inside(), DisplayInside::TableCell),
            (Role::Caption, _) => matches!(display.outside(), DisplayOutside::TableCaption),
            (_, DisplayOutside::Block) => matches!(display.inside(), DisplayInside::Flow | DisplayInside::FlowRoot | DisplayInside::Flex | DisplayInside::Grid | DisplayInside::Table),
            (_, DisplayOutside::Inline) => match display.inside() {
                // (…and an inline box holding a block-level box is none: it is broken around it, `mixed_block`)
                DisplayInside::FlowRoot | DisplayInside::Flex | DisplayInside::Grid | DisplayInside::Table => true,
                _ => false,
            },
            _ => false,
        };
        if !container {
            return Err(display_decline(display));
        }
        let position = b.clone_position();
        if parent >= 0 && matches!(position, Position::Absolute | Position::Fixed) != out_of_flow {
            return Err("positioned");
        }
        let idx = self.inputs.len() as i32;
        let mut rec = fresh_record();
        rec.nid = id.to_f64();
        rec.parent = parent;
        rec.run_start = -1;
        rec.flex_shrink = 1.0;
        // A FLEX ITEM's own sizing declarations (`flex_basis`, `flex_grow`, `flex_shrink`): its `flex-basis` as a length
        // (none at no basis), its factors.
        // (…a legacy box's item its `-webkit-box-flex` for both factors over an automatic basis, `legacy_box`)
        let legacy_item = role == Role::Flow && self.items_container(id, DisplayInside::WebkitBox).is_some();
        if legacy_item {
            let flex = f32_exact(style.get_box().clone__webkit_box_flex().0);
            rec.flex_basis = f64::NAN;
            rec.flex_grow = flex;
            rec.flex_shrink = flex;
        } else if role == Role::Flow && self.items_container(id, DisplayInside::Flex).is_some() {
            let p = style.get_position();
            use style::values::generics::flex::GenericFlexBasis as FlexBasis;
            use style::values::generics::length::GenericSize as Size;
            rec.flex_basis = match &p.flex_basis {
                FlexBasis::Size(Size::LengthPercentage(lp)) if !lp.0.has_percentage() => length(&lp.0)?,
                _ => f64::NAN,
            };
            rec.flex_grow = f32_exact(p.flex_grow.0);
            rec.flex_shrink = f32_exact(p.flex_shrink.0);
        }
        let pos = style.get_position();
        rec.border_box = pos.box_sizing == BoxSizing::BorderBox;
        rec.decl_border_box = rec.border_box;
        // The six sizes: a length as itself; one with a percentage in it resolved here against the pass root's
        // containing block where the record is the ROOT's (the layout is handed no basis for it), and anywhere else
        // handed to the layout as the pair — or the program — it resolves at the basis it has.
        // (…a CELL's percentage sizes are none of its box's: its column takes a width's, a height's resolves against no
        // basis until its row does, as for every part a table lays out)
        let native_basis = parent >= 0 && role != Role::Cell;
        // An intrinsic-size KEYWORD width (`width_kw`: 1 min-content, 2 max-content, 3 fit-content) — not on the pass
        // root, sized from the width it is handed with no parent to mark it measured.
        use style::values::generics::length::GenericSize as Size;
        rec.width_kw = match pos.width {
            // (…a fieldset's RENDERED LEGEND sizes an auto width as `fit-content`, shrink-to-fit whatever its display —
            // `isRenderedLegend`)
            Size::Auto if self.rendered_legend(id) => 3,
            // (…and a block-level checkbox or radio button in the flow, or a control that flows its content, is no wider than
            // that, as any control: Chrome)
            Size::Auto if widget_block && !out_of_flow && self.item_container(id).is_none() && (flows || plain_toggle(self.arena, id, node)) => 3,
            ref size => content_kw(size_kw(size)),
        };
        rec.height_kw = content_kw(size_kw(&pos.height));
        // (…bounds by the content's INLINE size and BLOCK size, its frame's width and height)
        rec.bound_kw = [size_kw(&pos.min_width), max_size_kw(&pos.max_width)];
        rec.height_bound_kw = [size_kw(&pos.min_height), max_size_kw(&pos.max_height)];
        if role != Role::Cell {
            let stretches = |kw: u8| kw == STRETCH_KW;
            rec.stretch_sizes = [
                stretches(size_kw(&pos.width)),
                stretches(size_kw(&pos.height)),
                false,
                false,
                stretches(rec.height_bound_kw[0]),
                stretches(rec.height_bound_kw[1])
            ];
        }
        rec.is_button = tag == "button" || (tag == "input" && fallback_text(self.arena, id, node).is_some());
        if !items && role != Role::Cell && intrinsic.is_none() {
            // (…an image button's text stays at the top: Chrome, Firefox)
            rec.block_align = block_align(&style, tag == "button");
        }
        if !items {
            rec.margin_trim = style.get_margin().clone_margin_trim().bits();
        }
        // (…the root's percentages of the viewport, in its own frame)
        let room = self.basis.in_frame(self.wm(id));
        let mut sizes: [(Option<&LengthPercentage>, f64); 6] = [
            (size_lp(&pos.width), room.w),
            (size_lp(&pos.height), room.h),
            (size_lp(&pos.min_width), room.w),
            (max_size_lp(&pos.max_width), room.w),
            (size_lp(&pos.min_height), room.h),
            (max_size_lp(&pos.max_height), room.h),
        ];
        // (…a customizable select's least size either way, HTML's `calc-size(auto, max(size, 24px))`, which its sheet writes
        // with a percentage of nothing: a length, but a flex or grid item's its automatic minimum, its content's, which is no
        // less than that but for a select of nothing at all)
        let least_target = |lp: &&LengthPercentage| lp.has_percentage() && at(lp, 0.0).ok() == at(lp, 1000.0).ok();
        let customizable = tag.is_empty() && self.arena.picker_of(id).is_some();
        let least_targets = [2, 4].map(|k| sizes[k].0.filter(|lp| customizable && least_target(lp)).map(|lp| LengthPercentage::new_length(lp.resolve(Length::new(0.0)))));
        for (k, least) in [2, 4].into_iter().zip(&least_targets).filter(|(_, least)| least.is_some()) {
            sizes[k].0 = least.as_ref().filter(|_| self.item_container(id).is_none());
        }
        let mut slots = [f64::NAN; 6];
        for (k, (lp, basis)) in sizes.iter().enumerate() {
            if rec.stretch_sizes[k] && native_basis {
                (rec.pct_sizes[k], rec.pct_px[k]) = (1.0, 0.0);
            }
            let Some(lp) = lp else { continue };
            if !lp.has_percentage() {
                slots[k] = length(lp)?;
            } else if role == Role::Cell {
                slots[k] = f64::NAN;
            } else if !native_basis {
                // (…against no basis at all — a pass root handed none — a percentage size is `auto`, as against any
                // indefinite one)
                if basis.is_nan() {
                    continue;
                }
                slots[k] = at(lp, *basis)?.max(0.0);
            } else {
                let spec = spec(lp)?;
                rec.pct_sizes[k] = spec.frac;
                rec.pct_px[k] = spec.px;
                rec.pct_math[k] = self.math(spec.prog.as_deref());
            }
        }
        [rec.width, rec.height, rec.min_w, rec.max_w, rec.min_h, rec.max_h] = slots;
        // (…and no automatic minimum: an `auto` one is 0 — Chrome and Firefox shrink a `-webkit-box-flex` item below its
        // longest word)
        if legacy_item {
            if matches!(pos.min_width, Size::Auto) {
                rec.min_w = 0.0;
            }
            if matches!(pos.min_height, Size::Auto) {
                rec.min_h = 0.0;
            }
        }
        // (…and a cell's min / max along its table's BLOCK axis are none: its row sizes it — but the least inline size of a
        // cell orthogonal to it, whose `min-height` clamps in a horizontal table: Chrome, where Firefox reads it no more than
        // the rest. Asked of the display: a flex or grid item's is blockified and none.)
        let cell = matches!(display.inside(), DisplayInside::TableCell);
        if cell && crate::writing_modes::orthogonal(self.wm(id), self.outer_wm(id)) {
            (rec.max_w, rec.max_h) = (f64::NAN, f64::NAN);
        } else if cell {
            (rec.min_h, rec.max_h) = (f64::NAN, f64::NAN);
        }
        // (…the DECLARED sizing, which has no basis at all: a percentage in it is none, `auto`, but in a min size, where it is
        // of zero, CSS Sizing 3 §5.2.1 — a min size of a percentage alone is none too, and any of a table cell's with a
        // percentage in it: Chrome, Firefox)
        let declared = |k: usize| sizes[k].0.filter(|lp| !lp.has_percentage()).map_or(Ok(f64::NAN), |lp| length(lp));
        let least = |k: usize| sizes[k].0.filter(|lp| if cell { !lp.has_percentage() } else { lp.to_percentage().is_none() }).map_or(Ok(f64::NAN), |lp| at(lp, 0.0));
        [rec.decl_w, rec.decl_h, rec.decl_min_w, rec.decl_max_w, rec.decl_min_h, rec.decl_max_h] =
            [declared(0)?, declared(1)?, least(2)?, declared(3)?, least(4)?, declared(5)?];
        rec.pct_offset_y = position == Position::Relative && [&pos.top, &pos.bottom].iter().any(|i| inset_lp(i).ok().flatten().is_some_and(|lp| lp.has_percentage()));
        rec.pct_h_decl = [1, 4, 5].iter().any(|&k| rec.stretch_sizes[k] || sizes[k].0.is_some_and(|lp| lp.has_percentage())) || rec.pct_offset_y;
        rec.looked_past = if self.quirks { self.looked_past(id, &style) } else { crate::layout::PAST_NONE };
        let edges = self.box_edges(id, &mut rec, &style, parent >= 0)?;
        if parent < 0 {
            rec = rec.stretched_to(room.w, room.h);
        }
        // (…and the padding and borders at NO basis, what an intrinsic measure reads, and the horizontal margins: a
        // percentage in them is of zero, CSS Sizing 3 §5.2.1, so `calc(5% + 10px)` is 10px)
        let [_, mr, _, ml, pt, pr, pb, pl] = EdgeParts::values(&edges, 0.0)?;
        rec.decl_edges_x = pr + pl + rec.bl + rec.br;
        rec.decl_edges_y = pt + pb + rec.bt + rec.bb;
        rec.decl_margin_left = ml;
        rec.decl_margin_x = mr + ml;
        rec.height_adjoins = auto_or_zero(&pos.height);
        rec.minh_adjoins = auto_or_zero(&pos.min_height);
        rec.bottom_adjoins = rec.height.is_nan();
        rec.clear = fresh.clear;
        rec.float_kind = fresh.floated;
        if rec.float_kind != 0 {
            rec.shape = crate::float_shapes::FloatShapes::of(self.arena, id, &self.raw_style(id)?, self.outer_wm(id));
        }
        rec.starts_bfc = fresh.bfc;
        rec.breaks = breaks(&style) | if fresh.spans { crate::layout::columns::SPANNER } else { 0 };
        // (…the pass root's the direction it USES, the principal writing mode's: `principal_rtl`)
        let rtl = if parent < 0 { principal_rtl(self.arena, id) } else { !style.writing_mode.is_bidi_ltr() };
        rec.rtl = rtl as u8;
        // (…and its writing mode, and whether that makes it an orthogonal flow root, sized the other way round in its parent)
        rec.wm = self.wm(id);
        rec.central_lines = central_lines(rec.wm, &style);
        rec.orthogonal = crate::writing_modes::orthogonal(rec.wm, self.outer_wm(id));
        [rec.scrolls_x, rec.scrolls_y] = used_overflow(self.node(id), &style).map(scrolls);
        rec.clip = self.clip_flags(id, &style);
        rec.contained = self.takes_layout_containment(id, &style);
        rec.form_control = flows;
        rec.line_clamp = line_clamp(&style);
        // (…and its preferred aspect ratio, which a non-replaced box's automatic height goes through: a replaced one's is in
        // its intrinsic size, `intrinsic`)
        // (…a grid item's self-alignment in its area)
        rec.grid_self = self.grid_self(id, &style);
        // (…none for a box it does not apply to: a non-replaced inline box, an internal table or ruby box — CSS Sizing 4
        // §4.1; Chrome's `aspect-ratio: 2` table cell is as tall as its line)
        let applies = {
            let d = self.laid_display(id, style.get_box());
            !matches!(d.outside(), DisplayOutside::InternalTable | DisplayOutside::InternalRuby)
                && !(matches!(d.outside(), DisplayOutside::Inline) && matches!(d.inside(), DisplayInside::Flow) && !replaced_or_control(self.arena, id, self.node(id)))
                // (…nor an `<audio>`'s controls, which keep their size: replaced-element-035)
                && self.node(id).rendering_tag() != "audio"
        };
        if let Some((ratio, auto)) = preferred_ratio(&style).filter(|_| applies) {
            rec.aspect = ratio;
            rec.aspect_content = auto;
            // (…in its own frame, the other way round from its container's for an orthogonal item)
            let [across, down] = self.grid_stretched(id, &style);
            rec.stretch = if rec.orthogonal { [down, across] } else { [across, down] };
        }
        if intrinsic.is_none() && crate::geometry::takes_size_containment(self.arena, id, &style.get_box().clone_display()) {
            rec.contain_size = contained_size(self.arena, id, &style, empty_columns(&style));
        }
        rec.legacy_align = legacy_align(&style);
        rec.legend_align = self.legend_align(id, &style);
        // `position: relative` is a shift applied after the flow (§9.4.3), the root's included (Chrome and Firefox:
        // `html { position: relative; top: 10px }` moves the page down 10px), and a table cell's from where the table put
        // it (CSS Position 3 §3.3).
        if position == Position::Relative {
            self.relative(id, parent < 0, &style, &mut rec)?;
        }
        self.push_record(rec);
        self.rec_index.insert(id, idx);
        if display.is_list_item() {
            self.marker_record(id, idx)?;
        }
        if tag == "fieldset" {
            self.legend_record(id, idx, &style)?;
        }
        if let Some(intrinsic) = intrinsic {
            return self.replaced(id, idx, &style, intrinsic);
        }
        if flows && tag == "textarea" {
            return self.flowed_text(id, idx, &style);
        }
        // (…one that is a flex or grid container has that line as an item: `box_items`)
        if !items && self.lacks_summary(id) {
            return self.without_summary(id, idx, &style);
        }
        if items && matches!(display.inside(), DisplayInside::Flex) && !widget_block {
            return self.flex(id, idx, &style);
        }
        if items && matches!(display.inside(), DisplayInside::Grid) && !widget_block {
            return self.grid(id, idx, &style);
        }
        if matches!(display.inside(), DisplayInside::Table) && !widget_block && !flows {
            return self.table(id, idx, &style, role, parent);
        }
        if multicol(&style) && !flows {
            self.columns(idx, &style)?;
        }
        let kids: Vec<NodeId> = self.children(id).collect();
        self.inputs[idx as usize].keeps_line = self.keeps_line(id);
        self.block_contents(&kids, idx, &style)
    }

    // A multi-column container's columns (columns.rs): a `column-gap` of `normal` is 1em (CSS Multi-column 1 §4.1).
    fn columns(&mut self, idx: i32, style: &ComputedValues) -> Step {
        use style::values::generics::{column::GenericColumnCount, length::{GenericLengthPercentageOrAuto, GenericLengthPercentageOrNormal}};
        let col = style.get_column();
        let gap = match &style.get_position().column_gap {
            GenericLengthPercentageOrNormal::Normal => Spec { px: font_size(style), frac: 0.0, prog: None },
            v => gap(v)?,
        };
        let math = self.math(gap.prog.as_deref());
        let r = &mut self.inputs[idx as usize];
        r.column_count = match col.column_count {
            GenericColumnCount::Integer(n) => n.0.clamp(1, i32::from(u16::MAX)) as u16,
            GenericColumnCount::Auto => 0,
        };
        r.column_width = match &col.column_width {
            GenericLengthPercentageOrAuto::LengthPercentage(w) => w.0.px(),
            GenericLengthPercentageOrAuto::Auto => f32::NAN,
        };
        if col.column_fill == style::computed_values::column_fill::T::Auto {
            r.breaks |= crate::layout::columns::FILL_AUTO;
        }
        (r.flex_main_gap, r.flex_main_gap_frac, r.flex_main_gap_math) = (gap.px, gap.frac, math);
        Ok(())
    }

    // Whether a block of inline content has a line with nothing on it: an editing host, whose caret is there, and a list item,
    // whose marker is (Chrome and Firefox). The marker's is a line box, which CSS Lists 3 §3.1 has it make ("in some cases may
    // cause the creation of a new line box") and a `line-clamp` counts, as Chrome does and Firefox doesn't; the caret's is
    // only room for it, which neither counts.
    // (…a marker box the walk has resolved by now, with the block's children: an inside one that writes nothing is no
    // content of a line)
    fn keeps_line(&self, id: NodeId) -> u8 {
        let marker = self.generated.boxes_of(id)[MARKER].filter(|marker| {
            self.generated.state.borrow().outside.contains(marker) || self.generated.box_info(*marker).is_some_and(|(.., text)| text.is_some())
        });
        match marker {
            Some(_) => KEEPS_LINE_BOX,
            None if self.node(id).contenteditable_state() == Some(true) => KEEPS_CARET_LINE,
            None => KEEPS_NO_LINE,
        }
    }

    // A block container's children: block-level boxes, floats, out-of-flow boxes, or inline content.
    fn block_contents(&mut self, kids: &[NodeId], idx: i32, style: &ComputedValues) -> Step {
        // What the children are to this block's flow: block-level boxes, or inline content.
        let ws_mode = ws_mode_of(style)?;
        // (…the block-level children and the out-of-flow ones, in document order: an out-of-flow box's static position
        // is where the flow reached it.)
        let mut blocks: Vec<(NodeId, Kid)> = Vec::new();
        let mut in_flow = false;
        let mut inline = false;
        // (…and the runs of table boxes it holds with no table around them, each an anonymous table's (CSS 2.1 §17.2.1):
        // a run is CONSECUTIVE siblings, white space that collapses between them no break in it)
        let mut tables: Vec<Vec<NodeId>> = Vec::new();
        let mut open_table = false;
        for &c in kids {
            // (…a line of its own before it: a mixed block's, whatever it is)
            if self.summary_missing_before(c).is_some() {
                (inline, in_flow) = (true, true);
            }
            match self.flow_part(c, ws_mode)? {
                FlowPart::Nothing | FlowPart::Space => {}
                FlowPart::Inline => {
                    inline = true;
                    open_table = false;
                }
                FlowPart::Kid(Kid::Table(_)) => {
                    if open_table {
                        tables.last_mut().expect("an open run").push(c);
                        blocks.push((c, Kid::InTable));
                    } else {
                        tables.push(vec![c]);
                        blocks.push((c, Kid::Table(tables.len() - 1)));
                        open_table = true;
                    }
                    in_flow = true;
                }
                // (…a broken inline box is both: the pieces of it on lines, the boxes it is broken around between them)
                FlowPart::Kid(Kid::Split) => {
                    inline = true;
                    in_flow = true;
                    open_table = false;
                }
                FlowPart::Kid(kid) => {
                    blocks.push((c, kid));
                    in_flow |= kid == Kid::Block;
                    open_table = false;
                }
            }
        }
        if inline && in_flow {
            return self.mixed_block(kids, idx, style, ws_mode);
        }
        // (…a ruby's base or annotation of white space alone too, which is between it and what is beside it)
        if inline || (self.inputs[idx as usize].keeps_line != KEEPS_NO_LINE || self.hoists == Some(idx)) && !in_flow {
            return self.text_block(kids, idx, style, ws_mode);
        }
        self.inputs[idx as usize].display = DISPLAY_BLOCK;
        self.inputs[idx as usize].ws_mode = ws_mode;
        self.inputs[idx as usize].lines_kept = lines_kept(style);
        // The cursor an out-of-flow child reads is a LINE cursor: the block's first-line indent, its line height and its
        // alignment.
        if blocks.iter().any(|&(_, kid)| kid == Kid::OutOfFlow) {
            let (indent, bits) = indent(style)?;
            let math = self.math(indent.prog.as_deref());
            let lh = self.font_info(style, style)?.lh;
            let rec = &mut self.inputs[idx as usize];
            rec.indent_px = indent.px;
            rec.indent_frac = indent.frac;
            rec.indent_math = math;
            rec.indent_hanging = bits & 256 != 0;
            rec.indent_each_line = bits & 512 != 0;
            rec.strut_lh = lh;
            rec.text_align = line_align(style);
        }
        for (c, kid) in blocks {
            match kid {
                Kid::OutOfFlow => {
                    let at = self.out_of_flow(c, idx)?;
                    // (…between blocks its container's `justify-items` too, but no table's: Chrome and Firefox)
                    let of_blocks = matches!(style.get_box().clone_display().inside(), DisplayInside::Flow | DisplayInside::FlowRoot | DisplayInside::TableCell);
                    let items = if of_blocks { style.get_position().justify_items.computed.0.0 } else { AlignFlags::NORMAL };
                    // (…and an inline-level one is not aligned there: Chrome and Firefox)
                    if self.inputs[at as usize].block_level {
                        self.static_self(at, c, items, false)?;
                    }
                }
                Kid::Block | Kid::Float => self.child_box(c, idx, style, Part::Flow)?,
                Kid::Table(t) => self.anonymous_table(&tables[t], idx, style)?,
                // (…a broken inline box is inline content as well: `mixed_block` takes the block)
                Kid::InTable | Kid::Split | Kid::SummaryLine => {}
            }
        }
        Ok(())
    }

    // A child box `c` of the container at record `parent` (`Part`): spliced back from the last pass where it can be
    // (`splice`), walked otherwise — with what its walk read from outside it kept beside its record, for the next pass.
    fn child_box(&mut self, c: NodeId, parent: i32, parent_style: &ComputedValues, part: Part) -> Step {
        let ctx = self.child_ctx(c, parent, parent_style, part)?;
        if self.splice(c, parent, &ctx) {
            if ctx.firsts.any() && self.holds_first_line(c, &*self.style(c)?) {
                self.firsts = Firsts::default();
            }
            return Ok(());
        }
        let at = self.inputs.len();
        self.record_as(c, parent, if matches!(part, Part::Cell(_)) { Role::Cell } else { Role::Flow })?;
        if at < self.inputs.len() {
            self.extents[at].ctx = Some(Rc::new(ctx));
        }
        Ok(())
    }
    fn child_ctx(&mut self, c: NodeId, parent: i32, parent_style: &ComputedValues, part: Part) -> Result<Ctx, &'static str> {
        let root_font_size = match self.root_font_size {
            Some(v) => v,
            None => *self.root_font_size.insert(self.root_font_size()?),
        };
        Ok(Ctx {
            columned: self.columned,
            parent_rtl: !parent_style.writing_mode.is_bidi_ltr(),
            parent_wm: self.outer_wm(c),
            flow_rtl: self.style(c).is_ok_and(|s| flow_relative(s.get_box())) && self.flow_relative_rtl(c)?,
            items: parent_style.get_box().clone_display().is_item_container() || legacy_box(parent_style),
            parent_display: self.inputs[parent as usize].display,
            part,
            basis: [self.basis.w.to_bits(), self.basis.h.to_bits()],
            principal: self.principal_flow(crate::writing_modes::WM_HORIZONTAL_TB),
            root_font_size: root_font_size.to_bits(),
            firsts: self.firsts.clone(),
        })
    }

    // The child box `c` of the container at record `parent` (`child_box`) SPLICED back from the last kept pass instead of
    // walked, where nothing in its flat subtree has changed since that pass began (`NodeData::stamp`) and nothing its walk
    // read from outside it has either (`Ctx`): its records, runs, grid values and inline entries as they were, every
    // position moved to where they go now — its records' parents, run and grid starts and containing blocks inside it, its
    // runs' records and inline entries — the inline boxes it holds tabled again, and the
    // floats its formatting context had placed when it was done. False where it cannot be, for the caller to walk it.
    // (Never the `<body>`, whose formatting context reads the root's `overflow`, and never a `<legend>`, which its
    // SIBLINGS make its fieldset's rendered legend or not — a change no stamp of its own records.)
    fn splice(&mut self, c: NodeId, parent: i32, ctx: &Ctx) -> bool {
        let Some(prior) = self.prior else { return false };
        let Some(node) = self.arena.get(c) else { return false };
        // (…nor a floated `::first-letter`, whose text is not its own to be stamped for)
        if node.stamp.get() > prior.walked || self.is_first_letter(c) || matches!(node.rendering_tag(), "body" | "frameset") || node.is_html_named("legend") {
            return false;
        }
        let Some(&j) = prior.by_nid.get(&c.to_f64().to_bits()) else { return false };
        // (…nor one holding a generated text that reads the tree, which a change outside it has moved: a counter, a quote)
        if prior.counted.is_some() && self.counted_moved(prior).contains(&c) {
            return false;
        }
        let was = &prior.extents[j];
        let (Some(end), Some(was_ctx)) = (was.end, &was.ctx) else { return false };
        if **was_ctx != *ctx || prior.reach[j].outside {
            return false;
        }
        // (…nor where a box in it placed against the viewport or the root has another containing block now)
        let above = |fixed: bool| match self.containing_block(c, fixed) {
            Ok(None) => Some(crate::walk_reuse::Above::Viewport),
            Ok(Some(cb)) if cb == self.root => Some(crate::walk_reuse::Above::Root),
            _ => None,
        };
        if [false, true].into_iter().any(|fixed| prior.reach[j].above[usize::from(fixed)].is_some_and(|was| above(fixed) != Some(was))) {
            return false;
        }
        // (…nor where a table in it with a percentage column is in another kind of container now — an anonymous one's is not
        // asked)
        let moved = |x: &Input| match x.pct_columns {
            0 => false,
            was => match NodeId::from_i64(x.nid as i64) {
                Some(table) if x.nid >= 0.0 => self.in_sizing_container(Some(table), c) != Ok(was == crate::layout::PCT_COLUMNS_ALONE),
                _ => true,
            },
        };
        if prior.reach[j].pct_columns && prior.inputs[j..end[0]].iter().any(moved) {
            return false;
        }
        let [end, runs_end, grids_end, inls_end] = end;
        let [runs_at, grids_at, inls_at] = was.start;
        // (…and the marks of its text runs, carried on whole)
        let (lo, hi) = (prior.paint.partition_point(|m| m.run < runs_at), prior.paint.partition_point(|m| m.run < runs_end));
        let at = self.inputs.len();
        let d_rec = at as i32 - j as i32;
        let d_run = self.runs.len() as i32 - runs_at as i32;
        let d_grid = self.grids.len() as i32 - grids_at as i32;
        let d_inl = self.inlines.len() as i32 - inls_at as i32;
        for k in j..end {
            let mut x = prior.inputs[k];
            x.parent = if k == j { parent } else { x.parent + d_rec };
            if x.run_count > 0 {
                x.run_start += d_run;
            }
            if crate::walk_reuse::has_grid(&x) {
                x.grid_start += d_grid;
            }
            if x.area_start >= 0 {
                x.area_start += d_grid;
            }
            if x.place_start >= 0 {
                x.place_start += d_grid;
            }
            // (…but the root's, which is first in every pass)
            if x.cb_index > 0 {
                x.cb_index += d_rec;
            } else if x.cb_index == crate::layout::CB_INLINE {
                x.cb_rect[0] += d_inl as f64;
                x.cb_rect[1] += d_inl as f64;
            }
            // (…the inline boxes its parent broke around it are its parent's to name again, `mixed_block`)
            if k == j {
                x.block_part = [-1, 0];
            } else if x.block_part[1] > 0 {
                x.block_part[0] += d_inl;
            }
            let e = &prior.extents[k];
            let shift3 = |p: [usize; 3]| [(p[0] as i32 + d_run) as usize, (p[1] as i32 + d_grid) as usize, (p[2] as i32 + d_inl) as usize];
            self.extents.push(Extent {
                start: shift3(e.start),
                end: e.end.map(|q| [(q[0] as i32 + d_rec) as usize, (q[1] as i32 + d_run) as usize, (q[2] as i32 + d_grid) as usize, (q[3] as i32 + d_inl) as usize]),
                ctx: e.ctx.clone(),
                traits: e.traits,
            });
            self.inputs.push(x);
        }
        let d = self.runs.len() as isize - runs_at as isize;
        self.paint.extend(prior.paint[lo..hi].iter().map(|m| PaintMark { run: (m.run as isize + d) as usize, ..m.clone() }));
        for u in runs_at..runs_end {
            let mut r = prior.runs[u];
            match r.kind {
                RUN_OOF | RUN_FLOAT | RUN_ATOMIC if r.font >= 0 => r.font += d_rec,
                RUN_OPEN | RUN_CLOSE | RUN_WBR => r.font += d_inl,
                RUN_BR if r.font >= 0 => r.font += d_inl,
                _ => {}
            }
            self.runs.push(r);
            self.run_texts.push(prior.run_texts[u].clone());
        }
        self.grids.extend_from_slice(&prior.grids[grids_at..grids_end]);
        self.inlines.extend_from_slice(&prior.inlines[inls_at..inls_end]);
        self.inline_nids.extend_from_slice(&prior.inline_nids[inls_at..inls_end]);
        for l in inls_at..inls_end {
            if let Some(el) = NodeId::from_i64(prior.inline_nids[l] as i64).filter(|_| prior.inline_nids[l] >= 0.0) {
                self.note_tabled(el, (l as i32 + d_inl) as usize);
            }
        }
        self.rec_index.insert(c, at as i32);
        self.spliced.push(Splice { at, was: j, n: end - j });
        true
    }

    // The elements whose subtrees hold a tree-order text (counters.rs) that is not what the last kept pass drew — each such
    // text's element and every flat ancestor of it — made once, the first time a splice asks.
    fn counted_moved(&mut self, prior: &Prior) -> &rustc_hash::FxHashSet<NodeId> {
        if self.counted_moved.is_none() {
            let mut moved = rustc_hash::FxHashSet::default();
            let now = self.generated.counted();
            if let Some(was) = prior.counted.as_ref().filter(|was| !Rc::ptr_eq(was, &now)) {
                let differs = |(k, v): (&(NodeId, usize), &Contents), other: &crate::counters::Counted| other.texts.get(k) != Some(v);
                let changed = now.texts.iter().filter(|e| differs(*e, was)).chain(was.texts.iter().filter(|e| differs(*e, &now)));
                for (&(el, _), _) in changed {
                    let mut at = Some(el);
                    while let Some(n) = at.filter(|&n| moved.insert(n)) {
                        at = crate::geometry::flat_parent(self.arena, n);
                    }
                }
            }
            self.counted_moved = Some(moved);
        }
        self.counted_moved.as_ref().expect("made above")
    }

    // What a block's child `c` is to its flow (`ws_mode` the white space mode of the box it is in): text, which is inline
    // content unless it is white space that collapses away; or an element — nothing at `display: none`, else an
    // out-of-flow box, a float, a table box with no table around it, inline content, an inline box holding a block-level
    // box (`holds_block_level`), or a block-level box.
    fn flow_part(&self, c: NodeId, ws_mode: u8) -> Result<FlowPart, &'static str> {
        let cn = self.node(c);
        match cn.kind {
            NodeKind::Text => {
                let child_mode = self.text_ws_mode(c, ws_mode)?;
                Ok(if has_content(&cn.data) || white_space_only_is_content(&cn.data, child_mode) { FlowPart::Inline } else { FlowPart::Space })
            }
            NodeKind::Element => {
                let cs = self.style(c)?;
                let cb = cs.get_box();
                let cd = self.laid_display(c, cb);
                Ok(if cd.is_none() {
                    FlowPart::Nothing
                } else if self.breaks_line(c, cd) || self.is_inline_table_part(c, cd) {
                    FlowPart::Inline
                } else if matches!(cb.clone_position(), Position::Absolute | Position::Fixed) {
                    FlowPart::Kid(Kid::OutOfFlow)
                } else if cb.clone_float() != Float::None {
                    FlowPart::Kid(Kid::Float)
                } else if matches!(cd.outside(), DisplayOutside::InternalTable | DisplayOutside::TableCaption) {
                    FlowPart::Kid(Kid::Table(0))
                } else if !matches!(cd.outside(), DisplayOutside::Inline) {
                    FlowPart::Kid(Kid::Block)
                } else if matches!(cd.inside(), DisplayInside::Flow) && self.holds_block_level(c)? {
                    FlowPart::Kid(Kid::Split)
                } else {
                    FlowPart::Inline
                })
            }
            _ => Ok(FlowPart::Nothing),
        }
    }

    // A block holding BOTH block-level boxes and inline content (§9.2.1.1): each maximal run of inline content is an
    // ANONYMOUS block of lines — a record of no element (nid −1) — among the block children in document order. Floats
    // and out-of-flow boxes join the run they are written in, as markers on its lines. A run that makes no line is
    // no box: its records are taken back, and its floats go where the next line would have started — among the
    // block's own children.
    // An inline box holding a block-level box is BROKEN around it (CSS 2.1 §9.2.1.1, CSS Display 3 §2.5): its content
    // up to the block is a piece of it on the run's lines, the block a child of this block like any other, and what
    // follows the next piece, on the next run's lines — the box's start edges on its first piece and its end edges on its
    // last, the blocks moved with its relative offset. Its pieces are inline boxes of their own, each tabled for its
    // run, and the blocks of each run of them are a fragment of it as well (layout.rs `block_part_frags`), so that the
    // element's fragments in table order are its pieces and those runs, as `getClientRects()` lists them.
    fn mixed_block(&mut self, kids: &[NodeId], idx: i32, style: &ComputedValues, ws_mode: u8) -> Step {
        let (indent, indent_bits) = indent(style)?;
        let font = self.font_info(style, style)?.centred(self.central_baseline(idx, style));
        let lines = RunLines { font, ws_mode, wrap: wrap_mode(style), indent, indent_bits, align: line_align(style) };
        self.inputs[idx as usize].display = DISPLAY_BLOCK;
        self.inputs[idx as usize].ws_mode = ws_mode;
        self.inputs[idx as usize].lines_kept = lines_kept(style);
        let mut split = Splitting::default();
        self.split_flow(kids, ws_mode, &mut split)?;
        split.path.clear();
        split.break_run();
        let Splitting { segs, tables, .. } = split;
        let mut unspent = true;
        // (…the run of blocks the boxes they are broken out of are broken around, their entries and relative chain)
        let mut part: Option<(Vec<NodeId>, [i32; 2], Option<Rel>)> = None;
        for seg in segs {
            let (c, kid, within) = match seg {
                Seg::Inline(kids, pieces) => {
                    part = None;
                    self.anonymous_run(&kids, pieces, idx, style, &lines, &mut unspent)?;
                    continue;
                }
                Seg::Box(c, kid, within) => (c, kid, within),
            };
            unspent = false;
            if within.is_empty() {
                part = None;
            } else if part.as_ref().is_none_or(|(els, ..)| *els != within) {
                let first = self.inlines.len() as i32;
                let (mut rel, mut shift): (Option<Rel>, Raise) = Default::default();
                let central = lines.font.central;
                for &el in &within {
                    let es = self.style(el)?;
                    rel = self.chain_rel(el, &es, rel.as_ref())?;
                    let parent = self.line_parent(el)?;
                    let va = self.vertical_align(&es, &parent)?;
                    let font = self.line_font(&es, style, central, None)?;
                    shift = [self.raise(va, &parent, [font.lh, font.asc], shift[0], central)?; 2];
                    let entry = self.entry(el, &es, &Edges::default(), rel.as_ref(), va.map_or(0, Va::line_mode), shift, &font)?;
                    self.table_inline(entry);
                }
                part = Some((within, [first, (self.inlines.len() as i32) - first], rel));
            }
            let at = self.inputs.len() as i32;
            let rel = part.as_ref().and_then(|(_, _, rel)| rel.as_ref());
            match kid {
                Kid::Table(t) => self.anonymous_table(&tables[t], idx, style)?,
                Kid::SummaryLine => self.summary_line(c, idx, &*self.style(c)?)?,
                // (…one moved with a relative inline box walked afresh: a splice brings its record back as its last chain
                // left it, and this one adds the chain again)
                _ if rel.is_some() => self.record(c, idx)?,
                _ => self.child_box(c, idx, style, Part::Flow)?,
            }
            if let Some((_, block_part, rel)) = &part {
                self.inputs[at as usize].block_part = *block_part;
                self.inputs[idx as usize].holds_block_parts = true;
                self.add_chain_rel(at, rel.as_ref());
            }
        }
        Ok(())
    }
    // …its content broken up, `ws_mode` the white space mode of the box it is in: into runs of inline content and the
    // block-level boxes between them — those of a broken inline box among them, at any depth — each run of table boxes an
    // anonymous table where it starts.
    fn split_flow(&self, kids: &[NodeId], ws_mode: u8, s: &mut Splitting) -> Step {
        for &c in kids {
            if let Some(details) = self.summary_missing_before(c) {
                s.open_table = false;
                s.break_run();
                s.segs.push(Seg::Box(details, Kid::SummaryLine, s.path.clone()));
            }
            match self.flow_part(c, ws_mode)? {
                FlowPart::Nothing => {}
                // (…white space between the boxes of a run of table boxes is no break in it)
                FlowPart::Space => s.place(c),
                FlowPart::Kid(Kid::Table(_)) if s.open_table => s.tables.last_mut().expect("an open run").push(c),
                FlowPart::Kid(Kid::Table(_)) => {
                    s.break_run();
                    s.tables.push(vec![c]);
                    s.segs.push(Seg::Box(c, Kid::Table(s.tables.len() - 1), s.path.clone()));
                    s.open_table = true;
                }
                FlowPart::Kid(Kid::Block) => {
                    s.open_table = false;
                    s.break_run();
                    s.segs.push(Seg::Box(c, Kid::Block, s.path.clone()));
                }
                FlowPart::Kid(Kid::Split) => {
                    s.open_table = false;
                    s.place(c);
                    s.pieces.push((c, Piece { kids: Vec::new(), first: true, last: false }));
                    s.solid = true;
                    s.path.push(c);
                    if self.lacks_summary(c) {
                        s.break_run();
                        s.segs.push(Seg::Box(c, Kid::SummaryLine, s.path.clone()));
                    }
                    let kids: Vec<NodeId> = self.children(c).collect();
                    let ws_mode = ws_mode_of(&*self.style(c)?)?;
                    on_deep_stack(|| self.split_flow(&kids, ws_mode, s))?;
                    s.path.pop();
                    s.piece(c).last = true;
                    s.solid = true;
                    // (…and a run of table boxes inside it ends with it: an anonymous table is of one parent's children)
                    s.open_table = false;
                }
                FlowPart::Inline | FlowPart::Kid(_) => {
                    s.open_table = false;
                    s.place(c);
                    s.solid = true;
                }
            }
        }
        Ok(())
    }
    // …and one run of its inline content: an anonymous block of lines, or nothing where it makes no line (`unspent`: no
    // line has taken the block's first-line indent yet).
    fn anonymous_run(&mut self, kids: &[NodeId], pieces: Vec<(NodeId, Piece)>, idx: i32, style: &ComputedValues, lines: &RunLines, unspent: &mut bool) -> Step {
        let RunLines { ref font, ws_mode, wrap, ref indent, indent_bits: bits, align } = *lines;
        let firsts = std::mem::take(&mut self.firsts);
        let first = first_styles(firsts.line.as_ref());
        let first_font = first.as_ref().map(|f| self.line_font(style, style, font.central, Some(&f.root))).transpose()?;
        let font = first_font.as_ref().unwrap_or(font);
        let bites = indent.px != 0.0 || indent.frac != 0.0 || indent.prog.is_some();
        let mark = self.mark();
        let anon = self.inputs.len() as i32;
        let mut rec = fresh_record();
        rec.nid = -1.0;
        rec.parent = idx;
        rec.display = DISPLAY_TEXT_BLOCK;
        self.push_record(rec);
        let mut g = Gather { block: style, idx: anon, runs: Vec::new(), makes_line: false, floats: Vec::new(), rel: None, isolated: false, pieces, central: font.central, first, letter: None, hoisted: None };
        g.letter = self.find_letter(firsts.letter.as_ref(), kids, ws_mode, &g)?;
        // (…the line after it none, but past one an inside marker is alone on, before a block of its item: CSS Pseudo-Elements 4
        // §2.2.1)
        let marker = |c: &NodeId| matches!(self.generated.box_info(*c), Some((_, MARKER, _)));
        let marker_alone = kids.iter().any(marker) && kids.iter().all(|c| marker(c) || self.node(*c).kind == NodeKind::Text && !has_content(&self.node(*c).data));
        let lettered = g.letter.is_some();
        if marker_alone {
            self.firsts.letter = firsts.letter.clone();
        }
        self.gather(kids, style, font, ws_mode, wrap, [0.0; 2], &mut g)?;
        let holds_oof = g.runs.iter().any(|r| matches!(r, Pending::Oof { .. }));
        let occupies = g.runs.iter().any(|r| matches!(r, Pending::Open { .. }));
        if !g.makes_line && !occupies && !holds_oof {
            let floats: Vec<NodeId> = g.floats.clone();
            self.rollback(mark);
            // (…a floated `::first-letter` that was all of it taken all the same)
            self.firsts = Firsts { letter: firsts.letter.filter(|_| !lettered), ..firsts };
            for f in floats {
                self.record(f, idx)?;
            }
            return Ok(());
        }
        let math = self.math(indent.prog.as_deref());
        let (parent, ignores_strut) = (self.inputs[idx as usize], self.ignores_strut(style));
        let r = &mut self.inputs[anon as usize];
        [r.width, r.height, r.min_w, r.max_w, r.min_h, r.max_h] = [f64::NAN; 6];
        r.height_adjoins = true;
        r.minh_adjoins = true;
        r.strut_lh = font.lh;
        r.strut_asc = font.asc;
        r.ignores_strut = ignores_strut;
        r.ws_mode = ws_mode;
        r.lines_kept = lines_kept(style);
        r.indent_px = indent.px;
        r.indent_frac = indent.frac;
        r.indent_math = math;
        r.indent_hanging = bits & 256 != 0;
        r.indent_each_line = bits & 512 != 0;
        // (…the first of them beside the item's marker)
        if *unspent {
            r.marker_line = parent.marker_line;
        }
        // (…a block with no indent writes none of it, the `spent` bit included)
        r.indent_spent = !*unspent && (bites || bits != 0);
        *unspent = false;
        r.rtl = parent.rtl;
        r.wm = parent.wm;
        // (…and its paragraphs their own direction where its block's do: Chrome and Firefox right-align
        // a Hebrew line on either side of a block child of a `plaintext` block)
        r.text_align = align;
        r.unicode_bidi = unicode_bidi(style);
        r.cuts_lines = cuts_lines(style);
        r.anon_group = true;
        self.commit(anon, font, g);
        Ok(())
    }

    // A replaced element's or a control's INTRINSIC size (`intrinsicSize`) — None for any other: the decoded image's,
    // a frame's default object size, a canvas's or an svg's from its attributes, a control's from the UA's chrome
    // or, for a button `<input>` and a `<select>`, from the label it draws measured in its own font.
    fn intrinsic(&mut self, id: NodeId) -> Result<Option<Intrinsic>, &'static str> {
        let Some(natural) = self.natural_intrinsic(id)? else { return Ok(None) };
        // (…none for an `<audio>`'s controls, which keep their own size whatever ratio is asked of them: Chrome and Firefox,
        // replaced-element-035)
        let ratio = preferred_ratio(&*self.style(id)?).filter(|_| self.node(id).rendering_tag() != "audio");
        Ok(Some(match ratio {
            // (…a `<ratio>` overriding the natural one, an `auto && <ratio>` standing in only where there is none: the
            // natural width kept, the height through the ratio — a view box's ratio only, a ratio only still)
            Some((ratio, auto)) if !(auto && natural.ratio) => match natural.ratio_only {
                true => Intrinsic::of_ratio(ratio),
                false => Intrinsic { ratio: true, ..Intrinsic::sized(natural.w, natural.w / ratio) },
            },
            _ => natural,
        }))
    }
    // …what its content gives it, before its `aspect-ratio` — under size containment (CSS Contain 2 §3.2.1) its
    // `contain-intrinsic-size`, its size with nothing in it where it names none, in each axis contained, and no natural
    // ratio in either: a 40x20 image of `contain: inline-size; width: 50px` is 50x20 in Chrome and Firefox — and 50x25 a
    // canvas, whose size attributes are its `aspect-ratio`.
    fn natural_intrinsic(&mut self, id: NodeId) -> Result<Option<Intrinsic>, &'static str> {
        let Some(content) = self.content_intrinsic(id)? else { return Ok(None) };
        let empty = match self.node(id).rendering_tag() {
            "select" => self.empty_select(id)?,
            _ if sized_by_content(self.node(id), &*self.style(id)?) => [0.0; 2],
            _ => [content.w, content.h],
        };
        let contained = contained_size(self.arena, id, &*self.style(id)?, empty);
        if contained.iter().all(|v| v.is_nan()) || sized_by_style(self.node(id)) {
            return Ok(Some(content));
        }
        // (…an axis an image or an `<svg>` gives no size has the default object size's, its view box giving it none)
        let natural = match self.node(id).rendering_tag() {
            "svg" => Some(self.svg_natural(id)?),
            crate::content_images::TAG => self.arena.content_image_box(id),
            _ => self.node(id).natural_size.map(|n| n.zoomed(crate::geometry::zoom_of(self.arena, id))),
        };
        let natural = match natural {
            Some(n) => {
                let zoom = crate::geometry::zoom_of(self.arena, id);
                self.physical_in_frame(id, NaturalSize { view_box: None, ..n }.sized_in(DEFAULT_OBJECT_SIZE.map(|v| v * zoom)))
            }
            None => [content.w, content.h],
        };
        let [w, h] = [0, 1].map(|axis| if contained[axis].is_nan() { natural[axis] } else { contained[axis] });
        Ok(Some(Intrinsic::sized(w, h)))
    }
    // A `<select>`'s content box with no option in it: a drop-down's arrow beside its text's height — its font's, in 1px of
    // padding, whatever its `line-height`; in one of `appearance: none`, no arrow and the line it asks for — and a list
    // box's rows, its font's height and 1px each (Chrome).
    fn empty_select(&mut self, id: NodeId) -> Result<[f64; 2], &'static str> {
        let style = self.style(id)?;
        let zoom = f64::from(style.effective_zoom.value());
        let font = self.font_info(&style, &style)?;
        if self.arena.is_list_box(id) {
            return Ok([0.0, self.rows_of(id, font.content_h + zoom)]);
        }
        if style.get_box().clone_appearance() == style::values::computed::Appearance::None {
            return Ok([0.0, font.lh]);
        }
        Ok([SELECT_ARROW * zoom, font.content_h + 2.0 * zoom])
    }
    // The rows list box `id` shows, of a height in the whole 64ths of a px they are laid out in.
    fn rows_of(&self, id: NodeId, row: f64) -> f64 {
        (row * 64.0).round() / 64.0 * self.arena.select_display_size(id) as f64
    }
    // A list box's content box: as wide as the widest of its rows and as tall as so many of its tallest as it shows (HTML
    // §15.5.16) — which a row's percentage padding, of the list box's width, has the layout find out at the width it gives
    // it (`rows_math`; Chrome and Firefox).
    fn list_box_size(&mut self, id: NodeId) -> Result<Intrinsic, &'static str> {
        let mut rows = Rows::default();
        self.list_box_rows(id, 0.0, &mut rows)?;
        let [w, h] = if rows.tallest == 0.0 { self.empty_select(id)? } else { [rows.widest, self.rows_of(id, rows.tallest)] };
        let mut size = Intrinsic::sized(w, h);
        if !rows.percent.is_empty() {
            let mut prog = vec![MATH_LINE, rows.tallest, 0.0];
            for row in rows.percent {
                prog.extend(row);
                prog.extend([MATH_MAX, 0.0, 0.0]);
            }
            prog.extend([MATH_SCALE, self.arena.select_display_size(id) as f64, 0.0]);
            size.rows_math = self.math(Some(&prog));
        }
        Ok(size)
    }
    // …the rows in `node`: its options and the labels of its groups (ua.css), each in its own style, `around` what the
    // boxes it is in have on its two sides.
    fn list_box_rows(&mut self, node: NodeId, around: f64, rows: &mut Rows) -> Step {
        for c in self.children(node).collect::<Vec<_>>() {
            if self.node(c).kind != NodeKind::Element && self.generated.box_info(c).is_none() {
                continue;
            }
            let style = self.style(c)?;
            if style.get_box().clone_display().is_none() {
                continue;
            }
            let (edges, borders) = (edge_lps(&style)?.0, used_borders(&style));
            let px = |lp: &LengthPercentage| f64::from(lp.resolve(style::values::computed::Length::new(0.0)).px());
            let [_, right, _, left] = std::array::from_fn(|side| edges[side].map_or(0.0, px));
            let [top_in, right_in, bottom_in, left_in] = std::array::from_fn(|side| borders[side] + edges[4 + side].map_or(0.0, px).max(0.0));
            let inside = left_in + right_in;
            let across = around + left + inside + right;
            if self.node(c).rendering_tag() != "option" && self.generated.box_info(c).is_none() {
                on_deep_stack(|| self.list_box_rows(c, across, rows))?;
                continue;
            }
            let mut text = Vec::new();
            self.collect_text(c, &mut text);
            let (font, ws_mode) = (self.font_info(&style, &style)?, ws_mode_of(&style)?);
            let position = style.get_position();
            let [taken_w, taken_h] = if position.box_sizing == BoxSizing::BorderBox { [inside, top_in + bottom_in] } else { [0.0; 2] };
            let text = collapse_run(&text, ws_mode);
            let text = self.cased(c, &style, text);
            // (…a percentage none, of the size being asked for: CSS Sizing 3 §5.2.1)
            let sized = |lp: Option<&LengthPercentage>, taken: f64| lp.filter(|lp| !lp.has_percentage()).map(|lp| (px(lp) - taken).max(0.0));
            let wide = |lp| sized(lp, taken_w);
            let tall = |lp| sized(lp, taken_h);
            let bounded = |size: f64, least: Option<f64>, most: Option<f64>| size.min(most.unwrap_or(f64::INFINITY)).max(least.unwrap_or(0.0));
            let width = wide(size_lp(&position.width)).map_or_else(|| self.line_width(&font, &text, &style), Ok)?;
            let height = tall(size_lp(&position.height)).unwrap_or_else(|| font.line_of(&text, ws_mode));
            rows.widest = rows.widest.max(across + bounded(width, wide(size_lp(&position.min_width)), wide(max_size_lp(&position.max_width))));
            let row = top_in + bounded(height, tall(size_lp(&position.min_height)), tall(max_size_lp(&position.max_height))) + bottom_in;
            rows.tallest = rows.tallest.max(row);
            if [edges[4], edges[6]].into_iter().flatten().any(|lp| lp.has_percentage()) {
                // (…its padding and borders above and below, each padding no less than 0)
                let mut around = vec![MATH_LINE, borders[0] + borders[2], 0.0];
                for lp in [edges[4], edges[6]].into_iter().flatten() {
                    let spec = spec(lp)?;
                    around.extend(spec.prog.unwrap_or_else(|| vec![MATH_LINE, spec.px, spec.frac]));
                    around.extend([MATH_LINE, 0.0, 0.0, MATH_MAX, 0.0, 0.0, MATH_SUM, 0.0, 0.0]);
                }
                rows.percent.push(if position.box_sizing == BoxSizing::BorderBox {
                    // (…which the sizes it declares have in them, and it is no less tall than)
                    let whole = |lp: Option<&LengthPercentage>| lp.filter(|lp| !lp.has_percentage()).map(px);
                    let mut row = match whole(size_lp(&position.height)) {
                        Some(height) => vec![MATH_LINE, height, 0.0],
                        None => [&[MATH_LINE, height, 0.0], &around[..], &[MATH_SUM, 0.0, 0.0]].concat(),
                    };
                    for (bound, fold) in [(whole(max_size_lp(&position.max_height)), MATH_MIN), (whole(size_lp(&position.min_height)), MATH_MAX)] {
                        row.extend(bound.into_iter().flat_map(|bound| [MATH_LINE, bound, 0.0, fold, 0.0, 0.0]));
                    }
                    [&row[..], &around[..], &[MATH_MAX, 0.0, 0.0]].concat()
                } else {
                    [&[MATH_LINE, row - top_in - bottom_in, 0.0], &around[..], &[MATH_SUM, 0.0, 0.0]].concat()
                });
            }
        }
        Ok(())
    }
    // The content size of a replaced element in its box's frame (writing_modes.rs): a control's as its lines run — its
    // inline size the width, so one of a vertical writing mode stands on its end (HTML §15.5.1) — and any other's, an
    // image's or a frame's, the physical size turned into the frame.
    fn content_intrinsic(&mut self, id: NodeId) -> Result<Option<Intrinsic>, &'static str> {
        let Some(content) = self.content_along_lines(id)? else { return Ok(None) };
        if !matches!(self.node(id).rendering_tag(), "input" | "select" | "textarea" | "meter" | "progress") || is_input(self.node(id), &["image"]) {
            let [w, h] = self.physical_in_frame(id, [content.w, content.h]);
            return Ok(Some(Intrinsic { w, h, ..content }));
        }
        Ok(Some(content))
    }
    // …a physical `[width, height]` of a box as its frame has it.
    fn physical_in_frame(&self, id: NodeId, [w, h]: [f64; 2]) -> [f64; 2] {
        if crate::writing_modes::is_vertical(self.wm(id)) { [h, w] } else { [w, h] }
    }
    // …a control's as its lines run, its inline size the width.
    fn content_along_lines(&mut self, id: NodeId) -> Result<Option<Intrinsic>, &'static str> {
        let sized = Intrinsic::sized;
        let node = self.node(id);
        let zoom = f64::from(self.style(id)?.effective_zoom.value());
        // (…a control's own size with its text's; the default object size too, where nothing gives a replaced element one:
        // Chrome's of any, Firefox's of a frame's, a canvas's, a video's)
        let zoomed = |w: f64, h: f64| sized(w * zoom, h * zoom);
        let natural = |n: NaturalSize| Intrinsic::of(n.zoomed(zoom), zoom);
        Ok(Some(match node.rendering_tag() {
            // (…one that has not come of no size, nor a gradient, which has none: Firefox, and Chrome's of an element)
            crate::content_images::TAG => match self.arena.list_image_size(id) {
                Some([w, h]) => Intrinsic { ratio: true, ..sized(w, h) },
                None => self.arena.content_image_box(id).map_or(sized(0.0, 0.0), |n| Intrinsic::of(n, zoom)),
            },
            // (…a view transition's image that of the box it was captured of)
            crate::view_transitions::TAG => node.natural_size.map_or(sized(0.0, 0.0), |n| Intrinsic::of(n, 1.0)),
            "iframe" => zoomed(300.0, 150.0),
            // (…one in a `<frameset>` its size, `frameset`: one anywhere else renders nothing, its viewport 0x0)
            "frame" => sized(0.0, 0.0),
            // (…a video's playback area its resource's natural size, its ratio too, once known — else its
            // `aspect-ratio`'s alone, that of its `width` and `height` attributes: as wide as the room there is, in Chrome and
            // Firefox — and with none, the default object size: HTML §4.8.12)
            "video" => match (self.arena.video_natural_size(id), preferred_ratio(&*self.style(id)?)) {
                (Some([w, h]), _) => Intrinsic { ratio: true, ..zoomed(w, h) },
                (None, Some((ratio, _))) => Intrinsic::of_ratio(ratio),
                (None, None) => zoomed(300.0, 150.0),
            },
            // (…the default object size, as an `<iframe>`'s — unless it shows its fallback, and is no replaced element;
            // an image's, an SVG document's root's, where its resource is one: plugins.rs `shows`)
            "object" if crate::rendered::object_shows_fallback(node) => return Ok(None),
            "object" | "embed" => node.natural_size.map_or(zoomed(300.0, 150.0), natural),
            // (…as large as the bitmap a script transferred to it)
            "canvas" => natural(node.natural_size.unwrap_or_else(|| {
                let dim = |name: &str, default: f64| node.get_attr(name).and_then(crate::validity::parse_non_negative).map_or(default, |n| n as f64);
                NaturalSize::sized(dim("width", 300.0), dim("height", 150.0))
            })),
            // (…none where it renders its alt text, and is no replaced element)
            "img" | "input" if !replaced_or_control(self.arena, id, node) => return Ok(None),
            "img" => match node.natural_size {
                Some(size) => natural(size),
                // (…one that represents nothing, or whose image is coming, of no natural size: Chrome and Firefox)
                None if img_represents_nothing(node) || self.arena.image_pending(id) => sized(0.0, 0.0),
                None => zoomed(16.0, 16.0),
            },
            "input" => {
                let ty = node.get_attr("type").map(|t| t.to_ascii_lowercase()).filter(|t| !t.is_empty()).unwrap_or_else(|| "text".into());
                match ty.as_str() {
                    "checkbox" | "radio" => zoomed(13.0, 13.0),
                    "file" => {
                        let (w, line) = self.file_line(id)?;
                        sized(w, line[0] + line[1])
                    }
                    // (…taller where its `list` names a `<datalist>`, empty or not, by the room of the tick marks it draws:
                    // Chrome's 22, Firefox's as tall either way)
                    "range" => zoomed(129.0, if self.arena.list_attribute(id).is_some() { 22.0 } else { 16.0 }),
                    // (…its size the UA style's, ua.css, and of its content the room round its swatch: Chrome)
                    "color" => zoomed(6.0, 10.0),
                    // (…an image button's its decoded image's, as an `<img>`'s: Chrome and Firefox, a 100x50 one 100x50)
                    "image" => node.natural_size.map_or(sized(0.0, 0.0), natural),
                    "date" | "time" | "datetime-local" | "month" | "week" => self.temporal_size(id)?,
                    "submit" | "reset" | "button" => {
                        let default = match ty.as_str() {
                            "submit" => "Submit",
                            "reset" => "Reset",
                            _ => "",
                        };
                        let label: Vec<u16> = node.plain_attr_units("value").unwrap_or_else(|| default.encode_utf16().collect());
                        self.label_size(id, label)?
                    }
                    // (…a text field its `size` in characters, a number field what its bounds take)
                    _ if fits_field(node, &*self.style(id)?) => self.field_size(id)?,
                    _ => {
                        let range = (ty == "number").then(|| number_columns(node)).flatten();
                        let size = node.get_attr("size").filter(|_| ty != "number").and_then(crate::validity::parse_positive);
                        let columns = range.unwrap_or(size.unwrap_or(20) as f64);
                        let spinner = if range.is_some() { self.spinner_room(id, &*self.style(id)?) } else { 0.0 };
                        let ([avg, max], line) = self.char_widths(id)?;
                        // (HTML §15.5.6, "converting a character width to pixels")
                        sized(((columns - 1.0) * avg + max).ceil() + spinner, line)
                    }
                }
            }
            "svg" => {
                self.svg_text_faces(id);
                // (…a document's root as large as the initial containing block where nothing sizes it, whatever its
                // view box: Chrome and Firefox)
                match id == self.root {
                    true => sized(self.basis.w, self.basis.h),
                    // (…one of no size and no view box as wide as the room its `aspect-ratio` has: Chrome, Firefox)
                    false => match (self.svg_natural(id)?, preferred_ratio(&*self.style(id)?)) {
                        (NaturalSize { width: None, height: None, view_box: None }, Some((ratio, _))) => Intrinsic::of_ratio(ratio),
                        // (…and one of a height alone as wide as that makes it)
                        (NaturalSize { width: None, height: Some(height), view_box }, Some((ratio, auto))) if !(auto && view_box.is_some()) => {
                            sized(height * ratio, height)
                        }
                        (natural, _) => Intrinsic::of(natural, zoom),
                    },
                }
            }
            // (…none for one whose content flows in it: `flows_content`)
            "select" | "textarea" if self.flows_content(id, &*self.style(id)?) => return Ok(None),
            "select" => {
                if self.arena.is_list_box(id) {
                    return Ok(Some(self.list_box_size(id)?));
                }
                // (…a drop-down is its widest option and an arrow, in whole px)
                let style = self.style(id)?;
                let font = self.font_info(&style, &style)?;
                let [arrow, line] = self.empty_select(id)?;
                // (…or the one it shows)
                if fits_field(node, &style) {
                    let shown = self.arena.shown_text(id).map_or(Vec::new(), |(text, _)| text);
                    let shown = self.cased(id, &style, shown);
                    return Ok(Some(sized(self.line_width(&font, &shown, &style)? + arrow, line)));
                }
                let widest = self.widest_option(id, &font, &style, 0.0, 0.0)?;
                sized((widest + arrow).ceil(), line)
            }
            // (…its `cols` characters of its average width and its `rows` lines, and a scroll bar beside them, HTML
            // §15.5.17 — whatever its `overflow`, no scroll bar here taking room of its own. The one it adds below them too
            // neither Chrome nor Firefox leaves room for)
            "textarea" => {
                let count = |name: &str, default: u64| node.get_attr(name).and_then(crate::validity::parse_positive).unwrap_or(default) as f64;
                let (cols, rows) = (count("cols", 20), count("rows", 2));
                let ([avg, _], line) = self.char_widths(id)?;
                sized((cols * avg).ceil() + SCROLL_BAR, rows * line)
            }
            "audio" => zoomed(300.0, 54.0),
            "meter" => zoomed(80.0, 16.0),
            "progress" => zoomed(160.0, 16.0),
            _ => return Ok(None),
        }))
    }
    // The font a control's text is in: its owner's, on a line no shorter than `normal` in a text field (HTML §15.5.6; Chrome
    // and Firefox), and of `normal` whatever it asks for in a drop-down of its native appearance (Chrome and Firefox).
    fn control_font(&mut self, id: NodeId, owner: &ComputedValues, block: &ComputedValues) -> Result<FontInfo, &'static str> {
        let font = self.font_info(owner, block)?;
        let node = self.node(id);
        let drop_down = native_drop_down(node, block);
        if !drop_down && (node.rendering_tag() != "input" || labelled_input(node)) {
            return Ok(font);
        }
        let face = self.face(owner)?;
        let normal = normal_line_height(font.size, face.asc, face.desc, face.gap);
        let lh = if drop_down { normal } else { font.lh.max(normal) };
        Ok(FontInfo { lh, asc: crate::font::half_leading(lh, font.content_h) + font.content_asc, ..font })
    }
    // The average and the maximum character width of a control's font (`FontMetrics::char_widths`), and its line's height.
    fn char_widths(&mut self, id: NodeId) -> Result<([f64; 2], f64), &'static str> {
        let style = self.style(id)?;
        let font = self.control_font(id, &style, &style)?;
        Ok((crate::font::with_font(font.face, |fm| fm.char_widths(font.size)).unwrap_or_default(), font.lh))
    }
    // Whether a control's content is laid out in it as any block's is, which sizes it (`fits_field`): the text of a
    // `<textarea>`, in lines as wide as it is, and the rows of a list box.
    fn flows_content(&self, id: NodeId, style: &ComputedValues) -> bool {
        let node = self.node(id);
        match node.rendering_tag() {
            "textarea" => fits_field(node, style),
            "select" => fits_field(node, style) && self.arena.is_list_box(id),
            _ => false,
        }
    }
    fn spinner_room(&self, id: NodeId, style: &ComputedValues) -> f64 {
        if is_input(self.node(id), &["number"]) {
            self.engine.and_then(|engine| engine.spinner_style(self.arena, id));
        }
        spinner_room(self.arena, id, style)
    }
    // The content box of a text field sized to its content: the line it shows, its value or its placeholder (`shown_text`),
    // and as tall as its own line however small a placeholder is — one of a line of its own, `normal` whatever it asks for
    // (Chrome and Firefox). A number field's spinner is beside its value; a placeholder is over both (Chrome).
    fn field_size(&mut self, id: NodeId) -> Result<Intrinsic, &'static str> {
        let style = self.style(id)?;
        let font = self.control_font(id, &style, &style)?;
        let spinner = self.spinner_room(id, &style);
        let sized = Intrinsic::sized;
        let Some((text, placeholder)) = self.arena.shown_text(id).filter(|(t, _)| !t.is_empty()) else {
            return Ok(sized(CARET + spinner, font.lh));
        };
        let own = if placeholder { Some(self.placeholder_style(id)?) } else { None };
        let owner = own.as_deref().unwrap_or(&style);
        let text = self.cased(id, owner, text);
        if !placeholder {
            return Ok(sized(self.line_width(&font, &text, &style)?.max(CARET) + spinner, font.line_of(&text, WS_PRE)));
        }
        let shown = self.font_info(owner, &style)?;
        let face = self.face(owner)?;
        let line = FontInfo { lh: normal_line_height(shown.size, face.asc, face.desc, face.gap), ..shown }.line_of(&text, WS_PRE);
        Ok(sized(self.line_width(&shown, &text, owner)?.max(CARET + spinner), font.lh.max(line)))
    }
    // `text`, shown of the element `id`, in the case `style` puts it in.
    fn cased(&self, id: NodeId, style: &ComputedValues, text: Vec<u16>) -> Vec<u16> {
        crate::casing::cased_text(text, style.get_inherited_text().text_transform, || Language::of(self.arena, id), true)
    }
    // The width of `text` on the one line of a control, after its `text-indent`.
    fn line_width(&self, font: &FontInfo, text: &[u16], style: &ComputedValues) -> Result<f64, &'static str> {
        if text.is_empty() {
            return Ok(0.0);
        }
        let (indent, _) = indent(style)?;
        Ok((indent.px + self.measure(font, text)).max(0.0))
    }
    // The height of the line of a control's text, in the font of `owner`, and how far its baseline is down it: with the room the
    // marks beside a value need (Chrome's; Firefox leaves a field's text where it is without them, a drop-down's not).
    fn control_line(&mut self, id: NodeId, owner: &ComputedValues, style: &ComputedValues, central: bool) -> Result<(f64, f64), &'static str> {
        let font = self.control_font(id, owner, style)?.centred(central);
        let marked = font.marks != crate::emphasis::NO_ROOM && self.node(id).rendering_tag() != "textarea" && self.arena.shown_text(id).is_some_and(|(text, placeholder)| !placeholder && !text.is_empty());
        let marks = match marked {
            true if labelled_input(self.node(id)) => font.marks,
            true => font.marks.unbounded(),
            false => crate::emphasis::NO_ROOM,
        };
        let [lh, asc] = marks.line(font.lh, font.asc);
        Ok((lh, asc))
    }
    fn placeholder_style(&self, id: NodeId) -> Result<Arc<ComputedValues>, &'static str> {
        self.engine.and_then(|e| e.placeholder_style(self.arena, id)).ok_or("placeholder-unstyled")
    }
    // A button `<input>`'s content box: its label, a line per line of it, measured in its font (`buttonInputSize`).
    fn label_size(&mut self, id: NodeId, label: Vec<u16>) -> Result<Intrinsic, &'static str> {
        let style = self.style(id)?;
        let font = self.font_info(&style, &style)?;
        let sized = Intrinsic::sized;
        if label.is_empty() {
            return Ok(sized(0.0, font.lh));
        }
        let label = self.cased(id, &style, label);
        let lines = split_label_lines(&label);
        let mut width = 0.0f64;
        for line in &lines {
            width = width.max(self.measure(&font, line));
        }
        let [lh, _] = font.marks.line(font.lh, font.asc);
        Ok(sized(width, lines.len() as f64 * lh))
    }
    // A date or time `<input>`'s content box: its fields (`temporal_fields::Part`), each with 1px of padding around
    // it, beside the button that opens its picker — a glyph of the font's size in 2px of padding, a clock's in 3px, a little
    // larger and 8px apart (Chrome).
    fn temporal_size(&mut self, id: NodeId) -> Result<Intrinsic, &'static str> {
        use crate::temporal_fields::Part;
        let style = self.style(id)?;
        let font = self.font_info(&style, &style)?;
        let zoom = style.effective_zoom.value() as f64;
        let node = self.node(id);
        let ty = node.input_type();
        let [lh, _] = font.marks.line(font.lh, font.asc);
        let wide = |font: &FontInfo, text: &str| self.measure(font, &text.encode_utf16().collect::<Vec<_>>());
        let fields: f64 = self.arena.temporal_parts(id)
            .iter()
            .map(|part| match part {
                // (…a text of nothing but a narrow no-break space, the one before AM / PM, drawing no letter spacing: Chrome's
                // flex item of that space alone takes none, `letter-spacing: 10px` making a time field 70 wider, not 80)
                Part::Text("\u{202f}") => wide(&FontInfo { ls: 0.0, ..font }, "\u{202f}"),
                Part::Text(text) => wide(&font, text),
                Part::Field { shown, .. } => shown.iter().map(|text| wide(&font, text)).fold(0.0, f64::max) + 2.0 * zoom,
            })
            .sum();
        let (button, gap) = if ty == "time" { (1.05 * font.size + 6.0 * zoom, 8.0 * zoom) } else { (font.size + 4.0 * zoom, 0.0) };
        Ok(Intrinsic::sized(fields.ceil() + gap + button, (lh + 2.0 * zoom).max(button)))
    }
    // …and a file `<input>`'s: 34 zeros wide, its line reaching as far above and below its baseline as its text and the
    // margin box of the button on it, its `::file-selector-button`, take together (Chrome).
    fn file_line(&mut self, id: NodeId) -> Result<(f64, [f64; 2]), &'static str> {
        let style = self.style(id)?;
        let font = self.font_info(&style, &style)?;
        let w = (34.0 * self.measure(&font, &[u16::from(b'0')])).ceil();
        let sides_of = |font: &FontInfo| {
            let [lh, asc] = font.marks.line(font.lh, font.asc);
            [asc, lh - asc]
        };
        let mut sides = sides_of(&font);
        if let Some(button) = self.engine.and_then(|e| e.file_button_style(self.arena, id)).filter(|b| !b.get_box().clone_display().is_none()) {
            let label = self.font_info(&button, &button)?;
            let (edges, borders, position) = (edge_lps(&button)?.0, used_borders(&button), button.get_position());
            let px = |lp: &LengthPercentage| f64::from(lp.resolve(style::values::computed::Length::new(w as f32)).px());
            // (…the button's style the engine's own, its sides physical: its line's over side is its right in a vertical mode)
            let (block, [height, least]) = if button.writing_mode.is_horizontal() {
                ([0, 2], [&position.height, &position.min_height])
            } else {
                ([1, 3], [&position.width, &position.min_width])
            };
            let around = block.map(|side| borders[side] + edges[4 + side].map_or(0.0, px));
            let content = match position.box_sizing {
                style::computed_values::box_sizing::T::BorderBox => around[0] + around[1],
                style::computed_values::box_sizing::T::ContentBox => 0.0,
            };
            let asked = |size| size_lp(size).filter(|lp| !lp.has_percentage()).map(|lp| px(lp) - content);
            let [over, under] = sides_of(&label);
            let tall = asked(height).unwrap_or(over + under).max(asked(least).unwrap_or(0.0));
            // (…its label in the middle of a height of its own)
            let above = over + (tall - over - under) / 2.0;
            for (k, line) in [above, tall - above].into_iter().enumerate() {
                sides[k] = sides[k].max(line + around[k] + edges[block[k]].map_or(0.0, px));
            }
        }
        Ok((w, sides))
    }
    // A run of text's advance in a font (`FontMetrics::measure_run`).
    fn measure(&self, font: &FontInfo, text: &[u16]) -> f64 {
        crate::font::with_font(font.face, |fm| fm.measure_run(text, font.size, font.ls, font.ws, 0.0, font.tab_px, font.tab_min)).unwrap_or(f64::NAN)
    }
    // The widest option of a drop-down `<select>`, an optgroup's indented by four spaces (Chrome): its `label`, else its
    // text, collapsed by the select's `white-space`, in the case of its `text-transform` and measured in its font.
    fn widest_option(&mut self, node: NodeId, font: &FontInfo, select: &ComputedValues, widest: f64, indent: f64) -> Result<f64, &'static str> {
        let mut widest = widest;
        for c in self.children(node).collect::<Vec<_>>() {
            let n = self.node(c);
            if n.kind != NodeKind::Element {
                continue;
            }
            if n.rendering_tag() != "option" {
                let inner = if n.rendering_tag() == "optgroup" { indent + self.measure(font, &[u16::from(b' '); 4]) } else { indent };
                widest = on_deep_stack(|| self.widest_option(c, font, select, widest, inner))?;
                continue;
            }
            let label: Vec<u16> = match n.plain_attr_units("label") {
                Some(l) if !l.is_empty() => l,
                _ => {
                    let mut out = Vec::new();
                    self.collect_text(c, &mut out);
                    out
                }
            };
            let label = collapse_run(&label, ws_mode_of(select)?);
            let label = self.cased(c, select, label);
            widest = widest.max(indent + self.measure(font, &label));
        }
        Ok(widest)
    }
    fn collect_text(&self, node: NodeId, out: &mut Vec<u16>) {
        for c in self.children(node) {
            let n = self.node(c);
            match n.kind {
                NodeKind::Text => out.extend_from_slice(&n.data),
                NodeKind::Element => on_deep_stack(|| self.collect_text(c, out)),
                _ => {}
            }
        }
    }
    // The faces of the `<text>` elements an `<svg>` renders — and of every element inside one, a `<tspan>` of a font of
    // its own — named with the pass's own (`face`): the box a geometry read gives one is measured in its faces
    // (svg_text_layout.rs), with no walk to ask for them then. Only the containers whose children render are
    // looked into, and what clips, masks or paints others, wherever it is — no `<symbol>`, shape or `<use>`, nor what is in a
    // `<defs>` for one.
    fn svg_text_faces(&mut self, id: NodeId) {
        const RESOURCES: [&str; 4] = ["clipPath", "mask", "pattern", "marker"];
        let Some(node) = self.arena.get(id) else { return };
        for &c in &node.children {
            let Some(child) = self.arena.get(c).filter(|n| crate::svg_geometry::is_svg(n)) else { continue };
            if &*child.local_name == "text" {
                if &*node.local_name != "defs" {
                    self.svg_text_content_faces(c);
                }
            } else if &*child.local_name == "defs" || RESOURCES.contains(&&*child.local_name) || crate::svg_geometry::renders_children(child) {
                on_deep_stack(|| self.svg_text_faces(c));
            }
        }
    }
    fn svg_text_content_faces(&mut self, id: NodeId) {
        if let Ok(style) = self.style(id) {
            let _ = self.face(&style);
        }
        let Some(node) = self.arena.get(id) else { return };
        for &c in &node.children {
            if self.arena.get(c).is_some_and(|n| n.kind == NodeKind::Element && crate::svg_geometry::is_svg(n)) && crate::svg_geometry::rendered_text(self.arena, c) {
                on_deep_stack(|| self.svg_text_content_faces(c));
            }
        }
    }
    // An `<svg>`'s natural size from its `width` / `height` attributes and its `viewBox` ratio (`svgIntrinsic`).
    fn svg_natural(&self, id: NodeId) -> Result<NaturalSize, &'static str> {
        let node = self.node(id);
        let style = self.style(id)?;
        let lengths = crate::svg_lengths::Lengths::new(self.arena, Some(&*style));
        // (…a negative length is an error, the attribute as good as missing, but 0 where a script set it: Chrome, Firefox)
        let length = |name: &str| {
            let given = node.get_attr(name).and_then(|v| lengths.declared(v))?;
            (given >= 0.0 || node.is_written_negative(name)).then_some(given.max(0.0))
        };
        let natural = NaturalSize { width: length("width"), height: length("height"), view_box: node.get_attr("viewBox").and_then(view_box) };
        Ok(natural.zoomed(f64::from(style.effective_zoom.value())).by_view_box(crate::writing_modes::is_vertical(self.wm(id))))
    }
    // The root element's font size, which an `rem` resolves against.
    fn root_font_size(&self) -> Result<f64, &'static str> {
        let mut cur = self.root;
        while let Some(p) = self.parent_of(cur).filter(|&p| self.node(p).kind == NodeKind::Element) {
            cur = p;
        }
        Ok(font_size(&*self.style(cur)?))
    }

    // A REPLACED leaf's record: a childless block sized from its intrinsic figures, its
    // margins never adjoining, and — for a control that draws text — where its baseline sits in its font.
    fn replaced(&mut self, id: NodeId, idx: i32, style: &ComputedValues, intrinsic: Intrinsic) -> Step {
        let node = self.node(id);
        let tag = node.rendering_tag();
        let list_box = tag == "select" && self.arena.is_list_box(id);
        // A LIST BOX showing rows is the control's box with its options stacked in it as ordinary block children:
        // its box from the intrinsic data like any replaced one's, its rows laid out inside it —
        // and its baseline read off them, not off the control.
        if list_box && self.lays_out_rows(id)? {
            let r = &mut self.inputs[idx as usize];
            r.intrinsic_w = intrinsic.w;
            r.intrinsic_h = intrinsic.h;
            r.rows_math = [crate::layout::NO_MATH, intrinsic.rows_math];
            r.replaced = true;
            r.lays_out_children = true;
            r.form_control = true;
            r.control_baseline = 2;
            r.compressible = compressible(r, node, style);
            r.ratio = intrinsic.ratio;
            r.ratio_only = intrinsic.ratio_only;
            let kids: Vec<NodeId> = self.children(id).collect();
            return self.block_contents(&kids, idx, style);
        }
        let draws_text = matches!(tag, "select" | "textarea")
            || (tag == "input"
                && !matches!(
                    node.get_attr("type").map(|t| t.to_ascii_lowercase()).as_deref(),
                    Some("checkbox" | "radio" | "range" | "image")
                ));
        let baseline = if draws_text {
            // (…its text on its own lines' baseline: the middle of its content box on a `central` one)
            let central = self.central_baseline(idx, style);
            let (mut h, mut asc) = self.control_line(id, style, style, central)?;
            // (…its placeholder's in a field that is as tall as that: Chrome)
            if tag == "input" && fits_field(node, style) && self.arena.shown_text(id).is_some_and(|(_, placeholder)| placeholder) {
                let taller = self.control_line(id, &*self.placeholder_style(id)?, style, central)?;
                if taller.0 > h {
                    (h, asc) = taller;
                }
            }
            // (…a file input's below the top of its box, and a colour's above the bottom of its own: the room round its swatch)
            Some(if is_input(node, &["file"]) {
                let line = self.file_line(id)?.1;
                (line[0] + line[1], line[0])
            } else if is_input(node, &["color"]) {
                let zoom = f64::from(style.effective_zoom.value());
                (10.0 * zoom, 4.0 * zoom)
            } else {
                (h, asc)
            })
        } else {
            None
        };
        let r = &mut self.inputs[idx as usize];
        r.display = DISPLAY_BLOCK;
        r.height_adjoins = false;
        r.minh_adjoins = false;
        r.bottom_adjoins = false;
        r.intrinsic_w = intrinsic.w;
        r.intrinsic_h = intrinsic.h;
        r.replaced = true;
        r.ratio = intrinsic.ratio;
        r.ratio_only = intrinsic.ratio_only;
        r.form_control = matches!(tag, "input" | "select" | "textarea" | "meter" | "progress");
        r.compressible = compressible(r, node, style);
        // (…these have no content that a `min-content` bound would be of: Chrome, Firefox)
        if matches!(tag, "meter" | "progress") || is_input(node, &["range", "color"]) {
            r.height_bound_kw = [0; 2];
        }
        match baseline {
            Some((line_h, asc)) => {
                // (…a list box's baseline is its content box's bottom, a textarea's its first line's, and a text control's
                // its line's: `Input::control_baseline`)
                r.control_baseline = match tag {
                    "textarea" => 4,
                    "input" if is_input(node, &["file"]) => 5,
                    "input" if is_input(node, &["color"]) => 6,
                    _ if list_box => 2,
                    _ => 1,
                };
                r.control_line_h = line_h;
                r.control_line_asc = asc;
            }
            None if r.form_control && !is_input(node, &["image"]) => r.control_baseline = 3,
            None => {}
        }
        if tag == "svg" {
            for object in crate::svg_geometry::foreign_objects(self.arena, id) {
                self.foreign_object(object, id, idx)?;
            }
        }
        self.control_text(id, idx, style)
    }

    // The record of a `<foreignObject>` of the `<svg>` `svg`, at record `parent`, and its content's: a block container that
    // is a formatting context of its own, out of the flow of a box that has none, its border box where its `x`, `y`,
    // `width` and `height` put it (`svg_geometry::foreign_rect`; its padding and borders inside it, Chrome's — Firefox
    // gives it none) and under no other property of its box: no margin, no bound, no inset. (…each figure what it is
    // at no size of the `<svg>` and what it takes of that size, both off two sizes — or, one a `min()` or a `max()`
    // with a percentage in it bends between them, its program: in a viewport of another size than that of the
    // `<svg>`'s content box, an inner `<svg>`'s, such a one is not followed)
    fn foreign_object(&mut self, id: NodeId, svg: NodeId, parent: i32) -> Step {
        const SIZE: f64 = 1024.0;
        let rect = |size: f64| crate::svg_geometry::foreign_rect(self.arena, id, svg, [size; 2]);
        let (Some(near), Some(far)) = (rect(SIZE), rect(2.0 * SIZE)) else { return Ok(()) };
        let style = self.style(id)?;
        let idx = self.inputs.len() as i32;
        let mut rec = fresh_record();
        rec.nid = id.to_f64();
        rec.parent = parent;
        rec.run_start = -1;
        rec.out_of_flow = crate::layout::OOF_FOREIGN;
        rec.cb_index = parent;
        [rec.width, rec.height, rec.min_w, rec.max_w, rec.min_h, rec.max_h] = [f64::NAN; 6];
        rec.cb_rect = std::array::from_fn(|k| 2.0 * near[k] - far[k]);
        rec.inset_frac = std::array::from_fn(|k| (far[k] - near[k]) / SIZE);
        if let Some(figures) = crate::svg_geometry::foreign_lengths(self.arena, id, svg, &style) {
            for (math, lp) in rec.inset_math.iter_mut().zip(&figures) {
                *math = self.math(spec(lp)?.prog.as_deref());
            }
        }
        rec.border_box = true;
        rec.decl_border_box = true;
        rec.starts_bfc = true;
        self.box_edges(id, &mut rec, &style, true)?;
        rec.rtl = (!style.writing_mode.is_bidi_ltr()) as u8;
        rec.wm = self.wm(id);
        [rec.scrolls_x, rec.scrolls_y] = used_overflow(self.node(id), &style).map(scrolls);
        rec.clip = self.clip_flags(id, &style);
        self.push_record(rec);
        self.rec_index.insert(id, idx);
        let kids: Vec<NodeId> = self.children(id).collect();
        self.block_contents(&kids, idx, &style)
    }

    // The record of a `<frameset>`, and those of its frames: the size of the viewport and no other, its margins around it
    // where it is in flow — the frames, and the framesets among them, placed in the rectangles it splits up into, `outer` its border
    // (framesets.rs), a frame's borders inside its own. No other property of its box applies to one: `width`, `padding`,
    // a frameset's borders (Chrome and Firefox), and all of it is physical, whatever writing mode it declares.
    fn frameset(&mut self, id: NodeId, parent: i32, [x, y, w, h]: [f64; 4], outer: Option<crate::framesets::Border>) -> Step {
        let style = self.style(id)?;
        let set = crate::framesets::is_frameset(self.arena, id);
        let idx = self.inputs.len() as i32;
        let mut rec = fresh_record();
        rec.nid = id.to_f64();
        rec.parent = parent;
        rec.display = DISPLAY_BLOCK;
        rec.run_start = -1;
        [rec.width, rec.height, rec.min_w, rec.max_w, rec.min_h, rec.max_h] = [w, h, f64::NAN, f64::NAN, f64::NAN, f64::NAN];
        rec.border_box = true;
        rec.decl_border_box = true;
        rec.starts_bfc = true;
        if !set {
            [rec.bt, rec.br, rec.bb, rec.bl] = used_borders(&style);
        }
        if outer.is_some() {
            rec.out_of_flow = 1;
            rec.cb_index = parent;
            [rec.inset_left, rec.inset_top] = [x, y];
        } else {
            self.box_edges(id, &mut rec, &style, parent >= 0)?;
            [rec.bt, rec.br, rec.bb, rec.bl, rec.pt, rec.pr, rec.pb, rec.pl] = [0.0; 8];
            for padding in 4..8 {
                (rec.edge_px[padding], rec.edge_frac[padding], rec.edge_math[padding]) = (0.0, 0.0, crate::layout::NO_MATH);
            }
            rec.orthogonal = crate::writing_modes::orthogonal(rec.wm, self.outer_wm(id));
        }
        self.push_record(rec);
        self.rec_index.insert(id, idx);
        if set {
            let zoom = f64::from(style.effective_zoom.value());
            let (cells, border) = crate::framesets::cells(self.arena, id, [w, h], outer, zoom);
            for (child, cell) in cells {
                on_deep_stack(|| self.frameset(child, idx, cell, Some(border)))?;
            }
        }
        Ok(())
    }

    // The margins, padding and borders of a box's record, a percentage among them against the containing block's INLINE SIZE,
    // all eight — here where the record has no parent to resolve them against (`edge_basis`) — and the values they are.
    fn box_edges<'s>(&mut self, id: NodeId, rec: &mut Input, style: &'s ComputedValues, edge_basis: bool) -> Result<[Option<&'s LengthPercentage>; 8], &'static str> {
        let (mut edges, auto) = edge_lps(style)?;
        rec.auto_margins = auto;
        // (…a native checkbox or radio button is its widget alone, whatever padding and border it declares: Chrome, Firefox)
        let widget_alone = is_toggle(self.node(id)) && !plain_toggle(self.arena, id, self.node(id));
        if widget_alone {
            edges[4..].fill(None);
        }
        // (…nor has a table's cell a margin, whose length is reported all the same: geometry.rs `declared_by_style`)
        if style.get_box().clone_display().inside() == DisplayInside::TableCell {
            edges[..4].iter_mut().filter(|lp| lp.is_some_and(|lp| lp.has_percentage())).for_each(|lp| *lp = None);
        }
        let parts = if !edges.iter().flatten().any(|lp| lp.has_percentage()) {
            EdgeParts::at(&edges, 0.0)?
        } else if !edge_basis && self.basis.w.is_nan() {
            // (…and a percentage edge against no basis resolves to 0)
            EdgeParts::at(&edges, 0.0)?
        } else if !edge_basis {
            EdgeParts::at(&edges, self.basis.in_frame(self.outer_wm(id)).w)?
        } else {
            EdgeParts::linear(&edges)?.map_or_else(|| EdgeParts::clamped(&edges), Ok)?
        };
        [rec.mt, rec.mr, rec.mb, rec.ml, rec.pt, rec.pr, rec.pb, rec.pl] = parts.px;
        rec.edge_px = parts.px;
        rec.edge_frac = parts.frac;
        for k in 0..8 {
            rec.edge_math[k] = self.math(parts.prog[k].as_deref());
        }
        [rec.bt, rec.br, rec.bb, rec.bl] = match self.collapse.get(&id) {
            Some(&collapsed) => collapsed,
            None if widget_alone => [0.0; 4],
            None => used_borders(style),
        };
        Ok(edges)
    }

    // The text a form control SHOWS (`RealmArena::shown_text`) as its record's runs, which the layout lays out as lines in
    // its content box and its size never reads (layout.rs `control_lines`): a textarea's wrapped as its own `white-space`
    // says, its spaces and its line breaks its value's to keep whatever that says (Chrome and Firefox), and any other
    // control's on a line of its own, preserved, as its inner editor holds it. In the control's font, or its
    // `::placeholder`'s while that is what it shows.
    fn control_text(&mut self, id: NodeId, idx: i32, style: &ComputedValues) -> Step {
        // (…but a CUSTOMIZABLE select, `appearance: base-select`, which shows no drop-down face)
        if crate::pickers::is_base(style) {
            return Ok(());
        }
        let textarea = self.node(id).rendering_tag() == "textarea";
        let Some((text, placeholder)) = self.arena.shown_text(id).filter(|(t, _)| !t.is_empty()) else {
            // (…a textarea a line for its caret with nothing in it, which it scrolls as tall as: Chrome and Firefox)
            if textarea {
                let lh = self.control_font(id, style, style)?.lh;
                let r = &mut self.inputs[idx as usize];
                (r.strut_lh, r.keeps_line) = (lh, KEEPS_CARET_LINE);
            }
            return Ok(());
        };
        let own;
        let owner: &ComputedValues = if placeholder {
            own = self.placeholder_style(id)?;
            &own
        } else {
            style
        };
        let central = self.central_baseline(idx, style);
        let font = self.control_font(id, owner, style)?.centred(central);
        // (…in the case its `text-transform` lays it out in)
        let cased = crate::casing::cased(&text, owner.get_inherited_text().text_transform, || Language::of(self.arena, id), true);
        let (text, cased_from) = cased.map_or((text, None), |cased| (cased.text, cased.from));
        let ws_mode = match ws_mode_of(owner)? {
            _ if !textarea => WS_PRE,
            WS_NOWRAP => WS_PRE,
            WS_NORMAL | WS_PRE_LINE => WS_PRE_WRAP,
            mode => mode,
        };
        // (…and a line for the caret after a line break the value ends in: Chrome and Firefox)
        let caret_line = textarea && !placeholder && text.last() == Some(&0x0A);
        let faces = other_faces(&font, &text, ws_mode);
        let (owners, sources) = (vec![(0, id.to_f64())], vec![Source { cased_from, ..Source::whole(id, CONTROL_VALUE) }]);
        let run = Pending::Text { font, text, first: None, wrap: in_language(wrap_mode(owner), self.arena, id), ws: ws_mode, shift: [0.0; 2], faces, owners, sources, isolated: false, justify: text_justify(owner) };
        let g = Gather { block: style, idx, runs: vec![run], makes_line: true, floats: Vec::new(), rel: None, isolated: false, pieces: Vec::new(), central, first: None, letter: None, hoisted: None };
        // (…a drop-down's, by the inside of its frame: Chrome)
        let select = self.node(id).is_html_named("select");
        let drop_down = native_drop_down(self.node(id), style);
        // …and a textarea's placeholder is a block of its own (Chrome and Firefox)
        let strut = match (drop_down, textarea) {
            (true, _) => self.control_font(id, style, style)?.centred(central),
            (_, true) => font,
            _ => self.font_info(style, style)?.centred(central),
        };
        let (indent, indent_bits) = indent(style)?;
        let indent_math = self.math(indent.prog.as_deref());
        let beside = if drop_down { DROP_DOWN_ARROW * f64::from(style.effective_zoom.value()) } else { self.spinner_room(id, style) };
        let r = &mut self.inputs[idx as usize];
        r.strut_lh = strut.lh;
        r.strut_asc = strut.asc;
        r.ws_mode = ws_mode;
        r.lines_kept = lines_kept(style);
        r.text_align = line_align(style);
        r.unicode_bidi = unicode_bidi(style);
        r.indent_px = indent.px + if drop_down { 4.0 * f64::from(style.effective_zoom.value()) } else { 0.0 };
        r.indent_frac = indent.frac;
        r.indent_math = indent_math;
        r.indent_hanging = indent_bits & 256 != 0;
        r.indent_each_line = indent_bits & 512 != 0;
        r.text_overflows = textarea || !(placeholder || select);
        r.beside = beside;
        r.cuts_lines = cuts_lines(style);
        r.keeps_line = if caret_line { KEEPS_CARET_LINE } else { KEEPS_NO_LINE };
        self.commit(idx, &strut, g);
        if let Some(mark) = self.paint.last_mut().filter(|_| placeholder) {
            mark.placeholder = true;
        }
        Ok(())
    }

    // …and the text of a `<textarea>` its lines size (`flows_content`): a text block's, with a line for its caret where there
    // is no text to be on, and never smaller than the caret (Chrome).
    fn flowed_text(&mut self, id: NodeId, idx: i32, style: &ComputedValues) -> Step {
        let caret = self.font_info(style, style)?.centred(self.central_baseline(idx, style));
        // (…or its `text-indent` where it is on a line of its own, a first one, which `hanging` leaves out: Chrome and Firefox)
        let empty = self.arena.shown_text(id).is_none_or(|(text, _)| text.is_empty());
        let (indent, indent_bits) = indent(style)?;
        let least = if empty && indent_bits & 256 == 0 { indent.px.max(CARET) } else { CARET };
        let r = &mut self.inputs[idx as usize];
        r.display = DISPLAY_TEXT_BLOCK;
        r.strut_lh = caret.lh;
        r.strut_asc = caret.asc;
        r.intrinsic_w = least;
        r.intrinsic_h = caret.lh;
        r.keeps_line = KEEPS_CARET_LINE;
        self.control_text(id, idx, style)
    }

    // Does a replaced box lay CSS boxes out inside itself: a rendered element child?
    fn lays_out_rows(&self, id: NodeId) -> Result<bool, &'static str> {
        for c in self.children(id) {
            if self.node(c).kind == NodeKind::Element && !self.laid_display(c, self.style(c)?.get_box()).is_none() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Whether `id` is a line break, or a place for one, whatever box its display would make it: a `<br>` or a `<wbr>` in a flex or
    // grid container's run of bare text, though the style engine blockifies it as the container's child; and a `<br>` that is a
    // part of a table, wherever it is (Chrome and Firefox).
    fn breaks_line(&self, id: NodeId, display: Display) -> bool {
        let of_items = || {
            // (…an inline one is a break wherever it is)
            if matches!((display.outside(), display.inside()), (DisplayOutside::Inline, DisplayInside::Flow)) {
                return false;
            }
            let container = self.layout_parent(id).filter(|&p| self.node(p).kind == NodeKind::Element);
            container.and_then(|p| Some(self.laid_display(p, self.style(p).ok()?.get_box()))).is_some_and(|d| d.is_item_container())
        };
        match self.node(id).rendering_tag() {
            "br" => matches!(display.outside(), DisplayOutside::InternalTable | DisplayOutside::TableCaption) || of_items(),
            "wbr" => of_items(),
            _ => false,
        }
    }
    // Whether `id`, of `display`, is a part of a table in an inline box, a ruby container among them, with no table around it: it
    // and those beside it are an anonymous `inline-table` on the line (CSS Tables 3 §3.1).
    fn is_inline_table_part(&self, id: NodeId, display: Display) -> bool {
        matches!(display.outside(), DisplayOutside::InternalTable | DisplayOutside::TableCaption)
            && self.layout_parent(id).filter(|&p| self.node(p).kind == NodeKind::Element).and_then(|p| Some((p, self.style(p).ok()?))).is_some_and(|(p, style)| {
                let d = self.laid_display(p, style.get_box());
                matches!((d.outside(), d.inside()), (DisplayOutside::Inline, DisplayInside::Flow)) || self.ruby_inside(p, &style).is_some()
            })
    }
    // The parts of a table among `kids`, the first of them one in an inline box, that one anonymous `inline-table` holds: those
    // after it, with nothing but white space between them — and how many of `kids` they and that white space are.
    fn inline_table(&self, kids: &[NodeId], ws_mode: u8) -> Result<(Vec<NodeId>, usize), &'static str> {
        let (mut parts, mut to) = (vec![kids[0]], 1);
        for (at, &c) in kids.iter().enumerate().skip(1) {
            match self.node(c).kind {
                NodeKind::Text if matches!(self.flow_part(c, ws_mode)?, FlowPart::Space) => {}
                NodeKind::Element if self.is_inline_table_part(c, self.laid_display(c, self.style(c)?.get_box())) => {
                    parts.push(c);
                    to = at + 1;
                }
                NodeKind::Element | NodeKind::Text => break,
                _ => {}
            }
        }
        Ok((parts, to))
    }
    // The style of the flex or grid container whose item `id` is, where it is one's: a child of that box itself.
    fn item_container(&self, id: NodeId) -> Option<Arc<ComputedValues>> {
        let parent = self.layout_parent(id).filter(|&p| self.node(p).kind == NodeKind::Element)?;
        let style = self.style(parent).ok()?;
        let inline = || legacy_box(&style) && self.style(id).is_ok_and(|own| legacy_inline_child(&own));
        // (…nor is a fieldset's rendered legend an item)
        (self.laid_display(parent, style.get_box()).is_item_container() && !self.rendered_legend(id) && !inline()).then_some(style)
    }
    // …and that of an `inside` one.
    fn items_container(&self, id: NodeId, inside: DisplayInside) -> Option<Arc<ComputedValues>> {
        self.item_container(id).filter(|style| style.get_box().clone_display().inside() == inside)
    }

    // A flex or grid container's items (`boxItems`), in document order with each one's `order`: every in-flow element
    // child, the out-of-flow ones apart — and each run of bare text (with any `<br>` / `<wbr>` in it) between two of
    // them an ANONYMOUS item of its own, where it holds anything but white space.
    // …a LEGACY box's (`legacy`) its inline-level children in those runs too, and in the order of their
    // `-webkit-box-ordinal-group` — an anonymous item's the initial 1.
    #[allow(clippy::type_complexity)]
    fn box_items(&self, id: NodeId, legacy: bool) -> Result<(Vec<(i32, FlexItem)>, Vec<NodeId>), &'static str> {
        let mut items: Vec<(i32, FlexItem)> = Vec::new();
        let mut oof: Vec<NodeId> = Vec::new();
        let mut run: Vec<NodeId> = Vec::new();
        let anonymous_order = legacy as i32;
        let flush = |walk: &Self, run: &mut Vec<NodeId>, items: &mut Vec<(i32, FlexItem)>| {
            let kept = run.iter().any(|&k| {
                let n = walk.node(k);
                n.kind == NodeKind::Element || has_content(&n.data)
            });
            let run = std::mem::take(run);
            if kept {
                items.push((anonymous_order, FlexItem::Text(run)));
            }
        };
        if self.lacks_summary(id) {
            items.push((0, FlexItem::SummaryLine));
        }
        for c in self.children(id) {
            if self.summary_missing_before(c).is_some() {
                flush(self, &mut run, &mut items);
                items.push((0, FlexItem::SummaryLine));
            }
            let n = self.node(c);
            match n.kind {
                NodeKind::Text => run.push(c),
                NodeKind::Element => {
                    let cs = self.style(c)?;
                    let b = cs.get_box();
                    if self.laid_display(c, b).is_none() {
                        continue;
                    }
                    if matches!(n.rendering_tag(), "br" | "wbr") || (legacy && legacy_inline_child(&cs)) {
                        run.push(c);
                        continue;
                    }
                    flush(self, &mut run, &mut items);
                    if matches!(b.clone_position(), Position::Absolute | Position::Fixed) {
                        oof.push(c);
                    } else if legacy {
                        items.push((cs.get_box().clone__webkit_box_ordinal_group(), FlexItem::Element(c)));
                    } else {
                        items.push((cs.get_position().order, FlexItem::Element(c)));
                    }
                }
                _ => {}
            }
        }
        flush(self, &mut run, &mut items);
        Ok((items, oof))
    }

    // A FLEX container: its axes as the codes the layout reads, its gaps, and its items — in
    // `order`, each its own record with what the layout sizes it from — then its out-of-flow children, placed by its
    // alignment.
    fn flex(&mut self, id: NodeId, idx: i32, style: &ComputedValues) -> Step {
        let (mut items, oof) = self.box_items(id, legacy_box(style))?;
        items.sort_by_key(|&(order, _)| order);
        self.flex_items(id, idx, style, FlexPlan::of(style), items, oof)
    }

    // A flex container's record and its items, on `plan`, in the order given.
    fn flex_items(&mut self, id: NodeId, idx: i32, style: &ComputedValues, plan: FlexPlan, items: Vec<(i32, FlexItem)>, oof: Vec<NodeId>) -> Step {
        let pos = style.get_position();
        // (…a legacy box's alignment its `-webkit-box-pack` and `-webkit-box-align`, an item's own none: `legacy_box`)
        let legacy = legacy_box(style);
        let (justify, items_align) = if legacy {
            use style::computed_values::_webkit_box_align::T as BoxAlign;
            use style::computed_values::_webkit_box_pack::T as BoxPack;
            use style::values::specified::align::AlignFlags as F;
            let b = style.get_box();
            let justify = match b.clone__webkit_box_pack() {
                BoxPack::Start => F::FLEX_START,
                BoxPack::Center => F::CENTER,
                BoxPack::End => F::FLEX_END,
                BoxPack::Justify => F::SPACE_BETWEEN,
            };
            let align = match b.clone__webkit_box_align() {
                BoxAlign::Stretch => Kw::Stretch,
                BoxAlign::Start => Kw::FlexStart,
                BoxAlign::Center => Kw::Center,
                BoxAlign::Baseline => Kw::Baseline,
                BoxAlign::End => Kw::FlexEnd,
            };
            (justify, align)
        } else {
            (pos.justify_content.primary(), align_kw(pos.align_items.0))
        };
        let cross_gap = gap(if plan.column { &pos.column_gap } else { &pos.row_gap })?;
        let main_gap = gap(if plan.column { &pos.row_gap } else { &pos.column_gap })?;
        let wm = self.wm(id);
        let r = &mut self.inputs[idx as usize];
        r.display = crate::layout::DISPLAY_FLEX;
        r.flex_main_is_x = plan.main_is_x;
        r.flex_justify = plan.justify_code(justify, wm);
        r.flex_wrap = plan.wrap != FlexWrap::Nowrap;
        r.flex_balanced = plan.wrap.is_balanced();
        r.flex_line_count = pos.flex_line_count.0.max(1) as u32;
        r.flex_cross_flip = plan.cross_flip;
        r.flex_align_content = align_content_code(pos.align_content.primary());
        r.flex_main_reverse = plan.main_reverse;
        r.flex_dir_reverse = plan.flex_reverse;
        r.flex_cross_far = plan.cross_far;
        [r.flex_cross_gap, r.flex_cross_gap_frac] = [cross_gap.px, cross_gap.frac];
        let cross_gap_math = self.math(cross_gap.prog.as_deref());
        self.inputs[idx as usize].flex_cross_gap_math = cross_gap_math;
        // (…and the main gap only between two items or more)
        if items.len() > 1 {
            let main_gap_math = self.math(main_gap.prog.as_deref());
            let r = &mut self.inputs[idx as usize];
            r.flex_main_gap = main_gap.px;
            r.flex_main_gap_frac = main_gap.frac;
            r.flex_main_gap_math = main_gap_math;
        }
        for (_, item) in items {
            let at = self.inputs.len() as i32;
            let (own_align, own_sides, basis, cross, auto) = match item {
                FlexItem::Element(c) => {
                    self.child_box(c, idx, style, Part::FlexItem)?;
                    let cs = self.style(c)?;
                    let (_, auto) = edge_lps(&cs)?;
                    let cpos = cs.get_position();
                    // (…its sizes its own frame's, the other way round from the container's for an orthogonal item)
                    let cross_is_width = plan.main_is_x == self.inputs[at as usize].orthogonal;
                    let cross = CrossSize::of(if cross_is_width { &cpos.width } else { &cpos.height });
                    let (own_align, basis) = if legacy {
                        let r = &self.inputs[at as usize];
                        let fits = plan.main_is_x && !r.orthogonal && !r.replaced && CrossSize::of(&cpos.width) == CrossSize::Auto;
                        (Kw::Auto, if fits { FlexBasisSpec::FIT } else { FlexBasisSpec::AUTO })
                    } else {
                        (align_kw(cpos.align_self.0), FlexBasisSpec::of(&cs)?)
                    };
                    (own_align, self.own_sides(c), basis, cross, auto)
                }
                item => {
                    self.anonymous_item(id, idx, style, &item)?;
                    let fits = legacy && plan.main_is_x;
                    if fits {
                        self.inputs[at as usize].flex_shrink = 0.0;
                    }
                    (Kw::Auto, flow_sides(style), if fits { FlexBasisSpec::FIT } else { FlexBasisSpec::AUTO }, CrossSize::Auto, 0)
                }
            };
            let cross_auto_margin = if plan.main_is_x { auto & (4 | 8) != 0 } else { auto & (1 | 2) != 0 };
            let align = match plan.cross_align(items_align, own_align, own_sides, true) {
                // (…an item takes no part in it whose `auto` cross margins place it: CSS Flexbox 1 §8.3)
                Kw::Baseline | Kw::LastBaseline if cross_auto_margin => Kw::FlexStart,
                align => align,
            };
            let basis_math = self.math(basis.prog.as_deref());
            let r = &mut self.inputs[at as usize];
            r.flex_basis_frac = basis.frac;
            r.flex_basis_cb = basis.px;
            r.flex_basis_math = basis_math;
            r.flex_basis_kw = basis.keyword;
            let stretches = align == Kw::Stretch && !cross_auto_margin;
            r.flex_stretch = stretches && cross == CrossSize::Auto;
            r.stretches_auto_cross = stretches && cross == CrossSize::Stretch;
            let align = if align == Kw::Stretch && plan.cross_far { Kw::FlexEnd } else { align };
            r.flex_cross_align = match align {
                Kw::Center => 1,
                Kw::FlexEnd => 2,
                Kw::Baseline => 3,
                Kw::LastBaseline => 4,
                _ => 0,
            };
            r.flex_item_auto = plan.auto_margin_bits(auto);
        }
        for c in oof {
            let cs = self.style(c)?;
            let own = if legacy { Kw::Auto } else { align_kw(cs.get_position().align_self.0) };
            let code = match plan.cross_align(items_align, own, self.own_sides(c), false) {
                Kw::Center => 1,
                Kw::FlexEnd => 2,
                _ => 0,
            };
            let at = self.out_of_flow(c, idx)?;
            self.inputs[at as usize].flex_cross_align = code;
        }
        Ok(())
    }

    // A TABLE: its structure — its record, the
    // column declarations on the grids stream, a record per row group and row, its cells walked under their rows (an
    // anonymous one around each run of stray content) and its captions.
    fn table(&mut self, id: NodeId, idx: i32, style: &ComputedValues, role: Role, parent: i32) -> Step {
        let kids: Vec<NodeId> = self.children(id).collect();
        self.table_of(Some(id), id, &kids, idx, style, role, parent)
    }
    // The record of an ANONYMOUS box in `container`, a formatting context of its own: no element, no edges, every size
    // `auto`, in its container's direction.
    fn anonymous_record(&self, container: NodeId, parent: i32, style: &ComputedValues) -> Input {
        let mut rec = fresh_record();
        rec.nid = -1.0;
        rec.parent = parent;
        rec.run_start = -1;
        rec.flex_shrink = 1.0;
        [rec.width, rec.height, rec.min_w, rec.max_w, rec.min_h, rec.max_h] = [f64::NAN; 6];
        rec.starts_bfc = true;
        rec.rtl = (!style.writing_mode.is_bidi_ltr()) as u8;
        // (…laid out in its container's frame, as an anonymous box inherits its writing mode)
        rec.wm = self.wm(container);
        rec.legacy_align = legacy_align(style);
        rec
    }
    // …and of one in its container's own flow, its margins and height adjoining what is in it.
    fn anonymous_flow(&self, container: NodeId, parent: i32, style: &ComputedValues) -> Input {
        Input { starts_bfc: false, height_adjoins: true, minh_adjoins: true, bottom_adjoins: true, ..self.anonymous_record(container, parent, style) }
    }
    // A `<details>` that has no summary: a line for the one its UA shadow tree holds, before what it has.
    fn without_summary(&mut self, id: NodeId, idx: i32, style: &ComputedValues) -> Step {
        if multicol(style) {
            self.columns(idx, style)?;
        }
        self.summary_line(id, idx, style)?;
        let kids: Vec<NodeId> = self.children(id).collect();
        if self.holds_flow(&kids)? {
            return self.block_contents(&kids, idx, style);
        }
        self.anonymous_block(self.anonymous_flow(id, idx, style), &kids, style)?;
        let ws_mode = ws_mode_of(style)?;
        let rec = &mut self.inputs[idx as usize];
        (rec.display, rec.ws_mode, rec.lines_kept) = (DISPLAY_BLOCK, ws_mode, lines_kept(style));
        Ok(())
    }
    fn summary_line(&mut self, id: NodeId, parent: i32, style: &ComputedValues) -> Step {
        // (…what is on it told by its width alone, the marker, which takes no spacing, and the label Chrome 159 and Firefox 162
        // give it, in English)
        let text = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let font = self.font_info(style, style)?;
        let marker = self.measure(&FontInfo { ls: 0.0, ws: 0.0, ..font }, &text("\u{25B8} "));
        let width = marker + self.line_width(&font, &self.cased(id, style, text("Details")), style)?;
        let contain_size = if style.writing_mode.is_vertical() { [f64::NAN, width] } else { [width, f64::NAN] };
        self.anonymous_block(Input { keeps_line: KEEPS_LINE_BOX, contain_size, ..self.anonymous_flow(id, parent, style) }, &[], style)
    }
    fn anonymous_block(&mut self, rec: Input, kids: &[NodeId], style: &ComputedValues) -> Step {
        let at = self.inputs.len() as i32;
        self.push_record(rec);
        self.block_contents(kids, at, style)
    }
    // Is `id` a `<details>` with no `<summary>` child, whose UA one is a line above what it has? (…a ruby's is on the line of that)
    fn lacks_summary(&self, id: NodeId) -> bool {
        self.arena.lacks_summary(id) && !self.is_ruby(id)
    }
    // …and the one with no box of its own (`display: contents`) whose `::details-content` box `c` is: its summary's line is in
    // the flow `c` is in.
    fn summary_missing_before(&self, c: NodeId) -> Option<NodeId> {
        let (details, which) = self.node(c).generated_of?;
        (usize::from(which) == DETAILS_CONTENT && self.lacks_summary(details) && self.boxless(details)).then_some(details)
    }
    // Is one of `kids` a block-level box in flow?
    fn holds_flow(&self, kids: &[NodeId]) -> Result<bool, &'static str> {
        for &c in kids {
            if self.node(c).kind == NodeKind::Element && self.is_block_level_child(c)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // An ANONYMOUS table (CSS 2.1 §17.2.1) around a run of `kids` — consecutive table boxes a block holds with no table
    // around them: a row, a row group, a cell, a column or a caption — in the block at record `parent` whose style it
    // inherits: no element, no box of its own beyond the table's (no border, no padding, an `auto` width and
    // `table-layout`), its cells and rows as a table's. Chrome makes one table of a block's consecutive orphan rows,
    // sharing their columns (three rows of 38.4, 48 and 19.2-wide pieces are one 105.6-wide table).
    fn anonymous_table(&mut self, kids: &[NodeId], parent: i32, style: &ComputedValues) -> Step {
        // (…the element it is in by the flat tree, which the record it hangs from may not be: an anonymous cell's has none)
        let container = self.layout_parent(kids[0]).ok_or("anonymous table in no element")?;
        let at = self.inputs.len() as i32;
        let rec = self.anonymous_record(container, parent, style);
        self.push_record(rec);
        // (…a formatting context of its own, out of which no box spans the columns)
        let columned = std::mem::take(&mut self.columned);
        let done = self.table_of(None, container, kids, at, style, Role::Flow, parent);
        self.columned = columned;
        done
    }
    #[allow(clippy::too_many_arguments)]
    fn table_of(&mut self, table: Option<NodeId>, container: NodeId, kids: &[NodeId], idx: i32, style: &ComputedValues, role: Role, parent: i32) -> Step {
        use style::computed_values::border_collapse::T as BorderCollapse;
        let collapses = style.get_inherited_table().border_collapse == BorderCollapse::Collapse;
        let mut grid = self.table_grid(table, container, kids)?;
        // (…rows holding no cell at all are no columns either: an empty orphan row's anonymous table is one of no width)
        let empty = grid.col_count == 0 && grid.rows.iter().all(|r| r.cells.is_empty());
        // (…and columns over no row are a table as wide as they declare and of no height: Chrome's 50 for one orphan
        // `display: table-column; width: 50px`)
        if !empty && grid.col_count == 0 {
            return Err("table-half-empty");
        }
        if grid.rows.is_empty() && grid.captions.is_empty() && kids.iter().any(|&c| self.node(c).kind == NodeKind::Text && has_content(&self.node(c).data)) {
            return Err("table of bare text");
        }
        // A COLLAPSING table (§17.6.2) spaces nothing and has no padding, and its border is the outer half of its rim
        // cells' collapsed borders, whose inner halves the cells hold (`edgeInsets`): none where it has no grid (Chrome,
        // Firefox).
        if collapses {
            let gridded = !grid.rows.is_empty() && grid.col_count > 0;
            let [top, right, bottom, left] = if gridded { self.collapse_borders(&mut grid, style)? } else { [0.0; 4] };
            let r = &mut self.inputs[idx as usize];
            // (…none: a percentage padding resolves to nothing either, its fraction and its program dropped with it)
            [r.pt, r.pr, r.pb, r.pl] = [0.0; 4];
            r.edge_px[4..].fill(0.0);
            r.edge_frac[4..].fill(0.0);
            r.edge_math[4..].fill(crate::layout::NO_MATH);
            [r.bt, r.br, r.bb, r.bl] = [top, right, bottom, left];
            (r.decl_edges_x, r.decl_edges_y) = (left + right, top + bottom);
        }
        let spacing = style.get_inherited_table().border_spacing.clone();
        let parent_display = if parent >= 0 { Some(self.inputs[parent as usize].display) } else { None };
        {
            use style::computed_values::table_layout::T as TableLayout;
            let r = &mut self.inputs[idx as usize];
            r.display = crate::layout::DISPLAY_TABLE;
            [r.sp_x, r.sp_y] = if collapses { [0.0; 2] } else { [spacing.horizontal().to_f64_px(), spacing.vertical().to_f64_px()] };
            r.self_sizes = role != Role::OutOfFlow && parent_display.is_none_or(|d| d == DISPLAY_BLOCK);
            r.table_fixed = table.is_some() && style.get_table().table_layout == TableLayout::Fixed;
            r.grid_start = self.grids.len() as i32;
        }
        // The columns: each's declared width, a plain percentage apart, spread over the span it covers.
        let n = grid.col_count;
        let (mut spec, mut pct) = (vec![f64::NAN; n], vec![0.0f64; n]);
        let mut at = 0usize;
        for &col in &grid.columns {
            let span = span_attr(self.node(col).get_attr("span"), 1, SPAN_MAX);
            let cs = self.style(col)?;
            let (frac, px) = match size_lp(&cs.get_position().width) {
                Some(lp) => match plain_percentage(lp) {
                    Some(f) => (Some(f), None),
                    None if !lp.has_percentage() => (None, Some(length(lp)?)),
                    None => (None, None),
                },
                None => (None, None),
            };
            for k in 0..span {
                if at + k >= n {
                    break;
                }
                match (frac, px) {
                    (Some(f), _) => pct[at + k] = pct[at + k].max(f),
                    (None, Some(px)) => spec[at + k] = if spec[at + k].is_nan() { px.max(0.0) } else { spec[at + k].max(px) },
                    _ => {}
                }
            }
            at += span;
        }
        self.grids.push(n as f64);
        for k in 0..n {
            self.grids.push(spec[k]);
            self.grids.push(pct[k]);
        }
        // The rows, grouped as their groups hold them, in render order (header, body, footer).
        let mut percentages = pct.iter().any(|&pct| pct > 0.0);
        let mut i = 0;
        while i < grid.rows.len() {
            let Some(gi) = grid.rows[i].group else {
                percentages |= self.table_row(&grid, i, idx, style)?;
                i += 1;
                continue;
            };
            let g = grid.groups[gi].el;
            let at = self.table_part(g, idx, crate::layout::DISPLAY_TABLE_ROW_GROUP)?;
            while i < grid.rows.len() && grid.rows[i].group == Some(gi) {
                percentages |= self.table_row(&grid, i, at, style)?;
                i += 1;
            }
        }
        if percentages {
            let alone = self.in_sizing_container(table, container)?;
            self.inputs[idx as usize].pct_columns = if alone { crate::layout::PCT_COLUMNS_ALONE } else { crate::layout::PCT_COLUMNS_WIDEN };
        }
        for g in grid.groups.iter().filter(|g| g.first < 0) {
            let at = self.table_part(g.el, idx, crate::layout::DISPLAY_TABLE_ROW_GROUP)?;
            self.inputs[at as usize].cell_col = g.above;
        }
        let mut starts = rustc_hash::FxHashMap::default();
        let mut at = 0;
        for &col in &grid.columns {
            let end = at + span_attr(self.node(col).get_attr("span"), 1, SPAN_MAX);
            starts.insert(col, (at, end));
            self.table_column(col, idx, at..end.min(n))?;
            at = end;
        }
        for (group, cols) in &grid.column_groups {
            if let (Some(&(first, _)), Some(&(_, end))) = (cols.first().and_then(|c| starts.get(c)), cols.last().and_then(|c| starts.get(c))) {
                self.table_column(*group, idx, first..end.min(n))?;
            }
        }
        for &cap in &grid.captions {
            let at = self.inputs.len() as i32;
            self.record_as(cap, idx, Role::Caption)?;
            use style::computed_values::caption_side::T as CaptionSide;
            let bottom = self.style(cap)?.get_inherited_table().caption_side == CaptionSide::Bottom;
            self.inputs[at as usize].caption_side = bottom as u8;
        }
        Ok(())
    }
    // Every collapsed border of a table (`ensureCollapseBorders`, CSS 2.1 §17.6.2): each edge of the grid is as wide as
    // the widest border meeting on it — the cells' either side, a row's, a group's, a column's, and at the rim the
    // table's own — unless one of them is `hidden`, which suppresses it; the two boxes sharing it own half each. Each
    // cell's halves go on the grid, and the table's own border — the widest outer half on each rim — comes back.
    fn collapse_borders(&self, grid: &mut TableGrid, table_style: &ComputedValues) -> Result<[f64; 4], &'static str> {
        const T: usize = 0;
        const R: usize = 1;
        const B: usize = 2;
        const L: usize = 3;
        let (n, rows) = (grid.col_count, grid.rows.len());
        // The columns run right to left in an rtl table: its physical left rim is the LAST column.
        let rtl = !table_style.writing_mode.is_bidi_ltr();
        // (…an anonymous table has no border of its own: its rim is its cells')
        let tb = if grid.table.is_some() { collapse_sides(table_style) } else { [0.0; 4] };
        // Each cell's own four sides, and which cell covers each slot of the grid (a span, every slot it covers).
        let mut raw: Vec<Vec<[f64; 4]>> = Vec::with_capacity(rows);
        let mut occ: Vec<Option<(usize, usize)>> = vec![None; rows * n];
        for (r, row) in grid.rows.iter().enumerate() {
            let mut own = Vec::with_capacity(row.cells.len());
            for (k, cell) in row.cells.iter().enumerate() {
                own.push(match &cell.el {
                    CellEl::El(c) => collapse_sides(&*self.style(*c)?),
                    CellEl::Anon(_) => [0.0; 4],
                });
                for dr in 0..cell.row_span.min(rows - r) {
                    for dc in 0..cell.col_span.min(n - cell.col) {
                        occ[(r + dr) * n + cell.col + dc] = Some((r, k));
                    }
                }
            }
            raw.push(own);
        }
        // The rows' borders, their groups' (the sides at the rim on every row, the top on the first, the bottom on the
        // last), and the columns'.
        let (mut row_b, mut grp_top, mut grp_bot, mut grp_side) = (vec![[0.0; 4]; rows], vec![0.0; rows], vec![0.0; rows], vec![[0.0; 2]; rows]);
        for (r, row) in grid.rows.iter().enumerate() {
            if let Some(el) = row.el {
                row_b[r] = collapse_sides(&*self.style(el)?);
            }
        }
        for g in &grid.groups {
            if g.first < 0 {
                continue;
            }
            let sides = collapse_sides(&*self.style(g.el)?);
            for r in g.first as usize..=g.last as usize {
                grp_side[r] = [sides[L], sides[R]];
            }
            grp_top[g.first as usize] = sides[T];
            grp_bot[g.last as usize] = sides[B];
        }
        let mut col_b = vec![[0.0f64; 4]; n];
        let mut col_start: FxHashMap<NodeId, usize> = FxHashMap::default();
        let mut at = 0usize;
        for &col in &grid.columns {
            col_start.insert(col, at);
            let span = span_attr(self.node(col).get_attr("span"), 1, SPAN_MAX);
            let cs = self.style(col)?;
            // (…a `<col span=N>` is N column boxes, each with the whole border; a childless `<colgroup span=N>` ONE,
            // whose sides land only at its rim)
            let group = matches!(self.laid_display(col, cs.get_box()).inside(), DisplayInside::TableColumnGroup);
            let sides = collapse_sides(&cs);
            for i in 0..span {
                if at + i >= n {
                    break;
                }
                let c = &mut col_b[at + i];
                if !group || i == if rtl { span - 1 } else { 0 } {
                    c[L] = combine(c[L], sides[L]);
                }
                if !group || i == if rtl { 0 } else { span - 1 } {
                    c[R] = combine(c[R], sides[R]);
                }
                c[T] = combine(c[T], sides[T]);
                c[B] = combine(c[B], sides[B]);
            }
            at += span;
        }
        for (cg, cols) in &grid.column_groups {
            let (Some(&first), Some(&last_col)) = (col_start.get(&cols[0]), cols.last()) else { continue };
            let last = col_start[&last_col] + span_attr(self.node(last_col).get_attr("span"), 1, SPAN_MAX) - 1;
            if last >= n {
                continue;
            }
            let sides = collapse_sides(&*self.style(*cg)?);
            let (l, r) = if rtl { (last, first) } else { (first, last) };
            col_b[l][L] = combine(col_b[l][L], sides[L]);
            col_b[r][R] = combine(col_b[r][R], sides[R]);
            for c in &mut col_b[first..=last] {
                c[T] = combine(c[T], sides[T]);
                c[B] = combine(c[B], sides[B]);
            }
        }
        let col = |c: usize, side: usize| col_b.get(c).map_or(0.0, |b| b[side]);
        let row_side = |r: usize, side: usize| row_b.get(r).map_or(0.0, |b| b[side]);
        let at_slot = |r: usize, c: usize, side: usize| occ[r * n + c].map_or(0.0, |(rr, k)| raw[rr][k][side]);
        // An INTERNAL edge, one segment per cell faced across it, each collapsed on its own; an OUTER edge, one segment
        // per track it spans. The widest surviving half is the box's.
        let widest = |segments: &mut dyn Iterator<Item = f64>| segments.map(half).fold(0.0, f64::max);
        let (mut out_t, mut out_r, mut out_b, mut out_l) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let mut halves: Vec<Vec<[f64; 4]>> = Vec::with_capacity(rows);
        for (r, row) in grid.rows.iter().enumerate() {
            let mut out = Vec::with_capacity(row.cells.len());
            for (k, cell) in row.cells.iter().enumerate() {
                let own = raw[r][k];
                let (c0, cs, rs) = (cell.col, cell.col_span, cell.row_span);
                let (c_last, r_last) = (c0 + cs - 1, r + rs - 1);
                let spanned_rows = r..(r + rs).min(rows);
                let spanned_cols = c0..(c0 + cs).min(n);
                let at_left = if rtl { c0 + cs >= n } else { c0 == 0 };
                let at_right = if rtl { c0 == 0 } else { c0 + cs >= n };
                let (at_top, at_bottom) = (r == 0, r + rs >= rows);
                // A vertical edge: the column beyond it is one past the span on that physical side.
                let vertical = |own: f64, facing: usize, beyond: usize, cols_extra: f64| {
                    let seed = combine(own, cols_extra);
                    widest(&mut spanned_rows.clone().map(|rr| combine(seed, at_slot(rr, beyond, facing))))
                };
                let bl = if at_left {
                    let seed = combine(combine(own[L], tb[L]), col(if rtl { n - 1 } else { 0 }, L));
                    widest(&mut spanned_rows.clone().map(|rr| combine(combine(seed, row_side(rr, L)), grp_side[rr][0])))
                } else if rtl {
                    vertical(own[L], R, c_last + 1, combine(col(c_last + 1, R), col(c_last, L)))
                } else {
                    vertical(own[L], R, c0 - 1, combine(col(c0 - 1, R), col(c0, L)))
                };
                let br = if at_right {
                    let seed = combine(combine(own[R], tb[R]), col(if rtl { 0 } else { n - 1 }, R));
                    widest(&mut spanned_rows.clone().map(|rr| combine(combine(seed, row_side(rr, R)), grp_side[rr][1])))
                } else if rtl {
                    vertical(own[R], L, c0 - 1, combine(col(c0, R), col(c0 - 1, L)))
                } else {
                    vertical(own[R], L, c0 + cs, combine(col(c_last, R), col(c0 + cs, L)))
                };
                let bt = if at_top {
                    let seed = combine(combine(combine(own[T], tb[T]), row_side(r, T)), grp_top[r]);
                    widest(&mut spanned_cols.clone().map(|c| combine(seed, col(c, T))))
                } else {
                    let seed = combine(own[T], combine(combine(row_side(r - 1, B), row_side(r, T)), combine(grp_bot[r - 1], grp_top[r])));
                    widest(&mut spanned_cols.clone().map(|c| combine(seed, at_slot(r - 1, c, B))))
                };
                let bb = if at_bottom {
                    let seed = combine(combine(combine(own[B], tb[B]), row_side(r_last, B)), grp_bot[r_last]);
                    widest(&mut spanned_cols.clone().map(|c| combine(seed, col(c, B))))
                } else {
                    let below = r + rs;
                    let seed = combine(own[B], combine(combine(row_side(r_last, B), row_side(below, T)), combine(grp_bot[r_last], grp_top[below])));
                    widest(&mut spanned_cols.clone().map(|c| combine(seed, at_slot(below, c, T))))
                };
                if at_left {
                    out_l = out_l.max(bl);
                }
                if at_right {
                    out_r = out_r.max(br);
                }
                if at_top {
                    out_t = out_t.max(bt);
                }
                if at_bottom {
                    out_b = out_b.max(bb);
                }
                out.push([bt, br, bb, bl]);
            }
            halves.push(out);
        }
        for (row, out) in grid.rows.iter_mut().zip(halves) {
            for (cell, h) in row.cells.iter_mut().zip(out) {
                cell.halves = Some(h);
            }
        }
        Ok([out_t, out_r, out_b, out_l])
    }
    // A row group's, a row's or a column's record: its element, its parent, its display, whether it scrolls.
    fn table_part(&mut self, el: NodeId, parent: i32, display: u8) -> Result<i32, &'static str> {
        let at = self.inputs.len() as i32;
        let style = self.style(el)?;
        let mut r = fresh_record();
        r.nid = el.to_f64();
        r.parent = parent;
        r.display = display;
        r.run_start = -1;
        r.wm = self.wm(el);
        r.scrolls_y = scrolls(style.get_box().overflow_y);
        r.breaks = breaks(&style);
        r.track_collapsed = style.get_inherited_box().visibility == style::computed_values::visibility::T::Collapse;
        // (…a relative row or row group moves with the cells that start in it, a column with nothing: CSS Position 3 §3.3)
        if display != crate::layout::DISPLAY_TABLE_COLUMN && style.get_box().clone_position() == Position::Relative {
            self.relative(el, false, &style, &mut r)?;
        }
        self.push_record(r);
        // (…indexed as any element's record: a transformed row or group is an out-of-flow descendant's containing block)
        self.rec_index.insert(el, at);
        Ok(at)
    }
    // A column's or a column group's record, over the table's `columns`.
    fn table_column(&mut self, el: NodeId, table: i32, columns: std::ops::Range<usize>) -> Step {
        if !columns.is_empty() {
            let at = self.table_part(el, table, crate::layout::DISPLAY_TABLE_COLUMN)?;
            let r = &mut self.inputs[at as usize];
            [r.cell_col, r.cell_colspan] = [columns.start, columns.len()];
        }
        Ok(())
    }
    // Whether a flex or grid container or a table's cell is among the containing blocks of `table`, or of an anonymous one in
    // `container`.
    fn in_sizing_container(&self, table: Option<NodeId>, container: NodeId) -> Result<bool, &'static str> {
        let around = |id: NodeId| -> Result<Option<NodeId>, &'static str> {
            match self.style(id)?.get_box().clone_position() {
                position @ (Position::Absolute | Position::Fixed) => self.containing_block(id, position == Position::Fixed),
                _ => Ok(self.layout_parent(id).filter(|&p| self.node(p).kind == NodeKind::Element)),
            }
        };
        let mut at = match table {
            Some(table) => around(table)?,
            None => Some(container),
        };
        while let Some(id) = at {
            if matches!(self.laid_display(id, self.style(id)?.get_box()).inside(), DisplayInside::Flex | DisplayInside::Grid | DisplayInside::TableCell) {
                return Ok(true);
            }
            at = around(id)?;
        }
        Ok(false)
    }
    // A row and its cells: whether a percentage of theirs sizes a column.
    fn table_row(&mut self, grid: &TableGrid, i: usize, parent: i32, table_style: &ComputedValues) -> Result<bool, &'static str> {
        let row = &grid.rows[i];
        let at = match row.el {
            Some(el) => {
                let at = self.table_part(el, parent, crate::layout::DISPLAY_TABLE_ROW)?;
                let style = self.style(el)?;
                let r = &mut self.inputs[at as usize];
                r.row_pct = size_lp(&style.get_position().height).and_then(plain_percentage).unwrap_or(f64::NAN);
                r.row_height = if r.row_pct.is_nan() {
                    size_lp(&style.get_position().height).filter(|lp| !lp.has_percentage()).map_or(Ok(f64::NAN), length)?
                } else {
                    f64::NAN
                };
                at
            }
            None => {
                let at = self.inputs.len() as i32;
                let mut r = fresh_record();
                r.nid = -1.0;
                r.parent = parent;
                r.display = crate::layout::DISPLAY_TABLE_ROW;
                r.run_start = -1;
                r.wm = self.inputs[parent as usize].wm;
                self.push_record(r);
                at
            }
        };
        let rank = match row.group {
            Some(g) => grid.groups[g].rank,
            None => 1,
        };
        self.inputs[at as usize].row_rank = rank;
        let mut percentages = false;
        for cell in &row.cells {
            let ci = self.inputs.len() as i32;
            let (valign, pct, pct_h_child) = match &cell.el {
                CellEl::El(c) => {
                    // (…a percentage of the row's the largest of its own and its cells': Chrome's and Firefox's `height: 20%`
                    // cell in a 300px table makes its row 60 of it. A spanning cell's is no one row's, and counts for none.)
                    let cs = self.style(*c)?;
                    let (across, down) = match crate::writing_modes::orthogonal(self.wm(*c), self.outer_wm(*c)) {
                        true => (&cs.get_position().height, &cs.get_position().width),
                        false => (&cs.get_position().width, &cs.get_position().height),
                    };
                    let share = |size| size_lp(size).and_then(plain_percentage).unwrap_or(f64::NAN);
                    if cell.row_span <= 1 {
                        let row = &mut self.inputs[at as usize];
                        row.row_pct = row.row_pct.max(share(down));
                    }
                    // (…a cell collapses by its OWN `border-collapse`, which it inherits but may declare apart)
                    use style::computed_values::border_collapse::T as BorderCollapse;
                    let halves = cell.halves.filter(|_| self.style(*c).is_ok_and(|cs| cs.get_inherited_table().border_collapse == BorderCollapse::Collapse));
                    if let Some(halves) = halves {
                        self.collapse.insert(*c, halves);
                    }
                    self.child_box(*c, at, table_style, Part::Cell(halves.map(|h| h.map(f64::to_bits))))?;
                    (cell_valign(&cs), share(across), self.pct_height_child(*c)?)
                }
                CellEl::Anon(run) => {
                    self.anonymous_cell(grid.container, at, table_style, run, cell.halves)?;
                    let mut any = false;
                    for &k in run {
                        any |= self.pct_height_in(k)?;
                    }
                    (0, f64::NAN, any)
                }
            };
            let r = &mut self.inputs[ci as usize];
            // (…a column is sized by its cells' lengths and percentages: a keyword is no more than `auto`, as in Chrome)
            r.width_kw = 0;
            r.cell_valign = valign;
            r.cell_pct = pct;
            r.height_is_floor = true;
            r.cell_pct_h_child = pct_h_child;
            r.cell_col = cell.col;
            r.cell_colspan = cell.col_span;
            r.cell_rowspan = cell.row_span;
            percentages |= pct > 0.0;
        }
        Ok(percentages)
    }
    // An ANONYMOUS cell around a run of a row's stray content (`anonTableCell`): no element, the TABLE's inherited
    // style, and the run as its children.
    // (…in a collapsing table it is a collapse cell with no borders of its own, holding the halves the grid gave it)
    fn anonymous_cell(&mut self, container: NodeId, parent: i32, style: &ComputedValues, run: &[NodeId], halves: Option<[f64; 4]>) -> Step {
        let at = self.inputs.len() as i32;
        let mut rec = Input { starts_bfc: true, ..self.anonymous_flow(container, parent, style) };
        if let Some(halves) = halves {
            [rec.bt, rec.br, rec.bb, rec.bl] = halves;
            (rec.decl_edges_x, rec.decl_edges_y) = (rec.bl + rec.br, rec.bt + rec.bb);
        }
        self.push_record(rec);
        self.block_contents(run, at, style)
    }
    // Does a cell hold a box whose height is a percentage — what makes a table lay it out twice:
    // down its in-flow boxes, past none with a definite height of its own, a table, or one laid out by no box in it (what a
    // control or a replaced element holds has no style either).
    fn pct_height_child(&self, cell: NodeId) -> Result<bool, &'static str> {
        for c in self.children(cell) {
            if self.pct_height_in(c)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn pct_height_in(&self, c: NodeId) -> Result<bool, &'static str> {
        if self.node(c).kind != NodeKind::Element {
            return Ok(false);
        }
        let cs = self.style(c)?;
        let b = cs.get_box();
        if self.laid_display(c, b).is_none() || matches!(b.clone_position(), Position::Absolute | Position::Fixed) {
            return Ok(false);
        }
        let pos = cs.get_position();
        let stretches = [size_kw(&pos.height), size_kw(&pos.min_height), max_size_kw(&pos.max_height)].contains(&STRETCH_KW);
        if stretches || [size_lp(&pos.height), size_lp(&pos.min_height), max_size_lp(&pos.max_height)].iter().flatten().any(|lp| lp.has_percentage()) {
            return Ok(true);
        }
        if size_lp(&pos.height).is_some() || matches!(self.laid_display(c, b).inside(), DisplayInside::Table) || replaced_or_control(self.arena, c, self.node(c)) {
            return Ok(false);
        }
        on_deep_stack(|| self.pct_height_child(c))
    }
    // A table's structure (`tableGrid` / `placeCells`).
    fn table_grid(&self, table: Option<NodeId>, container: NodeId, kids: &[NodeId]) -> Result<TableGrid, &'static str> {
        let mut grid = TableGrid { table, container, rows: Vec::new(), groups: Vec::new(), captions: Vec::new(), columns: Vec::new(), column_groups: Vec::new(), col_count: 0 };
        self.collect_table(kids, None, &mut grid)?;
        // Each row's content as cells: a run of anything but a cell is an anonymous one.
        for row in &mut grid.rows {
            let mut cells = Vec::new();
            let mut run: Vec<NodeId> = Vec::new();
            for &n in &row.nodes {
                let is_cell = self.node(n).kind == NodeKind::Element && matches!(self.laid_display(n, self.style(n)?.get_box()).inside(), DisplayInside::TableCell);
                if is_cell {
                    if !run.is_empty() {
                        cells.push(CellEl::Anon(std::mem::take(&mut run)));
                    }
                    cells.push(CellEl::El(n));
                } else {
                    run.push(n);
                }
            }
            if !run.is_empty() {
                cells.push(CellEl::Anon(run));
            }
            row.pending = cells;
        }
        // Render order: header groups, then bodies (and rows of no group), then footers.
        let ranks: Vec<u8> = grid.rows.iter().map(|r| r.group.map_or(1, |g| grid.groups[g].rank)).collect();
        let mut order: Vec<usize> = (0..grid.rows.len()).collect();
        order.sort_by_key(|&i| ranks[i]);
        for g in &mut grid.groups {
            g.above = ranks.iter().enumerate().filter(|&(i, &rank)| rank < g.rank || rank == g.rank && i < g.above).count();
        }
        let mut rows: Vec<GridRow> = Vec::with_capacity(grid.rows.len());
        let mut taken: Vec<Option<GridRow>> = std::mem::take(&mut grid.rows).into_iter().map(Some).collect();
        for i in order {
            rows.push(taken[i].take().unwrap());
        }
        grid.rows = rows;
        for (gi, g) in grid.groups.iter_mut().enumerate() {
            g.first = grid.rows.iter().position(|r| r.group == Some(gi)).map_or(-1, |p| p as i32);
            g.last = grid.rows.iter().rposition(|r| r.group == Some(gi)).map_or(-1, |p| p as i32);
        }
        let mut col_defs = 0usize;
        for &col in &grid.columns {
            col_defs += span_attr(self.node(col).get_attr("span"), 1, SPAN_MAX);
        }
        self.place_cells(&mut grid);
        // (…every slot a cell covers: the ones only spanning cells reach take no room of their own, which the layout
        // settles — layout.rs `merged_columns`)
        grid.col_count = grid.rows.iter().flat_map(|r| &r.cells).map(|c| c.col + c.col_span).fold(col_defs, usize::max);
        Ok(grid)
    }
    fn collect_table(&self, kids: &[NodeId], group: Option<usize>, grid: &mut TableGrid) -> Step {
        let mut anon: Option<usize> = None;
        for &c in kids {
            let n = self.node(c);
            match n.kind {
                NodeKind::Text => {
                    if js_trim_empty(&n.data) {
                        continue;
                    }
                    let at = *anon.get_or_insert_with(|| {
                        grid.rows.push(GridRow { el: None, group, nodes: Vec::new(), pending: Vec::new(), cells: Vec::new() });
                        grid.rows.len() - 1
                    });
                    grid.rows[at].nodes.push(c);
                }
                NodeKind::Element => {
                    let cs = self.style(c)?;
                    let b = cs.get_box();
                    let d = self.laid_display(c, b);
                    if d.is_none() {
                        continue;
                    }
                    // (…an out-of-flow box is stray content like any other, blockified as it is: the anonymous row and cell
                    // around it take the room of any empty ones, CSS Tables 3 §2.1, Chrome and Firefox)
                    match (d.outside(), d.inside()) {
                        (DisplayOutside::InternalTable, DisplayInside::TableRow) => {
                            anon = None;
                            let nodes = self.row_content(c)?;
                            grid.rows.push(GridRow { el: Some(c), group, nodes, pending: Vec::new(), cells: Vec::new() });
                        }
                        // (…a row GROUP, a caption or a column belongs to a table: inside a row group it is content
                        // like any other, which an anonymous row and cell take — and the cell an anonymous table
                        // around it, CSS 2.1 §17.2.1 (Chrome: a group nested in a group is a table in a cell))
                        (DisplayOutside::InternalTable, inside @ (DisplayInside::TableRowGroup | DisplayInside::TableHeaderGroup | DisplayInside::TableFooterGroup))
                            if group.is_none() =>
                        {
                            anon = None;
                            // (…one header and one footer: any other is a body where it stands, CSS 2 §17.2)
                            let rank = match inside {
                                DisplayInside::TableHeaderGroup => 0,
                                DisplayInside::TableFooterGroup => 2,
                                _ => 1,
                            };
                            let rank = if grid.groups.iter().any(|g| g.rank == rank) { 1 } else { rank };
                            grid.groups.push(GridGroup { el: c, first: -1, last: -1, above: grid.rows.len(), rank });
                            let gi = grid.groups.len() - 1;
                            let rows: Vec<NodeId> = self.children(c).collect();
                            self.collect_table(&rows, Some(gi), grid)?;
                        }
                        (DisplayOutside::TableCaption, _) if group.is_none() => {
                            anon = None;
                            grid.captions.push(c);
                        }
                        (DisplayOutside::InternalTable, DisplayInside::TableColumn) if group.is_none() => {
                            anon = None;
                            grid.columns.push(c);
                        }
                        (DisplayOutside::InternalTable, DisplayInside::TableColumnGroup) if group.is_none() => {
                            anon = None;
                            let cols: Vec<NodeId> = self
                                .children(c)
                                .filter(|&k| {
                                    self.node(k).kind == NodeKind::Element
                                        && self.style(k).is_ok_and(|ks| matches!(self.laid_display(k, ks.get_box()).inside(), DisplayInside::TableColumn))
                                })
                                .collect();
                            if cols.is_empty() {
                                grid.columns.push(c);
                            } else {
                                grid.columns.extend(cols.iter().copied());
                                grid.column_groups.push((c, cols));
                            }
                        }
                        _ => {
                            let at = *anon.get_or_insert_with(|| {
                                grid.rows.push(GridRow { el: None, group, nodes: Vec::new(), pending: Vec::new(), cells: Vec::new() });
                                grid.rows.len() - 1
                            });
                            grid.rows[at].nodes.push(c);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    // A row's content (`rowContent`): its non-blank text and its elements.
    fn row_content(&self, row: NodeId) -> Result<Vec<NodeId>, &'static str> {
        let mut out = Vec::new();
        for c in self.children(row) {
            let n = self.node(c);
            let holds = match n.kind {
                NodeKind::Text => !js_trim_empty(&n.data),
                NodeKind::Element => !self.laid_display(c, self.style(c)?.get_box()).is_none(),
                _ => false,
            };
            if holds {
                out.push(c);
            }
        }
        Ok(out)
    }
    // Each row's cells placed in the grid (`placeCells`): a column past those rows above still take, a `rowspan` capped
    // at its group's last row (`rowspan=0` fills it).
    fn place_cells(&self, grid: &mut TableGrid) {
        let mut taken: Vec<rustc_hash::FxHashSet<usize>> = vec![Default::default(); grid.rows.len()];
        let n_rows = grid.rows.len();
        for r in 0..n_rows {
            let pending = std::mem::take(&mut grid.rows[r].pending);
            let group_last = grid.rows[r].group.map(|g| grid.groups[g].last).filter(|&l| l >= 0);
            let last_row = group_last.map_or(n_rows as i32 - 1, |l| l);
            let mut cells = Vec::new();
            let mut c = 0usize;
            for cell in &pending {
                while taken[r].contains(&c) {
                    c += 1;
                }
                let spans = matches!(cell, CellEl::El(e) if matches!(self.node(*e).rendering_tag(), "td" | "th"));
                let attr = |name: &str| match cell {
                    CellEl::El(e) => self.node(*e).get_attr(name).map(str::to_owned),
                    CellEl::Anon(_) => None,
                };
                let col_span = if spans { span_attr(attr("colspan").as_deref(), 1, SPAN_MAX) } else { 1 };
                let room = ((last_row - r as i32 + 1).max(1)) as usize;
                let declared = if spans { span_attr(attr("rowspan").as_deref(), 0, ROWSPAN_MAX) } else { 1 };
                let row_span = if declared == 0 { room } else { declared.min(room) };
                cells.push(GridCell { el: cell.clone(), col: c, col_span, row_span, halves: None });
                for dr in 0..row_span {
                    if r + dr < n_rows {
                        for dc in 0..col_span {
                            taken[r + dr].insert(c + dc);
                        }
                    }
                }
                c += col_span;
            }
            grid.rows[r].pending = pending;
            grid.rows[r].cells = cells;
        }
    }

    // An ANONYMOUS flex or grid item: a block of no element, which takes the container's inherited style and every other
    // property's initial value — `auto` in both axes, so a grid's is aligned by its `justify-items` / `align-items`.
    fn anonymous_item(&mut self, container: NodeId, parent: i32, style: &ComputedValues, item: &FlexItem) -> Step {
        let at = self.inputs.len();
        match item {
            FlexItem::Text(run) => self.text_item(container, parent, style, run)?,
            FlexItem::SummaryLine => self.summary_line(container, parent, style)?,
            FlexItem::Element(_) => unreachable!("an element's record is its own"),
        }
        let rec = &mut self.inputs[at];
        rec.starts_bfc = true;
        if matches!(style.get_box().clone_display().inside(), DisplayInside::Grid) {
            rec.grid_self = anonymous_self(style);
        }
        Ok(())
    }
    // …the one around a run of the container's bare text, and of a legacy box's inline-level children: its record (nid −1), and
    // what is in it.
    fn text_item(&mut self, container: NodeId, parent: i32, style: &ComputedValues, run: &[NodeId]) -> Step {
        let at = self.inputs.len() as i32;
        self.push_record(Input { starts_bfc: true, ..self.anonymous_flow(container, parent, style) });
        self.block_contents(run, at, style)
    }

    // Where the streams stand, to take an attempt back to.
    fn mark(&self) -> Mark {
        Mark {
            inputs: self.inputs.len(),
            runs: self.runs.len(),
            grids: self.grids.len(),
            spliced: self.spliced.len(),
            entries: self.entries.len(),
            inlines: self.inlines.len(),
            maths: self.maths.len(),
            math_index: self.math_index.len(),
        }
    }
    // …every stream, the subtrees spliced back in it with theirs.
    fn rollback(&mut self, m: Mark) {
        self.inputs.truncate(m.inputs);
        self.extents.truncate(m.inputs);
        self.runs.truncate(m.runs);
        self.run_texts.truncate(m.runs);
        self.grids.truncate(m.grids);
        self.spliced.truncate(m.spliced);
        while self.paint.last().is_some_and(|p| p.run >= m.runs) {
            self.paint.pop();
        }
        self.entries.truncate(m.entries);
        self.entry_el.truncate(m.entries);
        self.inlines.truncate(m.inlines);
        self.inline_nids.truncate(m.inlines);
        let inlines = m.inlines;
        self.inline_of.retain(|_, at| at[0] < inlines);
        // (…an element tabled again past the mark is last tabled where it was before it)
        let nids = &self.inline_nids;
        for (el, at) in self.inline_of.iter_mut().filter(|(_, at)| at[1] >= inlines) {
            let el = el.to_f64();
            at[1] = (at[0]..inlines).rev().find(|&l| nids[l] == el).unwrap_or(at[0]);
        }
        let inputs = m.inputs as i32;
        self.inline_cbs.retain(|&(at, _)| at < inputs);
        self.rec_index.retain(|_, &mut at| (at as usize) < m.inputs);
        if self.math_index.len() != m.math_index {
            self.maths.truncate(m.maths);
            let maths = m.maths as u32;
            self.math_index.retain(|_, &mut at| at < maths);
        }
    }

    // Each out-of-flow box whose containing block is an inline box, named by that box's first and last entries in the
    // inline table — two where it is broken around a block-level box, its block from the first piece's start to the last
    // one's end — ones the pass tabled, or the box is declined (`containingBlockBox`): its containing block is no box
    // of this pass.
    fn resolve_inline_cbs(&mut self) -> Step {
        for &(at, cb) in &self.inline_cbs {
            let [first, last] = *self.inline_of.get(&cb).ok_or("containingBlockBox")?;
            let r = &mut self.inputs[at as usize];
            r.cb_rect[0] = first as f64;
            r.cb_rect[1] = last as f64;
        }
        Ok(())
    }

    // An OUT-OF-FLOW child of the container at record `parent`: its own record subtree, marked out of
    // flow and naming its CONTAINING BLOCK — a record of this pass by index, else the viewport's rectangle — with its
    // insets for the layout to resolve against that block's padding box. Its record index.
    fn out_of_flow(&mut self, id: NodeId, parent: i32) -> Result<i32, &'static str> {
        let style = self.style(id)?;
        // (…a view transition's tree by the snapshot containing block, the viewport, which no scroll moves)
        let fixed = style.get_box().clone_position() == Position::Fixed || self.arena.has_state(id, crate::dom::STATE_VIEW_TRANSITION);
        let cb = self.containing_block(id, fixed)?;
        let area_start = match cb {
            Some(cb) => self.grid_area(cb, &style)?,
            None => -1,
        };
        let at = self.inputs.len() as i32;
        self.record_as(id, parent, Role::OutOfFlow)?;
        let r = &mut self.inputs[at as usize];
        r.out_of_flow = if fixed { crate::layout::OOF_FIXED } else { 1 };
        r.block_level = !matches!(style.get_box().original_display.outside(), DisplayOutside::Inline);
        r.item_auto_height = false;
        r.area_start = area_start;
        r.flex_cross_align = 0;
        r.rel_x = 0.0;
        r.rel_y = 0.0;
        self.positioned(id, at, cb, &style)?;
        Ok(at)
    }

    // What places the absolutely positioned box `id`, of record `at` — the root's too — in its containing block, `cb`'s or the
    // viewport: which that is, its insets, and its own alignment between them.
    fn positioned(&mut self, id: NodeId, at: i32, cb: Option<NodeId>, style: &ComputedValues) -> Step {
        let mut insets = [(f64::NAN, 0.0, crate::layout::NO_MATH); 4];
        let pos = style.get_position();
        for (k, inset) in [&pos.top, &pos.right, &pos.bottom, &pos.left].into_iter().enumerate() {
            if let Some(lp) = inset_lp(inset)? {
                let s = spec(lp)?;
                insets[k] = (s.px, s.frac, self.math(s.prog.as_deref()));
            }
        }
        // (…all of it in the frame of the parent it is laid out in, as layout.rs `place_out_of_flow` places it)
        let frame = self.outer_wm(id);
        let principal_right = self.principal_flow(frame).starts[0] == Side::Right;
        let r = &mut self.inputs[at as usize];
        r.static_corner = match () {
            _ if id != self.root && !self.arena.in_top_layer(id) => 0,
            _ if principal_right => crate::layout::STATIC_CORNER_RIGHT,
            _ => crate::layout::STATIC_CORNER_LEFT,
        };
        match cb {
            Some(cb) => match self.rec_index.get(&cb) {
                Some(&at) => r.cb_index = at,
                // (…its entry once the lines holding it are committed: `resolve_inline_cbs`)
                None => {
                    r.cb_index = crate::layout::CB_INLINE;
                    self.inline_cbs.push((at, cb));
                }
            },
            None => {
                r.cb_index = crate::layout::CB_RECT;
                r.cb_rect = [0.0, 0.0, self.basis.w, self.basis.h];
            }
        }
        // (…a box anchors place: where they do, told as anchors.rs has it, which is told of it)
        self.arena.anchors.note(id, style);
        let place = self.arena.anchors.place(id);
        if let Some(place) = &place {
            r.place_start = self.grids.len() as i32;
            self.grids.extend(place.figures());
        }
        [r.inset_top, r.inset_right, r.inset_bottom, r.inset_left] = insets.map(|i| i.0);
        r.inset_frac = insets.map(|i| i.1);
        r.inset_math = insets.map(|i| i.2);
        // (…in the containing block's axes, where its own alignment is not `auto`, which is `normal` there: CSS Box Alignment 3
        // §6.1.1, §6.2.1 — `justify-self` along its lines, `align-self` across them, whichever way those run)
        // (…and `normal` fits a table to its content, §6.1.2 there)
        // (…the ROOT's the principal writing mode, the body's, which it uses — CSS Writing Modes 3 §8 — and not its own
        // computed one: Chrome and Firefox drop `left` for `right` in a relative root with an `rtl` body)
        let flow = match cb.filter(|&cb| cb != self.root).map(|cb| self.raw_style(cb)) {
            Some(Ok(cb)) => Flow::in_frame(&cb, frame),
            _ => self.principal_flow(frame),
        };
        let own_starts = Flow::in_frame(&*self.raw_style(id)?, frame).starts;
        let table = self.inputs[at as usize].display == crate::layout::DISPLAY_TABLE;
        let code = |axis: usize| {
            let flags = if (axis == 0) == flow.vertical { pos.align_self.0 } else { pos.justify_self.0 };
            let kw = match align_kw(flags) {
                Kw::Left if flow.line_left == Side::Bottom => Kw::Right,
                Kw::Right if flow.line_left == Side::Bottom => Kw::Left,
                kw => kw,
            };
            let far = |side| matches!(side, Side::Right | Side::Bottom);
            let reversed = far(flow.starts[axis]);
            let run_back = if reversed { crate::layout::GRID_REVERSED } else { 0 };
            // (…or `normal` as the `position-area` it is in has it)
            let toward = place.as_ref().and_then(|place| place.toward[if crate::writing_modes::is_vertical(frame) { 1 - axis } else { axis }]);
            if let Some(toward) = toward {
                return run_back | match toward {
                    Toward::Center | Toward::Anchor => crate::layout::GRID_CENTER,
                    Toward::Edge { side, alone } => {
                        let edge = if far(frame_side(frame, side)) { crate::layout::GRID_END } else { crate::layout::GRID_START };
                        if alone { edge | crate::layout::GRID_UNSAFE } else { edge }
                    }
                };
            }
            let own_size = if table && matches!(kw, Kw::Normal | Kw::Auto) { crate::layout::GRID_OWN_SIZE } else { 0 };
            let overflow = match () {
                _ if flags.contains(AlignFlags::SAFE) => crate::layout::GRID_SAFE,
                _ if flags.contains(AlignFlags::UNSAFE) || matches!(kw, Kw::Normal | Kw::Auto) => crate::layout::GRID_UNSAFE,
                _ => 0,
            };
            self_code(kw, false, reversed, far(own_starts[axis])) | overflow | own_size | run_back
        };
        self.inputs[at as usize].cb_block_axis_is_x = flow.vertical;
        self.inputs[at as usize].inset_self = [code(0), code(1)];
        Ok(())
    }

    // The element an out-of-flow box's insets measure against: the nearest positioned ancestor — a fixed one's only
    // where a transform, a filter or containment makes one its containing block — the root element too, which is a box
    // like any other there (CSS Position 3 §2.1; Bootstrap's sticky footer is `html { position: relative }` and a
    // `bottom: 0` footer, at the foot of the root's box in Chrome and Firefox, not the viewport's); None for the
    // viewport (or the initial containing block, which a page's scroll moves). One outside this pass's records is
    // declined. None of them for a box in the TOP LAYER, laid out as the root's sibling — the viewport for a fixed one,
    // the initial containing block for an absolute one (CSS Position 4 §3.1) — nor any of ITS ancestors for a box
    // inside one.
    fn containing_block(&self, id: NodeId, fixed: bool) -> Result<Option<NodeId>, &'static str> {
        if self.arena.in_top_layer(id) {
            return Ok(None);
        }
        let mut cur = self.parent_of(id);
        while let Some(p) = cur {
            let node = self.node(p);
            if node.kind != NodeKind::Element {
                break;
            }
            let ps = self.style(p)?;
            let pd = self.laid_display(p, ps.get_box());
            let inline = matches!(pd.outside(), DisplayOutside::Inline) && matches!(pd.inside(), DisplayInside::Flow);
            if !pd.is_none() && !pd.is_contents() && ((!fixed && ps.get_box().clone_position() != Position::Static) || contains_out_of_flow(&ps, self.arena, p, node)) {
                // (…an inline box is no record: the layout lays its fragments out, and names it by its inline table
                // entries, its first and last — a broken one's first piece's and last piece's, `resolve_inline_cbs`)
                return if inline || self.rec_index.contains_key(&p) { Ok(Some(p)) } else { Err("containingBlockBox") };
            }
            // (…and none past an element in the top layer, which none of its own ancestors contains either)
            if self.arena.in_top_layer(p) {
                break;
            }
            cur = self.parent_of(p);
        }
        Ok(None)
    }

    // A relative box's offset, or — where a percentage is in an inset — the pairs and programs the layout resolves
    // against the containing block: `left`, else `right` negated (both set, the containing block's direction drops one),
    // and `top` beside `bottom`, which the layout chooses between once it knows whether the height is definite. The
    // ROOT's resolve here: its containing block is the initial one, the walk's basis, and the layout lays it out in none.
    fn relative(&mut self, id: NodeId, root: bool, style: &ComputedValues, rec: &mut Input) -> Step {
        let pos = style.get_position();
        let [top, right, bottom, left] = [inset_lp(&pos.top)?, inset_lp(&pos.right)?, inset_lp(&pos.bottom)?, inset_lp(&pos.left)?];
        // (…the CONTAINING BLOCK's direction drops one of an over-constrained pair, §9.4.3)
        let rtl = self.flow_relative_rtl(id)?;
        let keep_right = right.is_some() && (left.is_none() || rtl);
        if root || ![top, right, bottom, left].iter().flatten().any(|lp| lp.has_percentage()) {
            let Basis { w, h } = self.basis.in_frame(self.outer_wm(id));
            let px = |lp: Option<&LengthPercentage>, basis: f64| match lp {
                None => Ok(0.0),
                Some(lp) if root => Ok(lp.resolve(Length::new(basis as f32)).px() as f64),
                Some(lp) => length(lp),
            };
            rec.rel_x = if keep_right { -px(right, w)? } else { px(left, w)? };
            rec.rel_y = if top.is_some() { px(top, h)? } else { -px(bottom, h)? };
            // (…which the record also carries in `rel_pct[5..6]`, as the base the pairs resolve onto)
            rec.rel_pct[5] = rec.rel_x;
            rec.rel_pct[6] = rec.rel_y;
            return Ok(());
        }
        let x = if keep_right { right } else { left };
        let xs = x.map(spec).transpose()?;
        rec.rel_x_px = xs.as_ref().map_or(0.0, |s| s.px);
        // (…a fraction that is no percentage at all rides as nothing: 0 across, NaN down, where it is what makes an
        // indefinite height's `top` fall back to `bottom`.)
        rec.rel_pct[0] = match (x, &xs) {
            (Some(lp), Some(s)) if lp.has_percentage() => s.frac,
            _ => 0.0,
        };
        rec.rel_x_neg = keep_right;
        let vertical = |lp: Option<&LengthPercentage>| -> Result<(f64, f64, Option<Vec<f64>>), &'static str> {
            Ok(match lp {
                None => (f64::NAN, f64::NAN, None),
                Some(lp) => {
                    let s = spec(lp)?;
                    (if lp.has_percentage() { s.frac } else { f64::NAN }, s.px, s.prog)
                }
            })
        };
        let (tf, tp, tprog) = vertical(top)?;
        let (bf, bp, bprog) = vertical(bottom)?;
        rec.rel_pct[1] = tf;
        rec.rel_pct[2] = tp;
        rec.rel_pct[3] = bf;
        rec.rel_pct[4] = bp;
        rec.rel_math = [self.math(xs.as_ref().and_then(|s| s.prog.as_deref())), self.math(tprog.as_deref()), self.math(bprog.as_deref())];
        Ok(())
    }

    // A block of inline content — text and inline boxes — laid out in lines.
    fn text_block(&mut self, kids: &[NodeId], idx: i32, style: &ComputedValues, ws_mode: u8) -> Step {
        let (indent, indent_bits) = indent(style)?;
        let indent_math = self.math(indent.prog.as_deref());
        let central = self.central_baseline(idx, style);
        let firsts = std::mem::take(&mut self.firsts);
        let first = first_styles(firsts.line.as_ref());
        let font = self.line_font(style, style, central, first.as_ref().map(|f| &*f.root))?;
        let align = line_align(style);
        let mut g = Gather { block: style, idx, runs: Vec::new(), makes_line: false, floats: Vec::new(), rel: None, isolated: false, pieces: Vec::new(), central, first, letter: None, hoisted: self.hoists.take_if(|of| *of == idx).map(|_| Vec::new()) };
        g.letter = self.find_letter(firsts.letter.as_ref(), kids, ws_mode, &g)?;
        match self.holds_ruby(idx, style) {
            Some(container) => {
                let around = ruby::Around { container, style, font: &font, ws_mode, wrap: wrap_mode(style), shift: [0.0; 2] };
                self.gather_ruby(kids, around, &mut g)?;
            }
            None => self.gather(kids, style, &font, ws_mode, wrap_mode(style), [0.0; 2], &mut g)?,
        }
        let in_ruby = g.hoisted.is_some();
        self.hoisted = g.hoisted.take().unwrap_or_default();
        // (…the indent and the alignment written before the gather: a block whose content makes no line keeps them
        // too.)
        let ignores_strut = self.ignores_strut(style);
        let rec = &mut self.inputs[idx as usize];
        rec.indent_px = indent.px;
        rec.indent_frac = indent.frac;
        rec.indent_math = indent_math;
        rec.indent_hanging = indent_bits & 256 != 0;
        rec.indent_each_line = indent_bits & 512 != 0;
        rec.text_align = align;
        rec.unicode_bidi = unicode_bidi(style);
        rec.ws_mode = ws_mode;
        rec.lines_kept = lines_kept(style);
        // (…not an anonymous item's or cell's: the property is its container's, and not inherited)
        rec.cuts_lines = rec.nid >= 0.0 && cuts_lines(style);
        // Only white space: an empty block — unless an inline box occupies a line, where a first-line
        // indent is taken, or the block keeps a line for nothing (`keeps_line`), or it is a ruby's base or annotation.
        if rec.keeps_line == KEEPS_NO_LINE && !in_ruby && !g.makes_line && !g.runs.iter().any(|r| matches!(r, Pending::Open { .. })) {
            rec.display = DISPLAY_BLOCK;
            return Ok(());
        }
        rec.display = DISPLAY_TEXT_BLOCK;
        rec.strut_lh = font.lh;
        rec.strut_asc = font.asc;
        rec.ignores_strut = ignores_strut;
        self.commit(idx, &font, g);
        Ok(())
    }

    // A block of lines' runs onto the streams, its inline boxes tabled in the order its runs open them, and onto its
    // record — with, for a first line a `::first-line` styles, how tall the block's strut is on it and its ascent, and what
    // each run is there (`Run::on_first_line`), in the grid stream.
    fn commit(&mut self, idx: i32, strut: &FontInfo, g: Gather) {
        let rec = &mut self.inputs[idx as usize];
        let first = g.first.is_some();
        if first {
            let there = strut.first.unwrap_or_else(|| strut.as_first());
            (rec.first_line, rec.grid_start) = (true, self.grids.len() as i32);
            self.grids.extend([there.lh, there.asc]);
            self.grids.extend(strut.content_as(&there));
            let mut texts = Vec::new();
            for r in &g.runs {
                let mut figures = [f64::NAN; crate::layout::FIRST_FIGURES];
                match r {
                    Pending::Text { font, shift, first, .. } => {
                        if let Some(first) = font.first_font(*shift) {
                            figures = first.figures(shift[1]);
                        }
                        if let Some(first) = first {
                            figures[crate::layout::FIRST_FIGURES - 1] = (crate::layout::FIRST_BOX + g.runs.len() * crate::layout::FIRST_FIGURES + texts.len()) as f64;
                            texts.extend(first.iter().map(|&u| f64::from(u)));
                        }
                    }
                    Pending::Open { first: Some(first), .. } => figures[..2].copy_from_slice(first),
                    Pending::Atomic { moved, .. } => figures[1] = *moved,
                    _ => {}
                }
                self.grids.extend(figures);
            }
            self.grids.extend(texts);
        }
        // (…a ruby's base's or annotation's marks not over the line it is on, but past what is over it: `layout::ruby`)
        let of_ruby = self.inputs.get(self.inputs[idx as usize].parent as usize).is_some_and(|n| n.display == crate::layout::DISPLAY_RUBY);
        self.ruby_marks = [0.0; 2];
        let rec = &mut self.inputs[idx as usize];
        // (…none for a line of no runs, `keeps_line`'s: a start is moved with the runs it is the start of)
        rec.run_start = if g.runs.is_empty() { -1 } else { self.runs.len() as i32 };
        rec.run_count = g.runs.len() as i32;
        let mut table = FxHashMap::default();
        for r in g.runs {
            let run = match r {
                Pending::Text { font, text, first: cased, wrap, ws, shift: [shift, moved], faces, owners, sources, isolated, justify } => {
                    // (…its glyphs drawn on their alphabetic baseline, below a central one its line aligns)
                    let drawn = |font: &FontInfo, shift: f64| (shift - font.alphabetic_drop(), [font.content_asc, font.content_h]);
                    self.run_texts.push(Some(text.into()));
                    // The run's place on its line: its ascent, `vertical-align` included, and its line-height below
                    // that — raised, where the line holds a character of another face, to the deepest that face needs.
                    let marks = if of_ruby { crate::emphasis::NO_ROOM } else { font.marks };
                    let [line_height, asc] = marks.line(font.lh, font.asc);
                    if of_ruby {
                        let tall = font.marks.beside(font.size);
                        self.ruby_marks = [self.ruby_marks[0].max(tall[0]), self.ruby_marks[1].max(tall[1])];
                    }
                    let run = Run {
                        kind: RUN_TEXT,
                        font: font.face,
                        size: font.size,
                        ls: font.ls,
                        ws: font.ws,
                        line_height,
                        asc: asc + shift,
                        other_faces: faces.then_some(shift),
                        metric: wrap as f64,
                        ws_mode: ws,
                        tab_px: font.tab_px,
                        tab_min: font.tab_min,
                        line_mode: 0,
                        lands: false,
                        plain: 0.0,
                        isolated,
                        block_level: false,
                        central: font.central,
                        marked: font.marks.beside(font.size).map(|tall| tall > 0.0),
                        justify,
                    };
                    let styled = font.first_font([shift, moved]).filter(|_| first);
                    let first = (styled.is_some() || cased.is_some()).then(|| {
                        let there = styled.unwrap_or_else(|| font.as_first());
                        let (shift, content) = drawn(&FontInfo { content_asc: there.content_asc, content_h: there.content_h, ..font }, moved);
                        FirstMark { run: run.on_first_line(&there.figures(moved)), shift, content, text: cased.map(Into::into) }.into()
                    });
                    let (shift, content) = drawn(&font, shift);
                    self.paint.push(PaintMark { run: self.runs.len(), shift, content, owners: owners.into(), sources: sources.into(), placeholder: false, first });
                    run
                }
                Pending::Open { plain, ws, entry, .. } => {
                    self.run_texts.push(None);
                    let at = self.inline(entry, &mut table);
                    edge_run(RUN_OPEN, at, plain, ws)
                }
                Pending::Close { plain, ws, entry, lands } => {
                    self.run_texts.push(None);
                    let at = *table.get(&entry).expect("a CLOSE follows its OPEN");
                    Run { lands, ..edge_run(RUN_CLOSE, at, plain, ws) }
                }
                Pending::Br { ws, clear, entry } => {
                    self.run_texts.push(None);
                    let at = self.inline(entry, &mut table);
                    Run { metric: clear as f64, ..edge_run(RUN_BR, at, 0.0, ws) }
                }
                Pending::Wbr { ws, entry } => {
                    self.run_texts.push(None);
                    let at = self.inline(entry, &mut table);
                    edge_run(RUN_WBR, at, 0.0, ws)
                }
                // (…moving with the relative inline boxes around it: its static position is a reading of their content)
                Pending::Oof { ws, rec, rel } => {
                    self.run_texts.push(None);
                    let rel = rel.unwrap_or_default();
                    let prog = |walk: &mut Self, m: &Option<Vec<f64>>| match m {
                        Some(m) => walk.math(Some(m)) as f64,
                        None => f64::NAN,
                    };
                    let (xm, ym) = (prog(self, &rel.xm), prog(self, &rel.ym));
                    Run {
                        size: rel.x,
                        ls: rel.y,
                        line_height: rel.yi,
                        metric: rel.xf,
                        asc: rel.yf,
                        tab_px: xm,
                        tab_min: ym,
                        block_level: self.inputs[rec as usize].block_level,
                        ..edge_run(RUN_OOF, rec as usize, 0.0, ws)
                    }
                }
                Pending::Float { ws, rec } => {
                    self.run_texts.push(None);
                    edge_run(RUN_FLOAT, rec as usize, 0.0, ws)
                }
                Pending::Atomic { ws, rec, shift, code, figure, line_mode, text, .. } => {
                    self.run_texts.push(text);
                    Run { asc: shift, line_height: code as f64, metric: figure, line_mode, central: g.central, ..edge_run(RUN_ATOMIC, rec as usize, 0.0, ws) }
                }
            };
            self.runs.push(run);
        }
    }

    // An inline box's entry in the pass's inline table, the first time a run names it.
    fn inline(&mut self, entry: usize, table: &mut FxHashMap<usize, usize>) -> usize {
        *table.entry(entry).or_insert_with(|| self.table_inline(entry))
    }
    // …tabled.
    fn table_inline(&mut self, entry: usize) -> usize {
        let el = self.entry_el[entry];
        self.inlines.push(self.entries[entry]);
        self.inline_nids.push(el.to_f64());
        let at = self.inlines.len() - 1;
        self.note_tabled(el, at);
        at
    }
    fn note_tabled(&mut self, el: NodeId, at: usize) {
        self.inline_of.entry(el).and_modify(|e| e[1] = at).or_insert([at, at]);
    }

    // The runs of `parent`'s children in the inline formatting context `g` builds: `owner` the
    // element whose font, `white-space` and wrap mode its text takes — the block, or the inline box it is in.
    fn gather(&mut self, kids: &[NodeId], owner: &ComputedValues, font: &FontInfo, ws_mode: u8, wrap: u8, shift: Raise, g: &mut Gather) -> Step {
        // (…how many of them an anonymous box took in with one before them)
        let mut taken = 0;
        for (at, &c) in kids.iter().enumerate() {
            if at < taken {
                continue;
            }
            let cn = self.node(c);
            match cn.kind {
                NodeKind::Text if g.letter.as_ref().is_some_and(|l| l.text == c) => {
                    let parts = self.place_letter(c, g)?;
                    self.gather(&parts, owner, font, ws_mode, wrap, shift, g)?;
                }
                NodeKind::Text => {
                    // (…a run spliced out of a box-less element still draws with THAT element's font, collapses by its
                    // `white-space` and wraps by its rules — the inherited properties it hands its content, and only
                    // those. Its `vertical-align` is none, so the shift stays the box's.)
                    let spliced = match self.parent_of(c).filter(|&p| self.boxless(p)) {
                        Some(p) => Some(self.style(p)?),
                        None => None,
                    };
                    let spliced_font = match &spliced {
                        Some(ps) => {
                            let first = self.parent_of(c).and_then(|p| self.first_style(p, g));
                            Some(self.line_font(ps, g.block, g.central, first.as_deref())?)
                        }
                        None => None,
                    };
                    let (owner, font, ws_mode, wrap) = match (&spliced, &spliced_font) {
                        (Some(ps), Some(pf)) => (&**ps, pf, ws_mode_of(ps)?, wrap_mode(ps)),
                        _ => (owner, font, ws_mode, wrap),
                    };
                    let wrap = self.parent_of(c).map_or(wrap, |p| in_language(wrap, self.arena, p));
                    let preserve = preserving(ws_mode);
                    let no_shy = owner.get_inherited_text().hyphens == Hyphens::None;
                    let owner_wraps = ws_mode != WS_NOWRAP && ws_mode != WS_PRE;
                    // (…a preserved CR / FF is text that is not there, and a soft hyphen under `hyphens: none` no
                    // opportunity at all)
                    use std::borrow::Cow;
                    let raw: &[u16] = &cn.data;
                    let stripped: Cow<[u16]> = if preserve && raw.iter().any(|&u| u == 0x0D || u == 0x0C) {
                        Cow::Owned(raw.iter().copied().filter(|&u| u != 0x0D && u != 0x0C).collect())
                    } else {
                        Cow::Borrowed(raw)
                    };
                    // (…but a node of NOTHING but soft hyphens keeps them: a zero-wide word that still makes its line — Chrome:
                    // `<div style="hyphens: none">&shy;</div>` is 22 tall — where one to break at is none of its business.
                    // A preserved node of nothing but CR / FF is nothing: what a text indent would make of it — 20 wide at
                    // max-content in Chrome under `text-indent: 20px` — goes unmeasured.)
                    let td: Cow<[u16]> = if no_shy && stripped.contains(&0xAD) && stripped.iter().any(|&u| u != 0xAD) {
                        Cow::Owned(stripped.iter().copied().filter(|&u| u != 0xAD).collect())
                    } else {
                        stripped.clone()
                    };
                    if td.is_empty() {
                        continue;
                    }
                    let there = self.first_owner(c, g).map(|first| first.get_inherited_text().text_transform);
                    // (…in the case its `text-transform` lays it out in — a word going on from the text before it, across
                    // an inline box's edge, not capitalized again; a line break or an atomic inline before it,
                    // an object in the line's text, ends one: `foo<span style="display:inline-block">x</span>bar` capitalized
                    // is "FooXBar", Chrome and Firefox)
                    // (…and what goes on after a `::first-letter`, floated or not, where that leaves it)
                    let part = self.generated.part(c);
                    let letter_ends = part.as_ref().and_then(|p| crate::casing::text_ends_in_word(&self.node(p.node).data[..p.start as usize]));
                    let starts_word = || {
                        !letter_ends.or_else(|| g.runs.iter().rev().find_map(|r| match r {
                            Pending::Text { text, .. } => crate::casing::text_ends_in_word(text),
                            Pending::Br { .. } | Pending::Atomic { .. } => Some(false),
                            _ => None,
                        })).unwrap_or(false)
                    };
                    let justify = text_justify(owner);
                    let transform = owner.get_inherited_text().text_transform;
                    let language = || self.parent_of(c).map_or(Language::Other, |p| Language::of(self.arena, p));
                    let flags = if stripped.len() < raw.len() { STRIPPED_CR_FF } else { 0 } | if td.len() < stripped.len() { STRIPPED_SHY } else { 0 };
                    // (…and in the first line's, where that is another: unit for unit beside its own)
                    let in_place = |transform| crate::casing::cased_in_place(&td, transform, language, starts_word());
                    let first = there.filter(|&there| there != transform).map(|there| in_place(there).unwrap_or_else(|| td.to_vec()));
                    let cased = match crate::casing::changes_case(transform) {
                        true if first.is_some() => in_place(transform).map(|text| Cased { text, from: None }),
                        true => crate::casing::cased(&td, transform, language, starts_word()),
                        false => None,
                    };
                    let (td, cased_from): (Cow<[u16]>, _) = match cased {
                        Some(cased) => (Cow::Owned(cased.text), cased.from),
                        None => (td, None),
                    };
                    if has_content(&td) || white_space_only_is_content(&td, ws_mode) {
                        g.makes_line = true;
                    }
                    // Adjacent text is one run where it is the same font, shift, wrap and mode, the mode soft-wraps, the
                    // join does not GLUE a word, and neither side of a `pre-line` join is white space alone.
                    // (…written in the element it is a child of in the flat tree: a box-less one's, where it was spliced
                    // through one, a generated box's for its text)
                    let written_in = self.parent_of(c).map_or(-1.0, |p| p.to_f64());
                    let faces = other_faces(font, &td, ws_mode);
                    // (…and what of the node's data the run holds: all of it, but what was taken out above)
                    let source = Source { flags, cased_from, ..part.unwrap_or(Source::whole(c, 0)) };
                    if let Some(Pending::Text { font: lf, text, first: lfirst, wrap: lw, ws: lws, shift: ls, faces: lfaces, owners, sources, isolated, justify: ljustify }) = g.runs.last_mut() {
                        let joinable = *lw == wrap
                            && *ljustify == justify
                            && *isolated == g.isolated
                            && *ls == shift
                            && *lws == ws_mode
                            && owner_wraps
                            && same_font(lf, font)
                            && (is_css_ws(*text.last().unwrap()) || is_css_ws(td[0]))
                            && !(ws_mode == WS_PRE_LINE && has_content(text) != has_content(&td));
                        if joinable {
                            *lfaces |= faces;
                            if owners.last().is_none_or(|&(_, o)| o != written_in) {
                                owners.push((text.len() as u32, written_in));
                            }
                            sources.push(Source { offset: text.len() as u32, ..source });
                            if lfirst.is_some() || first.is_some() {
                                lfirst.get_or_insert_with(|| text.clone()).extend_from_slice(first.as_deref().unwrap_or(&td));
                            }
                            text.extend_from_slice(&td);
                            continue;
                        }
                    }
                    let (owners, sources) = (vec![(0, written_in)], vec![source]);
                    g.runs.push(Pending::Text { font: *font, text: td.into_owned(), first, wrap, ws: ws_mode, shift, faces, owners, sources, isolated: g.isolated, justify });
                }
                NodeKind::Element => {
                    let cs = self.style(c)?;
                    let b = cs.get_box();
                    let d = self.laid_display(c, b);
                    if d.is_none() {
                        continue;
                    }
                    if matches!(b.clone_position(), Position::Absolute | Position::Fixed) {
                        let rec = self.out_of_flow(c, g.idx)?;
                        self.static_self(rec, c, AlignFlags::NORMAL, true)?;
                        self.before_first_line(c, g);
                        g.runs.push(Pending::Oof { ws: ws_mode, rec, rel: g.rel.clone() });
                        continue;
                    }
                    if b.clone_float() != Float::None {
                        if let Some(hoisted) = &mut g.hoisted {
                            hoisted.push(c);
                            continue;
                        }
                        let rec = self.inputs.len() as i32;
                        self.inline_level_box(c, g)?;
                        g.runs.push(Pending::Float { ws: ws_mode, rec });
                        g.floats.push(c);
                        continue;
                    }
                    if is_ruby_internal(b.clone_display().inside()) && self.ruby_inside(c, &cs).is_some() && !self.ruby_merged.contains(&c) {
                        taken = at + self.stray_ruby(&kids[at..])?;
                        let container = self.layout_parent(c).unwrap_or(c);
                        self.gather_ruby(&kids[at..taken], ruby::Around { container, style: owner, font, ws_mode, wrap, shift }, g)?;
                        continue;
                    }
                    if !self.breaks_line(c, d) && self.is_inline_table_part(c, d) {
                        let (parts, count) = self.inline_table(&kids[at..], ws_mode)?;
                        taken = at + count;
                        let rec = self.inputs.len() as i32;
                        self.anonymous_table(&parts, g.idx, owner)?;
                        self.add_chain_rel(rec, g.rel.as_ref());
                        g.runs.push(Pending::Atomic { ws: ws_mode, rec, shift: shift[0], moved: shift[1] - shift[0], code: 0, figure: 0.0, line_mode: 0, text: None });
                        g.makes_line = true;
                        continue;
                    }
                    self.inline_child(c, &cs, ws_mode, shift, g)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    // Out-of-flow box `c` a multi-column container holds by itself, about to join the runs of `g`: those that alone come before
    // it there are in no line, and aligned in none — as if between blocks, all but the last (Chrome, and Firefox, which aligns
    // no box).
    fn before_first_line(&mut self, c: NodeId, g: &Gather) {
        if !multicol(g.block) || !g.runs.iter().all(|r| match r {
            Pending::Oof { .. } | Pending::Float { .. } => true,
            Pending::Text { text, .. } => !has_content(text),
            _ => false,
        }) || self.layout_parent(c).is_none_or(|p| !self.raw_style(p).is_ok_and(|s| multicol(&s))) {
            return;
        }
        for run in &g.runs {
            if let Pending::Oof { rec, .. } = run {
                self.inputs[*rec as usize].grid_self = [crate::layout::GRID_STRETCH; 2];
            }
        }
    }

    // Where the `::first-letter` `of` is on the line of `kids`, the content `g` is to gather: in the first text on it that has
    // one, before anything else a line holds — an atomic inline, a line break — and past what is no part of it: a float, an
    // out-of-flow box, a marker, an inline box of nothing.
    fn find_letter(&self, of: Option<&FirstLetter>, kids: &[NodeId], ws_mode: u8, g: &Gather) -> Result<Option<Lettered>, &'static str> {
        let Some(of) = of else { return Ok(None) };
        let mut search = LetterSearch::default();
        self.letter_among(kids, ws_mode, g, &mut search)?;
        // (…punctuation in a text of its own the first letter by itself, where one follows it: Chrome)
        Ok(search.found.map(|letter| search.punctuation.unwrap_or(letter)).map(|(text, range)| Lettered { of: of.clone(), text, range }))
    }
    // …whether what is after `kids` may hold it still.
    fn letter_among(&self, kids: &[NodeId], ws_mode: u8, g: &Gather, search: &mut LetterSearch) -> Result<bool, &'static str> {
        use crate::first_letter::{first_letter, Letter, Written};
        for &c in kids {
            let node = self.node(c);
            if node.kind == NodeKind::Text {
                let mode = self.text_ws_mode(c, ws_mode)?;
                let written = Written { preserved: preserving(mode), breaks: preserving(mode) || mode == WS_PRE_LINE, dutch: self.is_dutch(c) };
                match first_letter(&node.data, written) {
                    Letter::Found(range) => {
                        search.found = Some((c, range));
                        return Ok(false);
                    }
                    Letter::Punctuation(range) => _ = search.punctuation.get_or_insert((c, range)),
                    Letter::Passed => {}
                    Letter::Ends => return Ok(false),
                }
                continue;
            }
            if node.kind != NodeKind::Element || matches!(self.generated.box_info(c), Some((_, MARKER, _))) {
                continue;
            }
            let cs = self.style(c)?;
            let b = cs.get_box();
            let d = self.laid_display(c, b);
            if d.is_none() || matches!(b.clone_position(), Position::Absolute | Position::Fixed) || b.clone_float() != Float::None {
                continue;
            }
            // (…in a ruby's bases too, and in none of its annotations: Chrome and Firefox)
            let ruby = self.ruby_inside(c, &cs);
            if matches!(ruby, Some(DisplayInside::RubyText | DisplayInside::RubyTextContainer)) {
                continue;
            }
            if !matches!(d.outside(), DisplayOutside::Inline)
                || !matches!(d.inside(), DisplayInside::Flow) && ruby != Some(DisplayInside::RubyBase)
                || matches!(node.rendering_tag(), "br" | "wbr")
                || node.ns == web_atoms::ns!(mathml)
                || replaced_or_control(self.arena, c, node)
            {
                return Ok(false);
            }
            let kids: Vec<NodeId> = match g.pieces.iter().find(|&&(el, _)| el == c) {
                Some((_, piece)) => piece.kids.clone(),
                None => self.children(c).collect(),
            };
            let mode = ws_mode_of(&cs)?;
            if !on_deep_stack(|| self.letter_among(&kids, mode, g, search))? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    // Whether the text `id` is in Dutch.
    fn is_dutch(&self, id: NodeId) -> bool {
        self.parent_of(id).is_some_and(|p| Language::of(self.arena, p) == Language::Dutch)
    }
    fn is_first_letter(&self, id: NodeId) -> bool {
        crate::geometry::is_first_letter(self.node(id))
    }
    // The text `c` that holds the `::first-letter` of the line `g` gathers, as the parts the line has of it: what is before the
    // letter, the pseudo-element's box — of what it inherits from the element that holds the text, on the first line — and what
    // is after it.
    fn place_letter(&self, c: NodeId, g: &mut Gather) -> Result<Vec<NodeId>, &'static str> {
        let Some(Lettered { of, range, .. }) = g.letter.take() else { return Ok(vec![c]) };
        let (Some(holder), Some(engine)) = (self.parent_of(c), self.engine) else { return Ok(vec![c]) };
        // (…on a page of no slot for it yet the text as it is, walked again: `Outcome::NeedsBoxes`)
        let Some(at) = self.generated.letter_box(holder) else { return Ok(vec![c]) };
        let around = match self.first_owner(c, g) {
            Some(first) => first,
            None => self.raw_style(holder)?,
        };
        // (…the engine's own where that is the block, as it mostly is)
        let own = self.raw_style(of.block).is_ok_and(|block| Arc::ptr_eq(&block, &around));
        let style = if own { of.pseudo.clone() } else { engine.inheriting(self.arena, of.block, &of.pseudo, &around, &around) };
        let (len, range) = (self.node(c).data.len() as u32, range.start as u32..range.end as u32);
        let letter = crate::dom::LetterBox { block: of.block, text: c, range: range.clone(), style };
        self.arena.first_letters.borrow_mut().insert(at, letter);
        let part = |parent: NodeId, range: std::ops::Range<u32>| (!range.is_empty()).then(|| self.generated.add_part(parent, c, range));
        let (before, text, after) = (part(holder, 0..range.start), part(at, range.clone()), part(holder, range.end..len));
        self.generated.state.borrow_mut().boxes.insert(at, (holder, FIRST_LETTER, text));
        Ok([before, Some(at), after].into_iter().flatten().collect())
    }

    // One element in the inline content: a `<br>`, a `<wbr>`, or an inline box around content of its own.
    fn inline_child(&mut self, c: NodeId, cs: &ComputedValues, ws_mode: u8, shift: Raise, g: &mut Gather) -> Step {
        let node = self.node(c);
        let tag = node.rendering_tag();
        // (…an `<svg>` in HTML is a replaced element here, the SVG inside it its own business; any other element is the
        // box its style makes it — `rendering_tag` — MathML's included: its `display: math` is no value the style engine
        // has, so a MathML element is the inline its style makes it, a `display=block` `<math>` a block (ua.css), as
        // MathML Core's math boxes are on the line or a line of their own)
        let d = self.laid_display(c, cs.get_box());
        let breaks = self.breaks_line(c, d);
        if !matches!(d.outside(), DisplayOutside::Inline) && !breaks {
            return Err("block-level-box-in-inline-content");
        }
        // An ATOMIC inline — an `inline-block` — is one box on the line: its own record subtree under the block of
        // lines, laid out and hung from its baseline by the layout; an inline-LEVEL `<br>` still breaks the
        // line whatever its inside display (`isLineBreak`).
        if (!matches!(d.inside(), DisplayInside::Flow) && tag != "br" && !breaks) || replaced_or_control(self.arena, c, node) {
            // (…`top` / `bottom` hang it from the LINE, with no ascent of its own; the others move its ascent: a SHIFT
            // by itself, an alignment against the parent's font by the figure the layout reads when the box is laid out)
            let parent = self.line_parent(c)?;
            let first_parent = self.first_parent(c, g);
            let va = self.vertical_align(cs, &parent)?;
            let line_mode = va.map_or(0, Va::line_mode);
            let code = match va {
                Some(Va { mode: VaMode::Middle, .. }) => 1,
                Some(Va { mode: VaMode::TextTop, .. }) => 2,
                Some(Va { mode: VaMode::TextBottom, .. }) => 3,
                Some(Va { mode: VaMode::BaselineMiddle, .. }) => 4,
                _ => 0,
            };
            let figure = self.parent_figure(&parent, va, g.central)?;
            let [shift, first_shift] = if line_mode != 0 { [0.0; 2] } else { shift.map(|of| of + va.map_or(0.0, |va| va.px)) };
            // (…how much further up it is on a first line, by the font its parent has there: its own style is what it is on
            // any, Chrome and Firefox)
            let moved = match &first_parent {
                Some(parent) if line_mode == 0 => {
                    let first_va = self.vertical_align(cs, parent)?;
                    let further = self.parent_figure(parent, first_va, g.central)? - figure;
                    let px = |va: Option<Va>| va.map_or(0.0, |va| va.px);
                    first_shift - shift + px(first_va) - px(va) + if code == 3 { -further } else { further }
                }
                _ => first_shift - shift,
            };
            let rec = self.inputs.len() as i32;
            self.inline_level_box(c, g)?;
            g.runs.push(Pending::Atomic { ws: ws_mode, rec, shift, moved, code, figure, line_mode, text: None });
            g.makes_line = true;
            return Ok(());
        }
        // (…its own `position: relative` offset joins the chain of the boxes it is in)
        let rel = self.chain_rel(c, cs, g.rel.as_ref())?;
        let parent = self.line_parent(c)?;
        let first = self.first_styles_of(c, g);
        let cf = self.line_font(cs, g.block, g.central, first.as_ref().map(|[own, _]| &**own))?;
        // …and its `vertical-align` moves the baseline of the text it owns.
        let va = self.vertical_align(cs, &parent)?;
        let raised = self.raise(va, &parent, [cf.lh, cf.asc], shift[0], g.central)?;
        let c_shift = match (&first, cf.first) {
            (Some([own, parent]), font) => {
                let (va, font) = (self.vertical_align(own, parent)?, font.map_or([cf.lh, cf.asc], |f| [f.lh, f.asc]));
                [raised, self.raise(va, parent, font, shift[1], g.central)?]
            }
            _ => [raised; 2],
        };
        let line_mode = va.map_or(0, Va::line_mode);
        // A `<br>` breaks the line, clearing the floats on the side it names; a `<wbr>` is a place it may. Each is an
        // inline box of its own with NO edges, whatever it declares.
        if tag == "br" || breaks || (tag == "wbr" && matches!(d.inside(), DisplayInside::Flow)) {
            // (…a `<wbr>`'s of no height: Chrome and Firefox)
            let font = if tag == "br" { cf } else { cf.of_no_height() };
            let entry = self.entry(c, cs, &Edges::default(), rel.as_ref(), line_mode, c_shift, &font)?;
            // (…none in a ruby, whose bases and annotations are one line each: CSS Ruby 1 §2.2)
            if tag == "br" && !cs.flags.contains(ComputedValueFlags::SHOULD_SUPPRESS_LINEBREAK) {
                let clear = self.clear_code(c, cs)?;
                g.runs.push(Pending::Br { ws: ws_mode, clear, entry });
            } else {
                g.runs.push(Pending::Wbr { ws: ws_mode, entry });
            }
            g.makes_line = true;
            return Ok(());
        }
        // (…an inline box holding a block-level box is broken around it, a piece of it in each run of lines its block
        // made: `mixed_block`, which hands the run the piece — the children it holds, and which of the box's edges)
        let piece = if self.holds_block_level(c)? {
            let at = g.pieces.iter().position(|&(el, _)| el == c).ok_or("block-level-box-in-inline-content")?;
            Some(g.pieces.swap_remove(at).1)
        } else {
            None
        };
        let c_ws = ws_mode_of(cs)?;
        let c_wrap = wrap_mode(cs);
        // Its edges, and the same with NO basis, which an intrinsic measure reads (`edgeInsets(c, null)`).
        let edges = match &piece {
            Some(p) if !clones(cs) => Edges::of(cs)?.slice(p.first, p.last, !cs.writing_mode.is_bidi_ltr()),
            _ => Edges::of(cs)?,
        };
        // (…a right-to-left box's opening edge its right one, as its lines have it: `InlineBox::oriented`)
        let (left, right) = (edges.plain_ml + edges.plain_left, edges.plain_right + edges.plain_mr);
        let (plain_open, plain_close) = if cs.writing_mode.is_bidi_ltr() { (left, right) } else { (right, left) };
        let varies = |k: usize| edges.math[k].is_some();
        let close_lands = edges.right != 0.0 || edges.mr != 0.0 || edges.f_right != 0.0 || edges.f_mr != 0.0 || varies(2) || varies(3);
        let edged = edges.ml + edges.left != 0.0
            || edges.f_ml + edges.f_left != 0.0
            || varies(0)
            || varies(1)
            || close_lands
            || plain_open != 0.0
            || plain_close != 0.0;
        let entry = self.entry(c, cs, &edges, rel.as_ref(), line_mode, c_shift, &cf)?;
        let opened = g.runs.len();
        g.runs.push(Pending::Open { plain: if edged { plain_open } else { 0.0 }, ws: c_ws, entry, first: cf.on_first_line(c_shift) });
        let outer = g.makes_line;
        g.makes_line = false;
        let kids: Vec<NodeId> = match piece {
            Some(p) => p.kids,
            None => self.children(c).collect(),
        };
        let outer_rel = std::mem::replace(&mut g.rel, rel);
        let outer_isolated = g.isolated;
        g.isolated |= isolates(cs);
        let around = ruby::Around { container: c, style: cs, font: &cf, ws_mode: c_ws, wrap: c_wrap, shift: c_shift };
        let gathered = on_deep_stack(|| match self.ruby_segment.take() {
            Some(segment) => self.units(segment, around, g),
            None if matches!(cs.get_box().clone_display().inside(), DisplayInside::Ruby) => self.gather_ruby(&kids, around, g),
            None => self.gather(&kids, cs, &cf, c_ws, c_wrap, c_shift, g),
        });
        g.rel = outer_rel;
        g.isolated = outer_isolated;
        gathered?;
        // Its strut is the layout box its own text takes — unless the line height calculation quirk gives it a
        // line-height of zero, in a quirks-mode or limited-quirks-mode document: no border or padding at either end of
        // the line, and no text but collapsed white space (Quirks §3.3). Text of its OWN, as Chrome and Firefox read
        // "contains": a box whose text is all in an inline inside it is such a box (both:
        // `<span style="font-size:40px"><b style="font-size:10px">x</b></span>` is a 10px font's line tall), and a
        // `<br>` it holds is text (both keep the 40px line it ends). Its text then grows the line by its own runs.
        let quirky = self.quirky_lines && edges.left == 0.0 && edges.f_left == 0.0 && edges.right == 0.0 && edges.f_right == 0.0 && !varies(1) && !varies(2);
        if !quirky || owns_text(&g.runs[opened + 1..]) {
            let strut = &mut self.entries[entry];
            strut.strut_asc = cf.asc + c_shift[0];
            strut.strut_lh = cf.lh;
            strut.quirky = quirky;
        }
        g.makes_line = outer || g.makes_line || edged;
        g.runs.push(Pending::Close {
            plain: if edged { plain_close } else { 0.0 },
            ws: c_ws,
            entry,
            lands: edged && close_lands,
        });
        Ok(())
    }

    // An inline box's entry: its edges — lengths, fractions and programs — its own font box and
    // ascent (to the middle of the box on a `central` line), `shift` by which its baseline is raised included, and the
    // relative offset its fragments take.
    #[allow(clippy::too_many_arguments)]
    fn entry(&mut self, c: NodeId, cs: &ComputedValues, e: &Edges, rel: Option<&Rel>, line_mode: u8, shift: Raise, font: &FontInfo) -> Result<usize, &'static str> {
        let own_h = font.content_h;
        let own_asc = shift[0] + if font.central { central_ascent(own_h) } else { font.content_asc };
        let math = std::array::from_fn(|k| self.math(e.math[k].as_deref()));
        let none = Rel::default();
        let rel = rel.unwrap_or(&none);
        let rel_math = [self.math(rel.xm.as_deref()), self.math(rel.ym.as_deref())];
        self.entry_el.push(c);
        self.entries.push(InlineBox {
            ml: e.ml,
            right: e.right,
            mr: e.mr,
            top: e.top,
            bottom: e.bottom,
            own_h,
            own_asc,
            own_first: font.content_on_first_line(shift),
            strut_asc: 0.0,
            strut_lh: 0.0,
            quirky: false,
            line_mode,
            rel_x: rel.x,
            rel_y: rel.y,
            bt: e.bt,
            br: e.br,
            bb: e.bb,
            bl: e.bl,
            f_ml: e.f_ml,
            f_left: e.f_left,
            f_right: e.f_right,
            f_mr: e.f_mr,
            f_top: e.f_top,
            f_bottom: e.f_bottom,
            left: e.left,
            math,
            rel_xf: rel.xf,
            rel_yf: rel.yf,
            rel_yi: rel.yi,
            rel_math,
            unicode_bidi: unicode_bidi(cs),
            rtl: !cs.writing_mode.is_bidi_ltr(),
            clone: clones(cs),
        });
        Ok(self.entries.len() - 1)
    }

    // `owner`'s font as a run takes it, its tab stops counted in `block`'s.
    fn font_info(&mut self, owner: &ComputedValues, block: &ComputedValues) -> Result<FontInfo, &'static str> {
        let face = self.face(owner)?;
        let f = owner.get_font();
        let size = font_size(owner);
        let ls = spacing(&owner.get_inherited_text().letter_spacing.0, owner);
        let ws = spacing(&owner.get_inherited_text().word_spacing, owner);
        let lh = line_height(owner, &face);
        let asc = crate::font::half_leading(lh, js_round(face.asc * size) + js_round(face.desc * size)) + js_round(face.asc * size);
        // The tab stops: the BLOCK's font counts the spaces and gives the half-space minimum, the owner's `tab-size`
        // says how many.
        let block_face = self.face(block)?;
        let bls = spacing(&block.get_inherited_text().letter_spacing.0, block);
        let bws = spacing(&block.get_inherited_text().word_spacing, block);
        let bare = block_face.space * font_size(block);
        let unit_space = bare + bls + bws;
        let tab = tab_stop(owner, unit_space, bls);
        let (content_asc, content_desc) = (js_round(face.asc * size), js_round(face.desc * size));
        Ok(FontInfo {
            face: face.handle,
            size,
            ls,
            ws,
            lh,
            lh_normal: matches!(f.line_height, style::values::generics::font::GenericLineHeight::Normal),
            asc,
            content_asc,
            content_h: content_asc + content_desc,
            tab_px: tab,
            tab_min: bare / 2.0,
            central: false,
            marks: crate::emphasis::room(owner, face.handle, size),
            first: None,
        })
    }
    // …and as a run on one of `block`'s lines takes it, of the style `first` on a first line a `::first-line` styles.
    fn line_font(&mut self, owner: &ComputedValues, block: &ComputedValues, central: bool, first: Option<&ComputedValues>) -> Result<FontInfo, &'static str> {
        let mut font = self.font_info(owner, block)?;
        if let Some(first) = first.filter(|first| !same_type(first, owner)) {
            font.first = Some(self.font_info(first, block)?.as_first());
        }
        if !std::ptr::eq(owner, block) {
            font.marks = font.marks.unbounded();
            font.first = font.first.map(|first| FirstFont { marks: first.marks.unbounded(), ..first });
        }
        Ok(font.centred(central))
    }
    // The style of the box `id` on the first line `g` gathers, `[its own, its parent's]`: none where no `::first-line`
    // styles one. (A `::marker` on it is no part of it, and has its own: Chrome and Firefox.)
    fn first_styles_of(&self, id: NodeId, g: &mut Gather) -> Option<[Arc<ComputedValues>; 2]> {
        // (…nor does a `::first-letter` on it have another, which inherits from it already: `place_letter`)
        if matches!(self.generated.box_info(id), Some((_, MARKER | FIRST_LETTER, ..))) {
            let own = self.raw_style(id).ok()?;
            g.first.as_mut()?.boxes.insert(id, own);
            return None;
        }
        Some([self.first_style(id, g)?, self.first_parent(id, g)?])
    }
    // …its parent's,
    fn first_parent(&self, id: NodeId, g: &Gather) -> Option<Arc<ComputedValues>> {
        let first = g.first.as_ref()?;
        Some(self.layout_parent(id).and_then(|p| first.boxes.get(&p)).unwrap_or(&first.root).clone())
    }
    // …that of the element the text `id` is in the flat tree,
    fn first_owner(&self, id: NodeId, g: &mut Gather) -> Option<Arc<ComputedValues>> {
        match self.parent_of(id).filter(|&p| self.boxless(p)) {
            Some(p) => self.first_style(p, g),
            None => self.first_parent(id, g),
        }
    }
    // …and its own, as it inherits from its parent's there: a box around it, whose gather asked for it already, one that makes
    // none (`display: contents`), or the block.
    fn first_style(&self, id: NodeId, g: &mut Gather) -> Option<Arc<ComputedValues>> {
        let (engine, first) = (self.engine?, g.first.as_mut()?);
        let mut around = vec![id];
        let mut parent = self.parent_of(id);
        while let Some(p) = parent.filter(|p| !first.boxes.contains_key(p) && self.boxless(*p)) {
            around.push(p);
            parent = self.parent_of(p);
        }
        let mut style = parent.and_then(|p| first.boxes.get(&p)).unwrap_or(&first.root).clone();
        for &at in around.iter().rev() {
            style = engine.inheriting(self.arena, self.generated.box_info(at).map_or(at, |(origin, ..)| origin), &*self.raw_style(at).ok()?, &style, &style);
            first.boxes.insert(at, style.clone());
        }
        Some(style)
    }

    // The face `style`'s font resolves to, as the JS side resolved it for its family and styling.
    fn face(&mut self, style: &ComputedValues) -> Result<Face, &'static str> {
        let font = style.get_font();
        let styling = styling_of(font);
        if let Some((.., face)) = self.last_faces.iter().find(|(family, of, _)| *of == styling && *family == font.font_family) {
            return Ok(face.setting(style));
        }
        match self.faces.with(|faces| faces.for_walk(face_key(font))) {
            Some(Some(face)) => {
                self.last_faces.truncate(LAST_FACES - 1);
                self.last_faces.insert(0, (font.font_family.clone(), styling, face));
                Ok(face.setting(style))
            }
            Some(None) => Err("run-font-not-system"),
            // (…one not asked yet is noted, and the walk goes on with a stand-in, so ONE walk names every face the pass
            // needs: `build` answers NeedsFaces rather than records built with it — or with its guess, `Faces::for_walk`)
            None => Ok(Face { handle: -1, asc: 0.0, desc: 0.0, gap: 0.0, space: 0.0, xh: 0.5, varies: false }),
        }
    }

    // A box's resolved `vertical-align`: None on the baseline, else its
    // mode and the SHIFT it declares: `sub` / `super` by the parent's font size, a length, a percentage of its own line
    // height (the shorthand's two longhands, `baseline-shift` and `alignment-baseline`, in the style engine).
    fn vertical_align(&mut self, style: &ComputedValues, parent: &ComputedValues) -> Result<Option<Va>, &'static str> {
        use style::values::generics::box_::{BaselineShiftKeyword, GenericBaselineShift as BaselineShift};
        use style::values::specified::box_::AlignmentBaseline;
        let b = style.get_box();
        let aligned = match b.alignment_baseline {
            AlignmentBaseline::Baseline => None,
            AlignmentBaseline::Middle => Some(VaMode::Middle),
            AlignmentBaseline::TextTop => Some(VaMode::TextTop),
            AlignmentBaseline::TextBottom => Some(VaMode::TextBottom),
            AlignmentBaseline::MozMiddleWithBaseline => Some(VaMode::BaselineMiddle),
            // (…`central` the middle of the box, its nearest the model has; the other baselines — alphabetic,
            // ideographic, mathematical — are the one baseline a face's metrics give here)
            AlignmentBaseline::Central => Some(VaMode::Middle),
            _ => None,
        };
        let shift = match &b.baseline_shift {
            BaselineShift::Length(lp) if lp.to_length().is_some_and(|l| l.px() == 0.0) || lp.to_percentage().is_some_and(|p| p.0 == 0.0) => None,
            BaselineShift::Length(lp) => {
                let s = spec(lp)?;
                let basis = if s.frac != 0.0 || s.prog.is_some() { self.font_info(style, style)?.lh } else { 0.0 };
                Some(Va { mode: VaMode::Shift, px: spec_at(&s, basis) })
            }
            BaselineShift::Keyword(k @ (BaselineShiftKeyword::Sub | BaselineShiftKeyword::Super)) => {
                let size = font_size(parent);
                let own = if matches!(k, BaselineShiftKeyword::Super) { size / 3.0 + 1.0 } else { -(size / 5.0 + 1.0) };
                Some(Va { mode: VaMode::Shift, px: own })
            }
            BaselineShift::Keyword(BaselineShiftKeyword::Top) => Some(Va { mode: VaMode::Top, px: 0.0 }),
            BaselineShift::Keyword(BaselineShiftKeyword::Bottom) => Some(Va { mode: VaMode::Bottom, px: 0.0 }),
            // (…`center` the middle of the line box, its nearest the model has)
            BaselineShift::Keyword(BaselineShiftKeyword::Center) => Some(Va { mode: VaMode::Middle, px: 0.0 }),
        };
        Ok(match (aligned, shift) {
            // (…an alignment AND a shift: the box aligned, then shifted from there — CSS Inline 3 applies
            // `baseline-shift` after `alignment-baseline` — and a line-relative shift wins outright)
            (Some(mode), Some(Va { mode: VaMode::Shift, px })) if px.is_finite() => Some(Va { mode, px }),
            (Some(_), Some(Va { mode, .. })) => Some(Va { mode, px: 0.0 }),
            (Some(mode), None) => Some(Va { mode, px: 0.0 }),
            (None, Some(Va { mode: VaMode::Shift, px })) if !px.is_finite() => None,
            (None, shift) => shift,
        })
    }
    // How far the baseline of an inline box aligned as `va`, its line's height and ascent `[lh, asc]`, is raised in a box
    // of style `parent` raised by `around`: by its own shift, or to where `middle`, `text-top` or `text-bottom` takes the
    // box its line height makes of it against the PARENT's font (CSS 2 §10.8.1) — but one hung from an edge of the line has
    // its own baseline.
    fn raise(&mut self, va: Option<Va>, parent: &ComputedValues, [lh, asc]: [f64; 2], around: f64, central: bool) -> Result<f64, &'static str> {
        let Some(Va { mode, px }) = va else { return Ok(around) };
        let figure = self.parent_figure(parent, va, central)?;
        let own = match mode {
            VaMode::Top | VaMode::Bottom => return Ok(0.0),
            VaMode::Middle | VaMode::BaselineMiddle => lh / 2.0 + figure - asc,
            VaMode::TextTop => figure - asc,
            VaMode::TextBottom => lh - figure - asc,
            VaMode::Shift => 0.0,
        };
        Ok(around + own + px)
    }
    // The one figure of the parent's font an alignment against it reads: half its x-height for
    // `middle`, its ascent for `text-top`, its descent for `text-bottom` — each off its alphabetic baseline, and so, on a
    // line that aligns the `central` one, moved by the distance between the two (CSS Inline 3 §4.1: the x-middle,
    // text-over and text-under baselines, whatever the dominant one) — but `middle` the central baseline itself under
    // `text-orientation: upright`, where "the alphabetic and x-height baselines are essentially meaningless".
    fn parent_figure(&mut self, parent: &ComputedValues, va: Option<Va>, central: bool) -> Result<f64, &'static str> {
        let Some(Va { mode: mode @ (VaMode::Middle | VaMode::TextTop | VaMode::TextBottom), .. }) = va else { return Ok(0.0) };
        let (face, size) = (self.face(parent)?, font_size(parent));
        let (asc, desc) = (js_round(face.asc * size), js_round(face.desc * size));
        let drop = if central { asc - central_ascent(asc + desc) } else { 0.0 };
        use style::computed_values::text_orientation::T as TextOrientation;
        Ok(match mode {
            VaMode::Middle if central && parent.get_inherited_box().text_orientation == TextOrientation::Upright => 0.0,
            VaMode::Middle => size * face.xh / 2.0 - drop,
            VaMode::TextTop => asc - drop,
            VaMode::TextBottom => desc + drop,
            _ => 0.0,
        })
    }
    // …and the style that font is of: the nearest box's around `id`.
    fn line_parent(&self, id: NodeId) -> Result<Arc<ComputedValues>, &'static str> {
        self.style(self.layout_parent(id).filter(|&p| self.node(p).kind == NodeKind::Element).unwrap_or(id))
    }

    // The chain of relative offsets an inline box's content moves with: the boxes' around it, and its own where it is
    // `position: relative`.
    fn chain_rel(&self, id: NodeId, style: &ComputedValues, base: Option<&Rel>) -> Result<Option<Rel>, &'static str> {
        match style.get_box().clone_position() {
            Position::Relative => {}
            position => {
                if position == Position::Sticky {
                    self.arena.sticky_inline_seen.set(true);
                }
                return Ok(base.cloned());
            }
        }
        Ok(match inline_rel_spec(style, self.flow_relative_rtl(id)?)? {
            None => base.cloned(),
            Some(own) => Some(base.cloned().unwrap_or_default().plus(&own)),
        })
    }
    // An ATOMIC or a FLOAT among the inline content `g` gathers: a child box of its block of lines (`child_box`) — but under
    // an inline box offset by `position: relative`, walked, the chain of offsets added to its record (`add_chain_rel`),
    // which one spliced back would hold already.
    fn inline_level_box(&mut self, c: NodeId, g: &Gather) -> Step {
        let Some(rel) = g.rel.as_ref() else { return self.child_box(c, g.idx, g.block, Part::Flow) };
        let rec = self.inputs.len() as i32;
        self.record(c, g.idx)?;
        self.add_chain_rel(rec, Some(rel));
        Ok(())
    }
    // …onto an ATOMIC's or a FLOAT's record, whose containing block is the same block: its lengths
    // into the base its own offset is added to and beside it, its fractions and programs beside them.
    fn add_chain_rel(&mut self, rec: i32, rel: Option<&Rel>) {
        let Some(rel) = rel else { return };
        let xm = rel.xm.as_ref().map(|p| self.chain_program(rec, 0, p));
        let ym = rel.ym.as_ref().map(|p| self.chain_program(rec, 1, p));
        let r = &mut self.inputs[rec as usize];
        r.rel_x += rel.x;
        r.rel_y += rel.y;
        r.rel_pct[5] = r.rel_x;
        r.rel_pct[6] = r.rel_y;
        r.chain_px[0] += rel.x;
        r.chain_px[1] += rel.y;
        r.chain_shift = r.chain_px;
        r.chain_rel[0] += rel.xf;
        r.chain_rel[1] += rel.yf;
        r.chain_rel[2] += rel.yi - rel.y;
        if let Some(m) = xm {
            r.chain_math[0] = m;
        }
        if let Some(m) = ym {
            r.chain_math[1] = m;
        }
    }
    // (…a record's chain program summed with one more share)
    fn chain_program(&mut self, rec: i32, axis: usize, share: &[f64]) -> u32 {
        let at = self.inputs[rec as usize].chain_math[axis];
        let prog = match program_at(&self.maths, at) {
            Some(existing) => [existing, share, &[MATH_SUM, 0.0, 0.0]].concat(),
            None => share.to_vec(),
        };
        self.math(Some(&prog))
    }

    // Does a non-replaced `display: inline` box hold a block-level box among its in-flow children — and so is BROKEN
    // around it (CSS 2.1 §9.2.1.1, `mixed_block`)?
    fn holds_block_level(&self, id: NodeId) -> Result<bool, &'static str> {
        if replaced_or_control(self.arena, id, self.node(id)) {
            return Ok(false);
        }
        if let Some(&holds) = self.holds_block.borrow().get(&id) {
            return Ok(holds);
        }
        let holds = self.lacks_summary(id) || on_deep_stack(|| self.holds_flow(&self.children(id).collect::<Vec<_>>()))?;
        self.holds_block.borrow_mut().insert(id, holds);
        Ok(holds)
    }
    // …a block-level box in flow (`isBlockLevelChild`): not an inline-level one, not a float, not out of flow — an
    // inline box that itself holds one among them.
    fn is_block_level_child(&self, id: NodeId) -> Result<bool, &'static str> {
        let style = self.style(id)?;
        let b = style.get_box();
        let d = self.laid_display(id, b);
        if d.is_none() || matches!(b.clone_position(), Position::Absolute | Position::Fixed) || b.clone_float() != Float::None || self.is_inline_table_part(id, d) {
            return Ok(false);
        }
        if matches!(d.outside(), DisplayOutside::Inline) {
            return Ok(matches!(d.inside(), DisplayInside::Flow) && self.holds_block_level(id)?);
        }
        Ok(true)
    }

    // The side a box floats to: 0 none, 1 left, 2 right — a flow-relative one by the direction of the
    // block it is in.
    fn float_code(&self, id: NodeId, style: &ComputedValues) -> Result<u8, &'static str> {
        Ok(match style.get_box().clone_float() {
            Float::None => 0,
            Float::Left => 1,
            Float::Right => 2,
            Float::InlineStart => if self.flow_relative_rtl(id)? { 2 } else { 1 },
            Float::InlineEnd => if self.flow_relative_rtl(id)? { 1 } else { 2 },
        })
    }
    // …and the side it clears: 0 none, 1 left, 2 right, 3 both.
    fn clear_code(&self, id: NodeId, style: &ComputedValues) -> Result<u8, &'static str> {
        Ok(match style.get_box().clone_clear() {
            Clear::None => 0,
            Clear::Left => 1,
            Clear::Right => 2,
            Clear::Both => 3,
            Clear::InlineStart => if self.flow_relative_rtl(id)? { 2 } else { 1 },
            Clear::InlineEnd => if self.flow_relative_rtl(id)? { 1 } else { 2 },
        })
    }
    // The direction a flow-relative float or clear is read in: its containing block's (CSS Logical 1 §2.3) — the nearest
    // ancestor's that is a box and not an inline one (`flowRelativeRtl`): a `display: contents` element's is none (Chrome
    // puts an `inline-start` float in an rtl `contents` element of an ltr block at the left); the ROOT's the one it uses,
    // the principal writing mode's (CSS Writing Modes 3 §8), as is the initial containing block's, the root's own.
    fn flow_relative_rtl(&self, id: NodeId) -> Result<bool, &'static str> {
        let mut cur = self.parent_of(id);
        while let Some(p) = cur {
            let node = self.node(p);
            if node.kind != NodeKind::Element {
                return Ok(principal_rtl(self.arena, self.root));
            }
            if p == self.root {
                return Ok(principal_rtl(self.arena, p));
            }
            let ps = self.style(p)?;
            let d = self.laid_display(p, ps.get_box());
            if !self.boxless(p) && !(matches!(d.outside(), DisplayOutside::Inline) && matches!(d.inside(), DisplayInside::Flow)) {
                return Ok(!ps.writing_mode.is_bidi_ltr());
            }
            cur = self.parent_of(p);
        }
        Ok(false)
    }

    // Is the box under LAYOUT CONTAINMENT, whose baseline is as if it had none (CSS Contain 2 §3.3)? Declared, or turned
    // on by a `content-visibility` other than `visible` (§4) — on any box but a non-replaced inline one and a table's
    // internal ones, its cells aside where it is declared (`content-visibility` applies where size containment can).
    fn takes_layout_containment(&self, id: NodeId, style: &ComputedValues) -> bool {
        use style::computed_values::content_visibility::T as ContentVisibility;
        use style::values::computed::Contain;
        let b = style.get_box();
        let declared = b.contain.contains(Contain::LAYOUT);
        if !declared && b.content_visibility == ContentVisibility::Visible {
            return false;
        }
        let d = self.laid_display(id, b);
        match d.inside() {
            DisplayInside::Table => true,
            DisplayInside::TableCell => declared,
            _ => crate::geometry::takes_size_containment(self.arena, id, &d)
        }
    }

    // Does the element establish a block formatting context? Asked of a block-level
    // `flow` / `flow-root` box, which is all this walk takes: in flow, floated or out of flow.
    fn establishes_bfc(&self, id: NodeId, style: &ComputedValues) -> bool {
        let node = self.node(id);
        let parent_is_element = self.parent_of(id).and_then(|p| self.get(p)).is_some_and(|p| p.kind == NodeKind::Element);
        if !parent_is_element {
            return true;
        }
        if OWN_CONTEXT_TAGS.contains(&node.rendering_tag()) && (node.rendering_tag() != "img" || replaced_or_control(self.arena, id, node)) {
            return true;
        }
        let b = style.get_box();
        // (…a block container of any `align-content` but `normal`: CSS Box Alignment 3 §5.1.1)
        if align_kw(style.get_position().align_content.primary()) != Kw::Normal {
            return true;
        }
        // (…every box but an ordinary block or inline one: a caption's flow is its own too — a ruby box by the inline
        // `walk_display` lays it out as)
        let d = self.laid_display(id, b);
        if !matches!(d.inside(), DisplayInside::Flow) || !matches!(d.outside(), DisplayOutside::Block | DisplayOutside::Inline) {
            return true;
        }
        if b.clone_float() != Float::None || matches!(b.clone_position(), Position::Absolute | Position::Fixed) {
            return true;
        }
        // (…a SCROLL CONTAINER: `clip` "does not cause the element to establish a new formatting context", CSS Overflow 3 §3.1)
        if self.clip_flags(id, style) & crate::layout::CLIP_SCROLLS != 0 {
            return true;
        }
        // (…a block container whose writing mode is not its parent box's: CSS Writing Modes 4 §3.1, "If the box is a block
        // container, then it establishes an independent block formatting context" — Chrome: a `vertical-lr` block beside
        // a float is laid out beside it, not under it)
        if self.arena.vertical_seen.get() && self.wm(id) != self.outer_wm(id) {
            return true;
        }
        if self.item_container(id).is_some() || self.rendered_legend(id) {
            return true;
        }
        use style::values::computed::{Contain, ContainerType};
        // (…a query container's an INDEPENDENT one too: CSS Conditional 5 §4.1)
        if b.contain.intersects(Contain::LAYOUT | Contain::PAINT) || b.container_type.intersects(ContainerType::SIZE | ContainerType::INLINE_SIZE) {
            return true;
        }
        // (…and a block whose `content-visibility` is not `visible`, which turns layout and paint containment on: CSS
        // Contain 2 §4 — Chrome: a `<p>`'s margin inside a `content-visibility: hidden` block stays inside it)
        use style::computed_values::content_visibility::T as ContentVisibility;
        if b.content_visibility != ContentVisibility::Visible && matches!(d.outside(), DisplayOutside::Block) {
            return true;
        }
        // (…and one that spans columns, in a multi-column container or not: CSS Multi-column 1 §6)
        multicol(style) || spans_columns(style)
    }

    // How the box clips its content (`Input::clip`): per axis, where its overflow is not `visible` once the viewport has
    // taken the root's, and the body's where the root has none of its own (CSS Overflow 3 §3.3) — and whether it is a
    // SCROLL CONTAINER, which is not the same question: `clip` clips and forbids all scrolling, script included, so it is
    // neither the scrollport a sticky box sticks within nor one a script can scroll — an `<svg>`'s `hidden`, a replaced
    // element's, is `clip` (CSS Overflow 4 §3.1: "the used values of all computed values other than visible is clip";
    // Chrome and Firefox scroll none). The axes are kept apart because
    // `clip` beside `visible` stays so, and a child hanging off the SIDE of an `overflow-y: clip` box is visible. PAINT
    // containment clips as `overflow: clip` does, in both axes (CSS Contain 2 §3.5).
    fn clip_flags(&self, id: NodeId, style: &ComputedValues) -> u8 {
        use crate::layout::{CLIP_SCROLLS, CLIP_X, CLIP_Y};
        let node = self.node(id);
        // (…`overflow` applies to no inline box — one broken around the block it holds among them)
        let d = self.laid_display(id, style.get_box());
        let svg = crate::svg_geometry::is_viewport(node);
        if !svg && matches!(d.outside(), DisplayOutside::Inline) && matches!(d.inside(), DisplayInside::Flow) {
            return 0;
        }
        let contained = contains_paint(style, &d);
        let visible = |s: &ComputedValues| s.get_box().overflow_x == Overflow::Visible && s.get_box().overflow_y == Overflow::Visible;
        let parent = self.parent_of(id).and_then(|p| self.get(p).map(|n| (p, n)));
        match parent {
            // (…but the root of an SVG image, clipped to its box, round its corners, whatever it says: Chrome and Firefox)
            Some((_, pn)) if pn.kind == NodeKind::Document => return if svg && self.arena.sprites.held.is_some() { CLIP_X | CLIP_Y } else { 0 },
            Some((p, pn)) if node.rendering_tag() == "body" && pn.is_html_named("html") && self.parent_of(p).and_then(|d| self.get(d)).is_some_and(|d| d.kind == NodeKind::Document) => {
                if self.style(p).is_ok_and(|ps| visible(&ps)) {
                    return if contained { CLIP_X | CLIP_Y } else { 0 };
                }
            }
            _ => {}
        }
        let [x, y] = used_overflow(node, style);
        let mut flags = 0;
        if x != Overflow::Visible || contained {
            flags |= CLIP_X;
        }
        if y != Overflow::Visible || contained {
            flags |= CLIP_Y;
        }
        if !svg && (scrolls(x) || scrolls(y)) {
            flags |= CLIP_SCROLLS;
        }
        flags
    }
}

// A fresh record, before the walk fills it in: every number 0 and every flag off, but the declared sizes, the
// flex basis, the insets, a row's height and the percentages to resolve absent (NaN), no comparison program
// anywhere, and no containing block in the pass.
pub(crate) fn fresh_record() -> Input {
    use crate::layout::NO_MATH;
    let nan = f64::NAN;
    Input {
        nid: 0.0,
        parent: 0,
        display: 0,
        border_box: false,
        width: 0.0,
        height: 0.0,
        min_w: 0.0,
        max_w: 0.0,
        min_h: 0.0,
        max_h: 0.0,
        mt: 0.0,
        mr: 0.0,
        mb: 0.0,
        ml: 0.0,
        pt: 0.0,
        pr: 0.0,
        pb: 0.0,
        pl: 0.0,
        bt: 0.0,
        br: 0.0,
        bb: 0.0,
        bl: 0.0,
        height_adjoins: false,
        minh_adjoins: false,
        bottom_adjoins: false,
        run_start: 0,
        run_count: 0,
        strut_lh: 0.0,
        strut_asc: 0.0,
        ignores_strut: false,
        float_kind: 0,
        shape: 0,
        clear: 0,
        starts_bfc: false,
        flex_justify: 0,
        flex_main_gap: 0.0,
        flex_cross_align: 0,
        flex_main_is_x: false,
        flex_wrap: false,
        flex_balanced: false,
        flex_line_count: 1,
        flex_cross_flip: false,
        flex_align_content: 0,
        flex_cross_gap: 0.0,
        flex_main_reverse: false,
        flex_cross_far: false,
        rel_x: 0.0,
        rel_y: 0.0,
        rel_pct: [nan, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        rel_x_px: 0.0,
        rel_x_neg: false,
        chain_rel: [0.0; 3],
        chain_px: [0.0; 2],
        chain_shift: [0.0; 2],
        chain_math: [NO_MATH; 2],
        rel_math: [NO_MATH; 3],
        flex_item_auto: 0,
        out_of_flow: 0,
        block_level: false,
        static_corner: 0,
        sp_x: 0.0,
        sp_y: 0.0,
        cell_col: 0,
        cell_colspan: 0,
        cell_rowspan: 0,
        caption_side: 0,
        rtl: 0,
        text_align: LineAlign::default(),
        unicode_bidi: crate::bidi::BIDI_NORMAL,
        keeps_line: KEEPS_NO_LINE,
        marker_line: NO_MARKER,
        contained: false,
        line_clamp: 0,
        ws_mode: 0,
        item_auto_height: false,
        grid_start: 0,
        first_line: false,
        decl_w: nan,
        decl_min_w: nan,
        decl_max_w: nan,
        decl_h: nan,
        decl_min_h: nan,
        decl_max_h: nan,
        flex_basis: nan,
        flex_grow: 0.0,
        decl_border_box: false,
        flex_shrink: 0.0,
        flex_basis_cb: 0.0,
        flex_basis_frac: nan,
        flex_basis_math: NO_MATH,
        pct_sizes: [nan; 6],
        stretch_sizes: [false; 6],
        pct_px: [0.0; 6],
        pct_math: [NO_MATH; 6],
        edge_frac: [0.0; 8],
        edge_px: [0.0; 8],
        edge_math: [NO_MATH; 8],
        basis_w: nan,
        inset_frac: [0.0; 4],
        inset_math: [NO_MATH; 4],
        flex_main_gap_frac: 0.0,
        flex_main_gap_math: NO_MATH,
        flex_cross_gap_math: NO_MATH,
        indent_math: NO_MATH,
        rows_math: [NO_MATH; 2],
        flex_cross_gap_frac: 0.0,
        flex_basis_kw: 0,
        scrolls_x: false,
        scrolls_y: false,
        clip: 0,
        is_button: false,
        block_align: 0,
        margin_trim: 0,
        self_sizes: false,
        orthogonal: false,
        wm: 0,
        subgrid_tracks: 0,
        central_lines: false,
        orth_room: f64::NAN,
        bounded_room: f64::NAN,
        decl_edges_x: 0.0,
        decl_edges_y: 0.0,
        decl_margin_x: 0.0,
        decl_margin_left: 0.0,
        height_from_outside: false,
        height_is_own: false,
        cell_pct: 0.0,
        height_is_floor: false,
        aspect: 0.0,
        aspect_content: false,
        contain_size: [nan; 2],
        stretch: [false; 2],
        grid_self: [0, 0],
        inset_self: [0, 0],
        grid_justify: 0,
        grid_align: 0,
        cell_valign: 0,
        cell_pct_h_child: false,
        anon_group: false,
        group_pct_h: nan,
        looked_past: crate::layout::PAST_NONE,
        past_h: nan,
        pct_h_decl: false,
        pct_offset_y: false,
        row_height: nan,
        row_pct: nan,
        row_rank: 0,
        track_collapsed: false,
        table_fixed: false,
        pct_columns: 0,
        flex_stretch: false,
        stretches_auto_cross: false,
        flex_dir_reverse: false,
        replaced: false,
        lays_out_children: false,
        ratio: false,
        ratio_only: false,
        form_control: false,
        compressible: [false; 2],
        control_baseline: 0,
        control_line_h: 0.0,
        control_line_asc: 0.0,
        text_overflows: false,
        beside: 0.0,
        cuts_lines: false,
        intrinsic_w: 0.0,
        intrinsic_h: 0.0,
        cb_index: -1,
        area_start: -1,
        place_start: -1,
        cb_block_axis_is_x: false,
        inset_top: nan,
        inset_right: nan,
        inset_bottom: nan,
        inset_left: nan,
        fits_content: 0,
        block_part: [-1, 0],
        column_count: 0,
        column_width: f32::NAN,
        breaks: 0,
        lines_kept: [2; 2],
        holds_block_parts: false,
        auto_margins: 0,
        legacy_align: 0,
        legend_align: 0,
        legend_spill: 0.0,
        indent_px: 0.0,
        indent_frac: 0.0,
        indent_hanging: false,
        indent_each_line: false,
        indent_spent: false,
        width_kw: 0,
        height_kw: 0,
        height_bound_kw: [0; 2],
        bound_kw: [0; 2],
        cb_rect: [0.0; 4],
    }
}

// A box's four margins then four paddings as length-percentages (None for an `auto` margin), and which margins are
// `auto` (`Input::auto_margins`: 1 left, 2 right, 4 top, 8 bottom).
pub(crate) fn edge_lps(style: &ComputedValues) -> Result<([Option<&LengthPercentage>; 8], u8), &'static str> {
    use style::values::generics::length::GenericMargin as Margin;
    let m = style.get_margin();
    let p = style.get_padding();
    let mut edges: [Option<&LengthPercentage>; 8] = [None; 8];
    let mut auto = 0u8;
    for (k, margin) in [&m.margin_top, &m.margin_right, &m.margin_bottom, &m.margin_left].into_iter().enumerate() {
        match margin {
            Margin::Auto => auto |= [4, 2, 8, 1][k],
            Margin::LengthPercentage(lp) => edges[k] = Some(lp),
            // (…of a box no layout has placed yet: anchors.rs)
            Margin::AnchorSizeFunction(_) | Margin::AnchorContainingCalcFunction(_) => {}
        }
    }
    for (k, padding) in [&p.padding_top, &p.padding_right, &p.padding_bottom, &p.padding_left].into_iter().enumerate() {
        edges[4 + k] = Some(&padding.0);
    }
    Ok((edges, auto))
}
// The USED border widths, top right bottom left: the computed one is a length whatever the style (css-backgrounds-3),
// and a `none` / `hidden` side draws none.
pub(crate) fn used_borders(style: &ComputedValues) -> [f64; 4] {
    let bd = style.get_border();
    let used = |w: &style::values::computed::BorderSideWidth, s: style::values::specified::BorderStyle| {
        if s.none_or_hidden() { 0.0 } else { w.0.to_f64_px() }
    };
    [
        used(&bd.border_top_width, bd.border_top_style),
        used(&bd.border_right_width, bd.border_right_style),
        used(&bd.border_bottom_width, bd.border_bottom_style),
        used(&bd.border_left_width, bd.border_left_style),
    ]
}
// A run that is an inline box's edge or a break: its entry, the edge with no basis, its mode.
fn edge_run(kind: u8, inline: usize, plain: f64, ws: u8) -> Run {
    Run {
        kind,
        font: inline as i32,
        size: 0.0,
        ls: plain,
        ws: 0.0,
        line_height: 0.0,
        asc: 0.0,
        other_faces: None,
        metric: 0.0,
        ws_mode: ws,
        tab_px: 0.0,
        tab_min: 0.0,
        line_mode: 0,
        lands: false,
        plain: if kind == RUN_OPEN || kind == RUN_CLOSE { plain } else { 0.0 },
        isolated: false,
        block_level: false,
        central: false,
        marked: [false; 2],
        justify: Justify::Auto,
    }
}
// Two runs' fonts one run can hold.
fn same_font(a: &FontInfo, b: &FontInfo) -> bool {
    a.face == b.face && a.size == b.size && a.ls == b.ls && a.ws == b.ws && a.lh == b.lh && a.lh_normal == b.lh_normal && a.tab_px == b.tab_px && a.tab_min == b.tab_min
        && a.central == b.central && a.marks == b.marks && a.first == b.first
}
// The used font size: the computed one, 16 where that is 0.
// (…0 for `font-size: 0`, whose text takes no room and makes no line taller — Chrome: `<div style="font-size:0">
// <span>hello</span></div>` is 0 tall, the span 0x0 — where the JS layout's `size || 16` read 16)
fn font_size(style: &ComputedValues) -> f64 {
    f32_exact(style.get_font().font_size.computed_size().px())
}

// Why a display this walk has not been taught declines, by what it lays out.
fn display_decline(d: style::values::specified::box_::Display) -> &'static str {
    match (d.outside(), d.inside()) {
        (_, DisplayInside::Flex) => "flex",
        (_, DisplayInside::Grid) => "grid",
        (_, DisplayInside::Table) => "table",
        (DisplayOutside::TableCaption, _) => "table caption",
        (DisplayOutside::InternalTable, _) => "table part",
        (DisplayOutside::Inline, _) => "atomic inline",
        _ => "display",
    }
}

// An inline box's own relative offset as the chain carries it: None where it moves nothing.
// Where no inset has a percentage, it is its lengths; else each side's share — its pair (a fraction of `None` where
// there is no percentage in it: `top` then falls back to `bottom` nowhere) or its program — `left`, else `right`
// negated by the containing block's direction (`rtl`), `top`, else `bottom` negated, with `yi` what an indefinite height
// leaves.
fn inline_rel_spec(style: &ComputedValues, rtl: bool) -> Result<Option<Rel>, &'static str> {
    let pos = style.get_position();
    let [top, right, bottom, left] = [inset_lp(&pos.top)?, inset_lp(&pos.right)?, inset_lp(&pos.bottom)?, inset_lp(&pos.left)?];
    let keep_right = right.is_some() && (left.is_none() || rtl);
    if ![top, right, bottom, left].iter().flatten().any(|lp| lp.has_percentage()) {
        let px = |lp: Option<&LengthPercentage>| lp.map_or(Ok(0.0), length);
        let x = if keep_right { -px(right)? } else { px(left)? };
        let y = if top.is_some() { px(top)? } else { -px(bottom)? };
        return Ok((x != 0.0 || y != 0.0).then(|| Rel { x, y, yi: y, ..Rel::default() }));
    }
    // A side's share, as `(px, frac, prog)`: a line, or a comparison's whole program.
    let side = |lp: &LengthPercentage| -> Result<(f64, Option<f64>, Option<Vec<f64>>), &'static str> {
        let s = spec(lp)?;
        Ok(match s.prog {
            Some(prog) => (0.0, Some(0.0), Some(prog)),
            None => (s.px, lp.has_percentage().then_some(s.frac), None),
        })
    };
    let share = |a: (f64, Option<f64>, Option<Vec<f64>>), neg: bool| {
        let k = if neg { -1.0 } else { 1.0 };
        let prog = a.2.map(|mut p| {
            if neg {
                p.extend([MATH_NEG, 0.0, 0.0]);
            }
            p
        });
        (k * a.0, k * a.1.unwrap_or(0.0), prog)
    };
    let x = if keep_right { share(side(right.unwrap())?, true) } else if let Some(l) = left { share(side(l)?, false) } else { (0.0, 0.0, None) };
    let (top_s, bottom_s) = (top.map(side).transpose()?, bottom.map(side).transpose()?);
    // (…what an INDEFINITE height leaves: a length `top`, else — a percentage `top` being `auto` there — a length
    // `bottom`)
    let yi = match (&top_s, &bottom_s) {
        (Some((px, None, _)), _) => *px,
        (_, Some((px, None, _))) => -px,
        _ => 0.0,
    };
    let y = match (top_s, bottom_s) {
        (Some(t), _) => share(t, false),
        (None, Some(b)) => share(b, true),
        (None, None) => (0.0, 0.0, None),
    };
    Ok(Some(Rel { x: x.0, xf: x.1, y: y.0, yf: y.1, yi, xm: x.2, ym: y.2 }))
}

// An inset's length-percentage, None for `auto` — and for an anchor function, of a box no layout has placed yet (anchors.rs).
pub(crate) fn inset_lp(v: &style::values::computed::position::Inset) -> Result<Option<&LengthPercentage>, &'static str> {
    use style::values::generics::position::GenericInset as Inset;
    match v {
        Inset::LengthPercentage(lp) => Ok(Some(lp)),
        Inset::Auto | Inset::AnchorFunction(_) | Inset::AnchorSizeFunction(_) | Inset::AnchorContainingCalcFunction(_) => Ok(None),
    }
}
// Does the box contain its out-of-flow descendants, fixed ones included (`containsOutOfFlow`): a filter, a transform
// on a box it applies to, layout or paint containment, `content-visibility` other than visible, or a `will-change` that
// promises one.
// (…a filter on any box but the ROOT, declared or promised: "unless the element it applies to is document root element in
// the current browsing context", Filter Effects 1 §5 and 2 §2 for `backdrop-filter` — Chrome places a fixed child of a
// filtered `<html>` against the viewport; Firefox, against the root, departs from the text, but not for a `will-change:
// filter` one. A transform or containment has no such exception, and both engines contain there.)
// (…and an `<svg>`'s `<foreignObject>`, whatever it declares: Chrome and Firefox)
pub(crate) fn contains_out_of_flow(style: &ComputedValues, arena: &RealmArena, id: NodeId, node: &crate::dom::NodeData) -> bool {
    use style::values::computed::Contain;
    use style::values::specified::box_::WillChangeBits;
    if crate::svg_geometry::is_foreign_object(node) {
        return true;
    }
    let root = node.parent.and_then(|p| arena.get(p)).is_some_and(|p| p.kind == crate::dom::NodeKind::Document);
    let effects = style.get_effects();
    let b = style.get_box();
    // (…`FIXPOS_CB_NON_SVG` is the filters' promise alone, stylo's `change_bits_for_longhand`)
    if !root && (!effects.filter.0.is_empty() || !effects.backdrop_filter.0.is_empty() || b.will_change.bits.contains(WillChangeBits::FIXPOS_CB_NON_SVG)) {
        return true;
    }
    let d = b.walk_display(node.rendering_tag());
    // (…a block-holding inline among the inline boxes they do not apply to: it is one, broken around the block)
    let transformable = !(matches!(d.outside(), DisplayOutside::Inline) && matches!(d.inside(), DisplayInside::Flow) && !replaced_or_control(arena, id, node))
        && !matches!(d.inside(), DisplayInside::TableColumn | DisplayInside::TableColumnGroup)
        && !is_ruby_internal(b.clone_display().inside());
    // (…the rest only of a box they apply to: not a non-replaced inline, not a table column, not a ruby's base or annotation —
    // `isTransformable`)
    if !transformable {
        return false;
    }
    if crate::geometry::has_transform(b) || !matches!(b.perspective, style::values::generics::box_::GenericPerspective::None) {
        return true;
    }
    // (…one a grouping property makes flat all the same: css-transforms-2 §6.1)
    if b.transform_style == style::computed_values::transform_style::T::Preserve3d {
        return true;
    }
    if b.contain.intersects(Contain::LAYOUT | Contain::PAINT) {
        return true;
    }
    use style::computed_values::content_visibility::T as ContentVisibility;
    if b.content_visibility != ContentVisibility::Visible {
        return true;
    }
    b.will_change.bits.intersects(WillChangeBits::TRANSFORM | WillChangeBits::PERSPECTIVE | WillChangeBits::CONTAIN)
}

// The content size SIZE CONTAINMENT gives box `id`, of `style`, that takes it, `[width, height]`: the size it remembers
// where it skips its contents, else its `contain-intrinsic-size`, `empty` where it names none, NaN in an axis its contents
// size (`Input::contain_size`) — in both under `contain: size`, `container-type: size` and where it skips its contents, in its
// inline one under `inline-size` (CSS Contain 2 §3.2, 3 §3.2, CSS Conditional 5 §4.1, CSS Sizing 4 §5.2).
pub(crate) fn contained_size(arena: &RealmArena, id: NodeId, style: &ComputedValues, empty: [f64; 2]) -> [f64; 2] {
    use style::values::computed::{Contain, ContainerType};
    use style::values::generics::box_::ContainIntrinsicSize as Cis;
    let b = style.get_box();
    let both = b.contain.contains(Contain::SIZE) || b.container_type.intersects(ContainerType::SIZE) || crate::content_visibility::skips(arena, id, style);
    let inline = both || b.contain.contains(Contain::INLINE_SIZE) || b.container_type.intersects(ContainerType::INLINE_SIZE);
    if !inline {
        return [f64::NAN; 2];
    }
    let [width, height] = crate::content_visibility::size_skipped(arena, id, style);
    let px = |remembered: Option<f64>, c: &style::values::computed::ContainIntrinsicSize, empty: f64| remembered.unwrap_or(match c {
        Cis::Length(l) | Cis::AutoLength(l) => f64::from(l.px()),
        Cis::None | Cis::AutoNone => empty,
    });
    // (…inline-size containment its frame's width's)
    let p = style.get_position();
    [px(width, &p.contain_intrinsic_width, empty[0]), if both { px(height, &p.contain_intrinsic_height, empty[1]) } else { f64::NAN }]
}

// The PREFERRED ASPECT RATIO a box's `aspect-ratio` gives it (CSS Sizing 4 §4.1), width over height, and whether it is
// `auto && <ratio>` (a replaced element's natural ratio wins over it) — None for `auto`, and for a degenerate ratio, a
// 0 or an infinite term, which behaves as `auto`.
pub(crate) fn preferred_ratio(style: &ComputedValues) -> Option<(f64, bool)> {
    use style::values::generics::position::PreferredRatio;
    let ar = &style.get_position().aspect_ratio;
    let PreferredRatio::Ratio(r) = &ar.ratio else { return None };
    let (w, h) = (f32_exact(r.0.0), f32_exact(r.1.0));
    (w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()).then(|| (w / h, ar.auto))
}

// A size's length-percentage, None for `auto` / `none` / a keyword — and for an anchor function, as an inset's.
pub(crate) fn size_lp(v: &style::values::computed::Size) -> Option<&LengthPercentage> {
    use style::values::generics::length::GenericSize as Size;
    match v {
        Size::LengthPercentage(lp) => Some(&lp.0),
        _ => None,
    }
}
fn max_size_lp(v: &style::values::computed::MaxSize) -> Option<&LengthPercentage> {
    use style::values::generics::length::GenericMaxSize as MaxSize;
    match v {
        MaxSize::LengthPercentage(lp) => Some(&lp.0),
        _ => None,
    }
}

// A COMPARISON program (evaluated by `layout::math_at`): postfix triples `[op, a, b]` —
// `MATH_LINE` pushes `a + b × basis`, `MATH_MIN` / `MATH_MAX` / `MATH_SUM` fold the top two, `MATH_NEG` negates the top
// and `MATH_SCALE` multiplies it by `a`. A piece with no comparison inside is ONE line, its `px + frac × basis`.

// A value the record carries for the layout to resolve at the basis it has: `px + frac × basis`, or its program (whose
// pair is then its figure at no basis).
struct Spec {
    px: f64,
    frac: f64,
    prog: Option<Vec<f64>>,
}

type CalcNode = style::values::computed::length_percentage::CalcNode;

// `lp` as a Spec: its pair where it is affine in its basis — a length, a percentage, a `calc()` of them — and its
// program where a comparison bends it.
fn spec(lp: &LengthPercentage) -> Result<Spec, &'static str> {
    use style::values::computed::length_percentage::Unpacked;
    match lp.unpack() {
        Unpacked::Length(l) => Ok(Spec { px: f32_exact(l.px()), frac: 0.0, prog: None }),
        Unpacked::Percentage(p) => Ok(Spec { px: 0.0, frac: f32_exact(p.0), prog: None }),
        Unpacked::Calc(calc) => match linear(calc.node()) {
            Some((px, frac)) => Ok(Spec { px, frac, prog: None }),
            None => {
                let prog = program(calc.node())?;
                Ok(Spec { px: math_at(&prog, 0.0), frac: 0.0, prog: Some(prog) })
            }
        },
    }
}
// …what it is at a basis.
fn at(lp: &LengthPercentage, basis: f64) -> Result<f64, &'static str> {
    let s = spec(lp)?;
    Ok(spec_at(&s, basis))
}
fn spec_at(s: &Spec, basis: f64) -> f64 {
    match &s.prog {
        Some(prog) => math_at(prog, basis),
        None if s.frac == 0.0 => s.px,
        None => s.px + s.frac * basis,
    }
}
// A calc tree with no comparison in it, as its `px + frac × basis`.
fn linear(node: &CalcNode) -> Option<(f64, f64)> {
    use style::values::computed::length_percentage::ComputedLeaf as Leaf;
    use style::values::generics::calc::GenericCalcNode as Node;
    match node {
        Node::Leaf(Leaf::Length(l)) => Some((f32_exact(l.px()), 0.0)),
        Node::Leaf(Leaf::Percentage(p)) => Some((0.0, f32_exact(p.0))),
        Node::Negate(n) => linear(n).map(|(px, frac)| (-px, -frac)),
        Node::Sum(terms) => terms.iter().try_fold((0.0, 0.0), |(px, frac), t| linear(t).map(|(p, f)| (px + p, frac + f))),
        Node::Product(factors) => {
            let (scale, operand) = product(factors)?;
            linear(operand).map(|(px, frac)| (px * scale, frac * scale))
        }
        _ => None,
    }
}
// A product's NUMBERS, multiplied (a division is an inverted one), and its one operand that is not a number.
fn product(factors: &[CalcNode]) -> Option<(f64, &CalcNode)> {
    use style::values::computed::length_percentage::ComputedLeaf as Leaf;
    use style::values::generics::calc::GenericCalcNode as Node;
    let mut scale = 1.0f64;
    let mut operand = None;
    for f in factors {
        match f {
            Node::Leaf(Leaf::Number(n)) => scale *= f32_exact(*n),
            Node::Invert(inner) => match &**inner {
                Node::Leaf(Leaf::Number(n)) => scale /= f32_exact(*n),
                _ => return None,
            },
            _ if operand.is_none() => operand = Some(f),
            _ => return None,
        }
    }
    scale.is_finite().then_some(())?;
    operand.map(|o| (scale, o))
}
// A calc tree as its program.
fn program(node: &CalcNode) -> Result<Vec<f64>, &'static str> {
    let mut prog = Vec::new();
    emit(node, &mut prog)?;
    Ok(prog)
}
fn emit(node: &CalcNode, prog: &mut Vec<f64>) -> Step {
    use style::values::generics::calc::{GenericCalcNode as Node, MinMaxOp};
    if let Some((px, frac)) = linear(node) {
        prog.extend([MATH_LINE, px, frac]);
        return Ok(());
    }
    let fold = |prog: &mut Vec<f64>, op: f64| prog.extend([op, 0.0, 0.0]);
    match node {
        Node::MinMax(args, op) => {
            let op = if matches!(op, MinMaxOp::Min) { MATH_MIN } else { MATH_MAX };
            for (i, a) in args.iter().enumerate() {
                emit(a, prog)?;
                if i > 0 {
                    fold(prog, op);
                }
            }
            if args.is_empty() {
                return Err("math function");
            }
        }
        // (…CSS's own `max(lo, min(v, hi))`: where the bounds cross, the minimum wins)
        Node::Clamp { min, center, max } => {
            emit(min, prog)?;
            emit(center, prog)?;
            emit(max, prog)?;
            fold(prog, MATH_MIN);
            fold(prog, MATH_MAX);
        }
        Node::Sum(terms) => {
            for (i, t) in terms.iter().enumerate() {
                emit(t, prog)?;
                if i > 0 {
                    fold(prog, MATH_SUM);
                }
            }
        }
        Node::Negate(n) => {
            emit(n, prog)?;
            prog.extend([MATH_NEG, 0.0, 0.0]);
        }
        Node::Product(factors) => match product(factors) {
            Some((scale, operand)) => {
                emit(operand, prog)?;
                if scale != 1.0 {
                    prog.extend([MATH_SCALE, scale, 0.0]);
                }
            }
            // (…a product of two operands that are not numbers — a percentage over a percentage is one — multiplies)
            None => {
                for (i, f) in factors.iter().enumerate() {
                    emit(f, prog)?;
                    if i > 0 {
                        fold(prog, crate::layout::MATH_MUL);
                    }
                }
            }
        },
        Node::Invert(n) => {
            emit(n, prog)?;
            prog.extend([crate::layout::MATH_INV, 0.0, 0.0]);
        }
        Node::Abs(n) => {
            emit(n, prog)?;
            prog.extend([crate::layout::MATH_ABS, 0.0, 0.0]);
        }
        Node::Sign(n) => {
            emit(n, prog)?;
            prog.extend([crate::layout::MATH_SIGN, 0.0, 0.0]);
        }
        Node::Round { strategy, value, step } => {
            use style::values::generics::calc::RoundingStrategy as Strategy;
            emit(value, prog)?;
            emit(step, prog)?;
            fold(prog, match strategy {
                Strategy::Nearest => crate::layout::MATH_ROUND_NEAREST,
                Strategy::Up => crate::layout::MATH_ROUND_UP,
                Strategy::Down => crate::layout::MATH_ROUND_DOWN,
                Strategy::ToZero => crate::layout::MATH_ROUND_TO_ZERO,
            });
        }
        Node::ModRem { dividend, divisor, op } => {
            use style::values::generics::calc::ModRemOp;
            emit(dividend, prog)?;
            emit(divisor, prog)?;
            fold(prog, if matches!(op, ModRemOp::Mod) { crate::layout::MATH_MOD } else { crate::layout::MATH_REM });
        }
        Node::Hypot(args) => {
            for (i, a) in args.iter().enumerate() {
                emit(a, prog)?;
                if i > 0 {
                    fold(prog, crate::layout::MATH_HYPOT);
                }
            }
            if args.is_empty() {
                return Err("math function");
            }
            // (…one argument is its absolute value)
            if args.len() == 1 {
                prog.extend([crate::layout::MATH_ABS, 0.0, 0.0]);
            }
        }
        Node::Pow(base, exponent) => {
            emit(base, prog)?;
            emit(exponent, prog)?;
            fold(prog, crate::layout::MATH_POW);
        }
        Node::Sqrt(n) => {
            emit(n, prog)?;
            prog.extend([crate::layout::MATH_SQRT, 0.0, 0.0]);
        }
        // (…a bare number among them: an operand of the plain value it is)
        Node::Leaf(style::values::computed::length_percentage::ComputedLeaf::Number(n)) => {
            prog.extend([MATH_LINE, f32_exact(*n), 0.0]);
        }
        _ => return Err("math function"),
    }
    Ok(())
}
// A program at a basis — the layout's own evaluation (`layout::math_at`), which is what it will come to there.
fn math_at(prog: &[f64], basis: f64) -> f64 {
    let mut table = Vec::with_capacity(prog.len() + 1);
    table.push((prog.len() / 3) as f64);
    table.extend_from_slice(prog);
    crate::layout::math_at(&table, 0, basis)
}

// The bases a box's edges are probed at, to hold the form the record carries them in to what they are (`EdgeParts`).
const EDGE_PROBE: f64 = 1_048_576.0;
const EDGE_CHECKS: [f64; 4] = [217.0, 1531.0, 4099.0, 30011.0];

// A box's four margins and four paddings as the record carries them: each one's length part, its fraction of the
// containing block's width, and its program where a comparison bends it.
struct EdgeParts {
    px: [f64; 8],
    frac: [f64; 8],
    prog: [Option<Vec<f64>>; 8],
}

impl EdgeParts {
    // Each edge at `basis` — an `auto` margin 0, a padding floored at 0 (`edgeInsets`).
    fn values(edges: &[Option<&LengthPercentage>; 8], basis: f64) -> Result<[f64; 8], &'static str> {
        let mut out = [0.0; 8];
        for (k, lp) in edges.iter().enumerate() {
            if let Some(lp) = lp {
                let v = at(lp, basis)?;
                out[k] = if k >= 4 { v.max(0.0) } else { v };
            }
        }
        Ok(out)
    }
    // …all resolved at one basis, no fraction left.
    fn at(edges: &[Option<&LengthPercentage>; 8], basis: f64) -> Result<EdgeParts, &'static str> {
        Ok(EdgeParts { px: Self::values(edges, basis)?, frac: [0.0; 8], prog: Default::default() })
    }
    // …as `px + frac × basis` each, where every one is on its line: read at 0 and at the far probe, and checked at the
    // bases between where a math function could bend one — None where one does.
    fn linear(edges: &[Option<&LengthPercentage>; 8]) -> Result<Option<EdgeParts>, &'static str> {
        use style::values::computed::length_percentage::Unpacked;
        let px = Self::values(edges, 0.0)?;
        let far = Self::values(edges, EDGE_PROBE)?;
        let frac: [f64; 8] = std::array::from_fn(|k| (far[k] - px[k]) / EDGE_PROBE);
        if edges.iter().flatten().any(|lp| matches!(lp.unpack(), Unpacked::Calc(_))) {
            for basis in EDGE_CHECKS {
                let got = Self::values(edges, basis)?;
                if (0..8).any(|k| (got[k] - (px[k] + frac[k] * basis)).abs() > 1e-3) {
                    return Ok(None);
                }
            }
        }
        Ok(Some(EdgeParts { px, frac, prog: Default::default() }))
    }
    // …and where one is not: each edge's own Spec, a padding that varies as a program floored at 0.
    fn clamped(edges: &[Option<&LengthPercentage>; 8]) -> Result<EdgeParts, &'static str> {
        let mut parts = EdgeParts { px: [0.0; 8], frac: [0.0; 8], prog: Default::default() };
        for (k, lp) in edges.iter().enumerate() {
            let Some(lp) = lp else { continue };
            let s = spec(lp)?;
            if k < 4 {
                parts.px[k] = s.px;
                parts.frac[k] = s.frac;
                parts.prog[k] = s.prog;
                continue;
            }
            let prog = if s.prog.is_none() && s.frac == 0.0 {
                None
            } else {
                let mut prog = s.prog.unwrap_or_else(|| vec![MATH_LINE, s.px, s.frac]);
                prog.extend([MATH_LINE, 0.0, 0.0, MATH_MAX, 0.0, 0.0]);
                Some(prog)
            };
            parts.px[k] = match &prog {
                Some(prog) => math_at(prog, 0.0),
                None => s.px.max(0.0),
            };
            parts.prog[k] = prog;
        }
        // (…held to what the edges ARE at the probes: a shape neither form reproduces is one the record cannot carry,
        // which this walk declines.)
        for basis in std::iter::once(EDGE_PROBE).chain(EDGE_CHECKS) {
            let want = Self::values(edges, basis)?;
            for k in 0..8 {
                let got = match &parts.prog[k] {
                    Some(prog) => math_at(prog, basis),
                    None => parts.px[k] + parts.frac[k] * basis,
                };
                if !((want[k] - got).abs() <= 1e-3) {
                    return Err("percentage-basis");
                }
            }
        }
        Ok(parts)
    }
}

// A style value as the page wrote it: the style engine keeps lengths, percentages and numbers as f32, where the page
// wrote a decimal — `40%` widened from its f32 is 0.4000000059604645, not 0.4, and a table row came out 40.00000059
// against Chrome's 40. The f32's SHORTEST decimal (the fewest significant digits that read back as it) is the value
// written wherever the page wrote one an f32 can hold, so that is what the record takes. Found by rounding, not by
// formatting: this runs for every length of every record, and a format and a parse per value cost a relayout of
// fractional lengths 8-17%. (A value DERIVED from one — an `em`, a `calc()` — is only the f32 the engine computed:
// exact to f32 precision, and no closer.)
pub(crate) fn f32_exact(v: f32) -> f64 {
    // (…an integer below 2^24 is every f32 in its range, so it IS the written one: the commonest value, skipped)
    if !v.is_finite() || (v == v.trunc() && v.abs() < 16_777_216.0) {
        return v as f64;
    }
    let x = v as f64;
    let magnitude = x.abs().log10().floor() as i32;
    for digits in 1..=9 {
        let scale = 10f64.powi(digits - 1 - magnitude);
        let rounded = (x * scale).round() / scale;
        if rounded as f32 == v {
            return rounded;
        }
    }
    x
}
// A length's px — a value with a percentage in it is not taught yet.
fn length(lp: &LengthPercentage) -> Result<f64, &'static str> {
    lp.to_length().map(|l: Length| f32_exact(l.px())).ok_or("percentage")
}
// A letter- or word-spacing's px: a PERCENTAGE is of `style`'s own font size (css-text-4 — `word-spacing: 50%` adds 8px
// at 16px, and Chrome takes one for `letter-spacing` too), and it inherits as the percentage, so each element resolves
// it against its own. Written as the JS side reduces it (`spacingToPx`: the written percentage over 100, times the font
// size), a `calc()` holding one resolved with its percentage as that px.
pub(crate) fn spacing(lp: &LengthPercentage, style: &ComputedValues) -> f64 {
    if let Some(l) = lp.to_length() {
        return f32_exact(l.px());
    }
    let fs = font_size(style);
    if let Some(p) = lp.to_percentage() {
        return f32_exact(p.0 * 100.0) / 100.0 * fs;
    }
    f32_exact(lp.resolve(Length::new(fs as f32)).px())
}
// Does a height leave the box's margins adjoining, where the box comes to nothing — `auto`, a keyword, or a zero length?
fn auto_or_zero(v: &style::values::computed::Size) -> bool {
    use style::values::generics::length::GenericSize as Size;
    match v {
        Size::LengthPercentage(lp) => lp.0.to_length().is_some_and(|l| l.px() == 0.0) || lp.0.to_percentage().is_some_and(|p| p.0 == 0.0),
        // (…a `stretch` one of a parent of no height being auto, and one of no room zero: Chrome)
        Size::Auto | Size::MinContent | Size::MaxContent | Size::FitContent | Size::Stretch | Size::WebkitFillAvailable => true,
        _ => false,
    }
}
pub(crate) fn scrolls(o: Overflow) -> bool {
    matches!(o, Overflow::Scroll | Overflow::Auto | Overflow::Hidden)
}
// The overflow a box has in each axis: as computed — but a table is never a scroll container (CSS Overflow 3 §3: `overflow`
// is of block, flex and grid containers). One of `auto` or `scroll` in either axis is ignored there (CSS Tables 3 §3.6.1), and
// `hidden` clips alone: Firefox throughout, Chrome on a line and in a flex container. A textarea is one whatever its
// `overflow`, a `visible` one's text scrolled as an `auto` one's (Chrome and Firefox).
pub(crate) fn used_overflow(node: &crate::dom::NodeData, style: &ComputedValues) -> [Overflow; 2] {
    let b = style.get_box();
    match [b.overflow_x, b.overflow_y] {
        computed if node.rendering_tag() == "textarea" => computed.map(|o| if o == Overflow::Visible { Overflow::Auto } else { o }),
        computed if b.clone_display().inside() != DisplayInside::Table => computed,
        [Overflow::Hidden, Overflow::Hidden | Overflow::Clip] | [Overflow::Clip, Overflow::Hidden] => [Overflow::Clip; 2],
        computed if computed.into_iter().any(scrolls) => [Overflow::Visible; 2],
        computed => computed,
    }
}
// The white-space mode (`WS_MODE[whiteSpaceOf(el)]`) — the six `white-space` values the longhands spell.
fn ws_mode_of(style: &ComputedValues) -> Result<u8, &'static str> {
    use style::computed_values::text_wrap_mode::T as TextWrapMode;
    let t = style.get_inherited_text();
    let wrap = t.text_wrap_mode == TextWrapMode::Wrap;
    Ok(match (t.white_space_collapse, wrap) {
        (WhiteSpaceCollapse::Collapse, true) => WS_NORMAL,
        (WhiteSpaceCollapse::Collapse, false) => WS_NOWRAP,
        (WhiteSpaceCollapse::Preserve, false) => WS_PRE,
        (WhiteSpaceCollapse::Preserve, true) => WS_PRE_WRAP,
        (WhiteSpaceCollapse::PreserveBreaks, true) => WS_PRE_LINE,
        (WhiteSpaceCollapse::BreakSpaces, true) => WS_BREAK_SPACES,
        // (…and the combinations no `white-space` value spells, by the lines they make: a `nowrap` that keeps its breaks
        // breaks there and nowhere else — `pre`'s lines, its spaces kept where Chrome collapses them (two unwrapped lines,
        // 44 tall) — and any other keeping its spaces `pre` or `pre-wrap`)
        (WhiteSpaceCollapse::PreserveBreaks, false) => WS_PRE,
        (_, wrap) => if wrap { WS_PRE_WRAP } else { WS_PRE },
    })
}
pub(crate) fn preserving(mode: u8) -> bool {
    matches!(mode, WS_PRE | WS_PRE_WRAP | WS_BREAK_SPACES)
}
// Is `text` anything but CSS white space (`CSS_CONTENT_RE`)?
fn has_content(text: &[u16]) -> bool {
    text.iter().any(|&u| !is_css_ws(u))
}
fn is_css_ws(u: u16) -> bool {
    matches!(u, 0x20 | 0x09 | 0x0A | 0x0D | 0x0C)
}
// Whether the runs an inline box gathered hold text of the box's OWN — not inside an inline box within it — that is more
// than collapsed white space, or a `<br>` (`inline_child`'s line height calculation quirk).
fn owns_text(runs: &[Pending]) -> bool {
    let mut depth = 0u32;
    runs.iter().any(|r| match r {
        Pending::Open { .. } => {
            depth += 1;
            false
        }
        Pending::Close { .. } => {
            depth = depth.saturating_sub(1);
            false
        }
        Pending::Text { text, ws, .. } => depth == 0 && (has_content(text) || white_space_only_is_content(text, *ws)),
        Pending::Br { .. } => depth == 0,
        _ => false,
    })
}
// Does white space alone make a line under `mode`?
pub(crate) fn white_space_only_is_content(text: &[u16], mode: u8) -> bool {
    if text.is_empty() {
        return false;
    }
    if preserving(mode) {
        text.iter().any(|&u| u != 0x0D && u != 0x0C)
    } else {
        mode == WS_PRE_LINE && text.contains(&0x0A)
    }
}
// The block's `text-indent` as the record takes it: its Spec and the hanging / each-line bits.
fn indent(style: &ComputedValues) -> Result<(Spec, u32), &'static str> {
    let ti = &style.get_inherited_text().text_indent;
    Ok((spec(&ti.length)?, (if ti.hanging { 256 } else { 0 }) | (if ti.each_line { 512 } else { 0 })))
}
// A block's line alignment (`Input::text_align`), `start` and `end` folded through its direction — but where its paragraphs find
// their own (`plaintext`), kept for them to.
pub(crate) fn line_align(style: &ComputedValues) -> LineAlign {
    let (start, end) = if plaintext(style) { (ALIGN_START, ALIGN_END) } else if starts_at_right(style) { (ALIGN_RIGHT, ALIGN_LEFT) } else { (ALIGN_LEFT, ALIGN_RIGHT) };
    let text = style.get_inherited_text();
    let all = match text.text_align {
        TextAlign::Left | TextAlign::MozLeft => ALIGN_LEFT,
        TextAlign::Right | TextAlign::MozRight => ALIGN_RIGHT,
        TextAlign::Center | TextAlign::MozCenter => ALIGN_MIDDLE,
        TextAlign::Justify => ALIGN_JUSTIFY,
        TextAlign::Start => start,
        TextAlign::End => end,
    };
    let last = match text.text_align_last {
        TextAlignLast::Auto if all == ALIGN_JUSTIFY => start,
        TextAlignLast::Auto => all,
        TextAlignLast::Start => start,
        TextAlignLast::End => end,
        TextAlignLast::Left => ALIGN_LEFT,
        TextAlignLast::Right => ALIGN_RIGHT,
        TextAlignLast::Center => ALIGN_MIDDLE,
        TextAlignLast::Justify => ALIGN_JUSTIFY,
    };
    LineAlign { all, last }
}
fn text_justify(style: &ComputedValues) -> Justify {
    match style.get_inherited_text().text_justify {
        TextJustify::Auto => Justify::Auto,
        TextJustify::None => Justify::Never,
        TextJustify::InterWord => Justify::Words,
        TextJustify::InterCharacter => Justify::Characters,
    }
}
// HTML's LEGACY alignment of a block's block-level children (`Input::legacy_align`: 1 center, 2 right, 3 left), which a
// `<center>` and an `align` attribute give their descendants with their text's: the value a table puts back (HTML §15.3.8).
fn legacy_align(style: &ComputedValues) -> u8 {
    match style.get_inherited_text().text_align {
        TextAlign::MozCenter => 1,
        TextAlign::MozRight => 2,
        TextAlign::MozLeft => 3,
        _ => 0,
    }
}
// Whether a block's bidi paragraphs each take the direction of their first strong character (`unicode-bidi:
// plaintext`, CSS Writing Modes 3 §2.4.2).
fn plaintext(style: &ComputedValues) -> bool {
    style.get_text().unicode_bidi == style::computed_values::unicode_bidi::T::Plaintext
}
// A box's `unicode-bidi`, as the line layout reads it (bidi.rs `BIDI_*`): an inline box's, and a text block's — an override where
// the characters stand upright in a vertical line, each "treated as strong LTR" (CSS Writing Modes 4 §5.1: Firefox; Chrome has
// the letters of a right-to-left script from the bottom up).
pub(crate) fn unicode_bidi(style: &ComputedValues) -> u8 {
    use style::computed_values::unicode_bidi::T as UnicodeBidi;
    if style.writing_mode.is_upright() {
        return match isolates(style) {
            _ if plaintext(style) => crate::bidi::BIDI_PLAINTEXT_OVERRIDE,
            true => crate::bidi::BIDI_ISOLATE_OVERRIDE,
            false => crate::bidi::BIDI_OVERRIDE,
        };
    }
    match style.get_text().unicode_bidi {
        UnicodeBidi::Normal => crate::bidi::BIDI_NORMAL,
        UnicodeBidi::Embed => crate::bidi::BIDI_EMBED,
        UnicodeBidi::Isolate => crate::bidi::BIDI_ISOLATE,
        UnicodeBidi::BidiOverride => crate::bidi::BIDI_OVERRIDE,
        UnicodeBidi::IsolateOverride => crate::bidi::BIDI_ISOLATE_OVERRIDE,
        UnicodeBidi::Plaintext => crate::bidi::BIDI_PLAINTEXT,
    }
}
// Whether an inline box isolates its content from the paragraph around it (`isolate`, `isolate-override`, `plaintext`):
// a neutral to that paragraph's direction (`Run::isolated`).
fn isolates(style: &ComputedValues) -> bool {
    use style::computed_values::unicode_bidi::T as UnicodeBidi;
    matches!(style.get_text().unicode_bidi, UnicodeBidi::Isolate | UnicodeBidi::IsolateOverride | UnicodeBidi::Plaintext)
}
// The in-word break mode: 0 none, 1 break-all, 2 break-word, 3 anywhere, 4 break-all + break-word,
// 5 break-all + anywhere — with `KEEP_ALL` under `keep-all`, whose words the last two of the others may cut, and the strictness
// `line-break` asks for (`strictness_bits`), whose `anywhere` breaks between any two characters whatever the other two say.
fn wrap_mode(style: &ComputedValues) -> u8 {
    use crate::layout::strictness_bits;
    let t = style.get_inherited_text();
    let strictness = match t.line_break {
        LineBreak::Auto => 0,
        LineBreak::Loose => strictness_bits(Strictness::Loose),
        LineBreak::Normal => strictness_bits(Strictness::Normal),
        LineBreak::Strict => strictness_bits(Strictness::Strict),
        LineBreak::Anywhere => return 5 | strictness_bits(Strictness::Anywhere),
    };
    let break_all = t.word_break == WordBreak::BreakAll;
    // (…`word-break: break-word` is `anywhere`, whatever `overflow-wrap` says: CSS Text 3 §5.2)
    let wrap = if t.word_break == WordBreak::BreakWord { OverflowWrap::Anywhere } else { t.overflow_wrap };
    let keep_all = if t.word_break == WordBreak::KeepAll { crate::layout::KEEP_ALL } else { 0 };
    if !(break_all || wrap != OverflowWrap::Normal) {
        return strictness | keep_all;
    }
    strictness | keep_all | match (break_all, wrap) {
        (true, OverflowWrap::Normal) => 1,
        (true, OverflowWrap::Anywhere) => 5,
        (true, _) => 4,
        (false, OverflowWrap::Anywhere) => 3,
        _ => 2,
    }
}
// …of a text whose language is that of `id`.
fn in_language(wrap: u8, arena: &RealmArena, id: NodeId) -> u8 {
    use crate::layout::{strictness_bits, strictness_of};
    let strictness = strictness_of(wrap);
    if strictness.in_cjk() == strictness || !arena.in_chinese_or_japanese(crate::geometry::originating_element(arena, id)) {
        return wrap;
    }
    wrap & !strictness_bits(strictness) | strictness_bits(strictness.in_cjk())
}
// Whether some characters of a text node are set in faces other than its font's own — a split's other
// members, a face a character none of them maps falls back to — that need more of the line than its own face gives it,
// which raise the lines they land on (`Run::other_faces`). Under a `line-height` of `normal` only: under any other, "its
// layout bounds are derived solely from metrics of its first available font (ignoring glyphs from other fonts)" (CSS
// Inline 3 §5.3). A node of white space that collapses is no run there — at most the one space of a gap, set in the
// owner's own face.
fn other_faces(font: &FontInfo, text: &[u16], ws_mode: u8) -> bool {
    font.line_of(text, ws_mode) > font.lh
}

// JavaScript's `Math.round`: halves go UP, toward +∞.
pub(crate) fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}
// The line height an element's `line-height` comes to in the face `face`.
pub(crate) fn line_height(style: &ComputedValues, face: &Face) -> f64 {
    use style::values::generics::font::GenericLineHeight as LineHeight;
    let size = font_size(style);
    match &style.get_font().line_height {
        LineHeight::Normal => normal_line_height(size, face.asc, face.desc, face.gap),
        LineHeight::Number(n) => f32_exact(n.0) * size,
        LineHeight::Length(l) => f32_exact(l.0.px()),
    }
}
// How far apart an element's `tab-size` sets its tab stops, a space with its spacing `space` wide, its letter spacing
// `letter_spacing`.
pub(crate) fn tab_stop(style: &ComputedValues, space: f64, letter_spacing: f64) -> f64 {
    use style::values::generics::length::GenericLengthOrNumber as LengthOrNumber;
    let stop = match &style.get_inherited_text().tab_size {
        LengthOrNumber::Number(n) => f32_exact(n.0) * space,
        LengthOrNumber::Length(l) => f32_exact(l.0.px()),
    };
    let stop = if stop.is_finite() { if stop > 0.0 { stop } else { letter_spacing } } else { 8.0 * space };
    stop.max(0.0)
}
// A line height of `normal` at `size`: a face's ascent, descent and line gap (in ems), each rounded at the size — a line
// box's and a canvas's `lh`.
pub(crate) fn normal_line_height(size: f64, asc: f64, desc: f64, gap: f64) -> f64 {
    js_round(asc * size) + js_round(desc * size) + js_round(gap * size)
}


// The program at `at` in a math table (`[length, op, a, b, …]`), or None for NO_MATH or an offset past the table.
fn program_at(maths: &[f64], at: u32) -> Option<&[f64]> {
    if at == crate::layout::NO_MATH {
        return None;
    }
    let at = at as usize;
    let n = *maths.get(at)? as usize;
    maths.get(at + 1..at + 1 + n * 3)
}

#[cfg(test)]
mod tests {
    use super::f32_exact;

    // The decimal a page writes comes back as that decimal, not as the f32 nearest it; a value an f32 holds exactly
    // (an integer, a binary fraction) and one past its range pass through.
    #[test]
    fn f32_exact_reads_the_written_decimal() {
        assert_eq!(f32_exact(0.4), 0.4);
        assert_eq!(f32_exact(0.6), 0.6);
        assert_eq!(f32_exact(10.1), 10.1);
        assert_eq!(f32_exact(1.0 / 3.0), 0.33333334);
        assert_eq!(f32_exact(0.25), 0.25);
        assert_eq!(f32_exact(-37.5), -37.5);
        assert_eq!(f32_exact(1e-7), 1e-7);
        assert_eq!(f32_exact(3.0e38), 3.0e38);
        assert!(f32_exact(f32::NAN).is_nan());
        assert_eq!(f32_exact(f32::INFINITY), f64::INFINITY);
    }

    // The root's restyle asks its face's line height for `rlh` on every page: held, not noted — so telling the face
    // restyles nothing — until the styles read it; and a face of it told is its line height to compute again either way.
    #[test]
    fn the_root_line_height_is_noted_only_once_read() {
        use super::{Face, Faces};
        let key = || ("serif".to_string(), crate::font_faces::Styling::REGULAR);
        let face = Face { handle: 1, asc: 0.9, desc: 0.2, gap: 0.0, space: 0.25, xh: 0.5, varies: false };

        let mut faces = Faces::default();
        faces.styling_root();
        assert!(faces.for_line_height(key()).is_none());
        faces.styled_root(Some(key()), false);
        assert!(faces.metrics_missing().is_empty());
        let told = faces.learn(key(), Some(face));
        assert!(!told.restyle && told.root_line);

        let mut faces = Faces::default();
        faces.styling_root();
        faces.for_line_height(key());
        faces.styled_root(Some(key()), false);
        // (…a restyle of the root that asks nothing keeps what it asked before)
        faces.styling_root();
        faces.styled_root(Some(key()), false);
        faces.root_line_read();
        assert_eq!(faces.metrics_missing(), [key()]);
        let told = faces.learn(key(), Some(face));
        assert!(told.restyle && told.root_line);
        // (…told, it is asked for no more, where the root has a line height of its own by now and computes none from it)
        faces.root_line_read();
        assert!(faces.metrics_missing().is_empty());

        // …one a style of the root read is noted at once, and so is one of another face: a pseudo-element's `lh`
        let mut faces = Faces::default();
        faces.styling_root();
        faces.for_line_height(key());
        faces.styled_root(Some(key()), true);
        assert_eq!(faces.metrics_missing(), [key()]);
        let mut faces = Faces::default();
        faces.styling_root();
        faces.for_line_height(key());
        faces.styled_root(Some(("Arial".to_string(), crate::font_faces::Styling::REGULAR)), false);
        assert_eq!(faces.metrics_missing(), [key()]);
        assert!(!faces.learn(key(), Some(face)).root_line);

        // …as is an `lh` anywhere else, as `ex` and `ch` are.
        let mut faces = Faces::default();
        assert!(faces.for_line_height(key()).is_none());
        assert_eq!(faces.metrics_missing(), [key()]);
        assert!(!faces.learn(key(), Some(face)).root_line);
    }

    // A realm's walk guesses a face it was not told by the one another realm of the thread was told as far into its font
    // loads — and names it all the same, to be told: the walk stands where it was told as guessed, and is walked again
    // where it was told another, where it had no guess of a face it named, or where a font metric was computed without
    // one.
    #[test]
    fn a_walk_guesses_a_face_another_realm_was_told() {
        use super::{Face, Faces};
        let key = |family: &str| (family.to_string(), crate::font_faces::Styling::REGULAR);
        let face = Face { handle: 1, asc: 0.9, desc: 0.2, gap: 0.0, space: 0.25, xh: 0.5, varies: false };
        let fallback = Face { handle: 2, ..face };

        let mut first = Faces::default();
        first.walking();
        assert!(first.for_walk(key("Inter")).is_none());
        assert!(first.walk_again());
        first.learn(key("Inter"), Some(face));

        let mut next = Faces::default();
        next.walking();
        assert!(next.for_walk(key("Inter")).is_some_and(|f| f.is_some_and(|f| f.handle == 1)));
        assert_eq!(next.missing, [key("Inter")]);
        assert!(next.guessed() && !next.walk_again());
        next.learn(key("Inter"), Some(face));
        assert!(next.told_as_guessed());

        // …told another face: walked again
        let mut other = Faces::default();
        other.walking();
        other.for_walk(key("Inter"));
        other.learn(key("Inter"), Some(fallback));
        assert!(!other.told_as_guessed());

        // …a face it had no guess of beside one it had, or a font metric computed with a stand-in: walked again
        let mut more = Faces::default();
        more.walking();
        more.for_walk(key("Inter"));
        assert!(more.for_walk(key("Roboto")).is_none());
        assert!(more.walk_again());
        let mut metric = Faces::default();
        metric.walking();
        metric.for_walk(key("Inter"));
        assert!(metric.for_metrics(key("Inter")).is_none());
        assert!(metric.walk_again());

        // …and none at another point of the realm's font loads (a download of it landed since)
        let mut later = Faces::default();
        later.at_generation(1);
        later.walking();
        assert!(later.for_walk(key("Inter")).is_none());
    }
}
