// Emphasis marks (CSS Text Decoration 4 §3): the mark `text-emphasis-style` puts beside each character of a text, at half its
// size, over it or under it; the room they need of its line, which the layout asks (walk.rs `FontInfo`); and which characters
// have one, which the painter does (paint/text.rs).

use style::properties::ComputedValues;
use style::values::computed::text::{TextEmphasisPosition, TextEmphasisStyle};
use style::values::specified::text::{TextEmphasisFillMode, TextEmphasisShapeKeyword as Shape};

use crate::text::EmSplit;

// The marks of a text: what each is, and whether they are on the side of the line its descenders are on.
pub(crate) struct Marks {
    pub(crate) mark: String,
    pub(crate) under: bool,
}

// How far over and under its baseline a text needs its line to reach for its marks (`room`).
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Room {
    pub(crate) over: f64,
    pub(crate) under: f64,
    // …and how tall that is with the other side of its em box: marks over a block's own text take the line no further than that,
    // whatever the font's own line has under it.
    whole: f64,
}
// …of a text of none.
pub(crate) const NO_ROOM: Room = Room { over: f64::NEG_INFINITY, under: f64::NEG_INFINITY, whole: f64::INFINITY };
impl Room {
    // The height and the ascent of a line of text, of those of its own and this room over and under its baseline. (Firefox has a
    // line of 50px CJK, 58 over the baseline and 14 under it, 75 tall with marks over a block's own text, the em box and half of
    // it, and 86 over an inline box's; Chrome 83 over either on a block's first line, and 75 on a later one. Under it, Chrome's
    // 89, and Firefox's as tall as over it.)
    pub(crate) fn line(self, lh: f64, asc: f64) -> [f64; 2] {
        let desc = lh - asc;
        let raised = asc.max(self.over.min(self.whole - desc));
        [raised + desc.max(self.under), raised]
    }
    // It where the line is as tall as the marks and the font's own take: of an inline box's text, and in a text field (Chrome).
    pub(crate) fn unbounded(self) -> Room {
        Room { whole: f64::INFINITY, ..self }
    }
    // How tall the marks themselves are, over a text of `size` px and under it.
    pub(crate) fn beside(self, size: f64) -> [f64; 2] {
        [self.over, self.under].map(|side| if side == f64::NEG_INFINITY { 0.0 } else { size * SCALE })
    }
    // …this room from the middle of the text's em box, which a vertical line goes by: half the box, and the marks'.
    pub(crate) fn central(self, size: f64) -> Room {
        let side = |side: f64| if side == f64::NEG_INFINITY { side } else { size * (0.5 + SCALE) };
        Room { over: side(self.over), under: side(self.under), whole: f64::INFINITY }
    }
}
// A mark's size, to its text's.
pub(crate) const SCALE: f64 = 0.5;

impl Marks {
    pub(crate) fn of(s: &ComputedValues) -> Option<Marks> {
        let text = s.get_inherited_text();
        let mark = match &text.text_emphasis_style {
            TextEmphasisStyle::None => return None,
            TextEmphasisStyle::Keyword { fill, shape } => shape_of(*shape, *fill == TextEmphasisFillMode::Filled).to_owned(),
            // ("…only the first typographic character unit")
            TextEmphasisStyle::String(marks) if marks.is_empty() => return None,
            TextEmphasisStyle::String(marks) => {
                let units: Vec<u16> = marks.encode_utf16().collect();
                let first = crate::layout::cluster_end(&units, 0, units.len(), true);
                String::from_utf16_lossy(&units[..first])
            }
        };
        Some(Marks { mark, under: are_under(s) })
    }
}

// Whether marks are on the side of the line its descenders are on: on the right of a vertical line where the property names
// neither of its sides, and `auto` over the text and to its right — the initial value the draft has, and Chrome's; Firefox's
// `auto` is under Chinese.
fn are_under(s: &ComputedValues) -> bool {
    let (at, mode) = (s.get_inherited_text().text_emphasis_position, s.writing_mode);
    if mode.is_vertical() {
        at.intersects(TextEmphasisPosition::LEFT) != (mode.is_sideways() && mode.is_vertical_lr())
    } else {
        at.intersects(TextEmphasisPosition::UNDER)
    }
}

