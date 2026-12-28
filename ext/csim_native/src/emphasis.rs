// Emphasis marks (CSS Text Decoration 4 §3): the mark `text-emphasis-style` puts beside each character of a text, at half its
// size, over it or under it; the room they need of its line, which the layout asks (walk.rs `FontInfo`); and which characters
// have one, which the painter does (paint/text.rs).

use style::properties::ComputedValues;
use style::values::computed::text::{TextEmphasisPosition, TextEmphasisStyle};
use style::values::specified::text::{TextEmphasisFillMode, TextEmphasisShapeKeyword as Shape};

// The marks of a text: what each is, and whether they are on the side of the line its descenders are on.
pub(crate) struct Marks {
    pub(crate) mark: String,
    pub(crate) under: bool,
}

// The room a text of no marks needs for them (`room`).
pub(crate) const NO_ROOM: [f64; 2] = [f64::NEG_INFINITY; 2];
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

// How far over and under its alphabetic baseline a text of style `s`, in the face `face` at `size` px, needs its line to reach
// for its marks: `NO_ROOM` for one of none. (§3.4 leaves it to what ruby does, and that to the engine: the em box of the text and
// that of its marks beside it, in whole px — Chrome's; Firefox, whose marks' box is as tall as their font's line, is within two
// px of it.)
pub(crate) fn room(s: &ComputedValues, face: i32, size: f64) -> [f64; 2] {
    if matches!(s.get_inherited_text().text_emphasis_style, TextEmphasisStyle::None) {
        return NO_ROOM;
    }
    let Some((marks, (above, scale))) = Marks::of(s).zip(crate::text::em_box(face)) else { return NO_ROOM };
    let em = size * scale;
    let over = whole(em, above);
    let mark = crate::walk::js_round(em * SCALE);
    if marks.under { [NO_ROOM[0], em - over + mark] } else { [over + mark, NO_ROOM[1]] }
}

// …how tall the marks themselves are, over a text of `size` px and under it, where they have that `room`.
pub(crate) fn beside(room: [f64; 2], size: f64) -> [f64; 2] {
    std::array::from_fn(|side| if room[side] == NO_ROOM[side] { 0.0 } else { size * SCALE })
}
// …that `room` from the middle of the text's em box, which a vertical line goes by: half the box, and the marks'.
pub(crate) fn central_room(room: [f64; 2], size: f64) -> [f64; 2] {
    room.map(|side| if side == NO_ROOM[0] { side } else { size * (0.5 + SCALE) })
}
// …and where the baseline of the marks is, from the text's: their em box beside the text's.
pub(crate) fn baseline(marks: &Marks, face: i32, size: f64) -> f64 {
    let Some((above, scale)) = crate::text::em_box(face) else { return 0.0 };
    let em = size * scale;
    let over = whole(em, above);
    if marks.under { em - over + whole(em * SCALE, above) } else { -over - whole(em * SCALE, 1.0 - above) }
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