// The `text-emphasis-position` a vertical text of style `s` has as a line across (writing_modes.rs `logical_view`): none where
// it has no marks.
pub(crate) fn position_across(s: &ComputedValues) -> Option<TextEmphasisPosition> {
    let marked = !matches!(s.get_inherited_text().text_emphasis_style, TextEmphasisStyle::None);
    marked.then(|| if are_under(s) { TextEmphasisPosition::UNDER } else { TextEmphasisPosition::OVER })
}

fn shape_of(shape: Shape, filled: bool) -> &'static str {
    match (shape, filled) {
        (Shape::Dot, true) => "\u{2022}",
        (Shape::Dot, false) => "\u{25E6}",
        (Shape::Circle, true) => "\u{25CF}",
        (Shape::Circle, false) => "\u{25CB}",
        (Shape::DoubleCircle, true) => "\u{25C9}",
        (Shape::DoubleCircle, false) => "\u{25CE}",
        (Shape::Triangle, true) => "\u{25B2}",
        (Shape::Triangle, false) => "\u{25B3}",
        (Shape::Sesame, true) => "\u{FE45}",
        (Shape::Sesame, false) => "\u{FE46}",
    }
}

// The part `share` of an em box of `size` px, in whole px (Chrome's figures).
fn whole(size: f64, share: f64) -> f64 {
    // (…one that is whole but for its rounding as it is)
    (size * share - 1e-6).ceil()
}

// How far an em box of `em` px, split as `split` has it (text.rs `EmSplit`), goes over and under the baseline, in whole px.
fn em_sides(em: f64, split: EmSplit) -> [f64; 2] {
    let over = whole(em, split.above);
    [over, if split.whole { whole(em, 1.0 - split.above) } else { em - over }]
}

// The room the marks of a text of style `s` need, in the face `face` at `size` px, from its alphabetic baseline: `NO_ROOM` for
// one of none. (§3.4 leaves it to what ruby does, and that to the engine: the em box of the text and
// that of its marks beside it, in whole px — Chrome's; Firefox, whose marks' box is as tall as their font's line, is within two
// px of it.)
pub(crate) fn room(s: &ComputedValues, face: i32, size: f64) -> Room {
    if matches!(s.get_inherited_text().text_emphasis_style, TextEmphasisStyle::None) {
        return NO_ROOM;
    }
    let Some((marks, (split, scale))) = Marks::of(s).zip(crate::text::em_box(face)) else { return NO_ROOM };
    let em = size * scale;
    let [over, under] = em_sides(em, split);
    let mark = crate::walk::js_round(em * SCALE);
    if marks.under { Room { under: under + mark, ..NO_ROOM } } else { Room { over: over + mark, under: NO_ROOM.under, whole: over + mark + under } }
}

// …and where the baseline of the marks is, from the text's: their em box beside the text's.
pub(crate) fn baseline(marks: &Marks, face: i32, size: f64) -> f64 {
    let Some((split, scale)) = crate::text::em_box(face) else { return 0.0 };
    let em = size * scale;
    let [over, under] = em_sides(em, split);
    if marks.under { under + whole(em * SCALE, split.above) } else { -over - whole(em * SCALE, 1.0 - split.above) }
}

// Whether a character has a mark (§3.1): not a space, a control or an unassigned one, nor punctuation — but for the signs the
// text lists, and what is a compatibility variant of one.
pub(crate) fn is_marked(c: char) -> bool {
    const SIGNS: &str = "#%&@§¶؉؊٪‰‱⁊⁋⁓〽﹟﹠﹪﹫＃％＆＠";
    SIGNS.contains(c) || !crate::unicode::is_unemphasized(u32::from(c))
}

#[cfg(test)]
mod tests {
    use super::is_marked;

    #[test]
    fn what_a_mark_is_put_on() {
        assert!("aあ漢1#＃@$+=😀".chars().all(is_marked));
        assert!(!" \u{a0}\u{3000}\t\u{200d}.,!「」、。-_*\u{0378}".chars().any(is_marked));
    }
}
