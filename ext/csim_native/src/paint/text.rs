// A page's text (CSS Text Decoration 4 §5): each piece of a line the flow placed, in its owner's font and colour, over its
// shadows and the lines under and over it, and under the one through it — those its element and the boxes it is in declare,
// each of which draws its own across all of their text.

use rustc_hash::FxHashMap;
use style::computed_values::float::T as Float;
use style::computed_values::list_style_position::T as ListStylePosition;
use style::computed_values::text_decoration_style::T as DecorationStyle;
use style::color::AbsoluteColor;
use style::properties::ComputedValues;
use style::servo_arc::Arc;
use style::values::computed::effects::SimpleShadow;
use style::values::computed::Length;
use style::values::generics::length::GenericLengthPercentageOrAuto;
use style::values::generics::text::GenericTextDecorationLength;
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use style::values::specified::text::{TextDecorationLine, TextDecorationSkipInk, TextUnderlinePosition};

use super::borders::broken_line;
use super::highlighted::{topmost_color, Lit};
use super::{affine_product, grown, inked, Cmd, Font, Group, Owner, Painted, Painter, IDENTITY, ROW};
use crate::canvas::Region;
use crate::canvas_path::{line_rings, stroked, Pen, Ring, LETTERING_MITER};
use crate::canvas_state::Color;
use crate::dom::{NodeId, RealmArena};
use crate::emphasis::Marks;
use crate::walk::WalkDisplay;

// How far above the alphabetic baseline the middle of an ideographic em box is, in ems: the box's 0.88 over it and 0.12
// under it.
pub(crate) const EM_MIDDLE: f64 = 0.38;
// How far past the ink it skips a line stops: its own thickness, and no further than this (Chrome's).
const MOST_SKIPPED: f64 = 13.0;

// What of a piece is drawn at once: all of it, or, of one placed a character at a time, a character with the marks on it, or
// the letters of a vertical line that lie on their side — from its left edge, in its advance, `joins` where no spacing
// follows it.
#[derive(Clone)]
pub(super) struct Glyphs {
    text: String,
    at: f64,
    advance: f64,
    rtl: bool,
    upright: bool,
    joins: bool,
    // …and whether its letters are of a cursive script, the marks on them aside.
    cursive: bool,
    // The part of the line it is drawn in alone, of letters that join others past that.
    within: Option<[f64; 2]>,
}
impl Glyphs {
    // …between two `edges` along the line.
    pub(super) fn between(&self, edges: [f64; 2]) -> Glyphs {
        Glyphs { within: Some(edges), ..self.clone() }
    }
}

// A box whose lines a piece is decorated by (§2: "the decorating box"): its style, and the box, None for a pseudo-element's.
pub(super) struct Decoration {
    style: Arc<ComputedValues>,
    node: NodeId,
}

// One of its lines, as it is drawn: where its top is under the baseline, how thick it is, which way the other line of a
// double one is, and whether the glyphs that cross it break it.
pub(crate) struct Line {
    style: DecorationStyle,
    pub(crate) top: f64,
    pub(crate) thickness: f64,
    outward: f64,
    skips: bool,
    // …and the colour of the browser's own, which marks an error, whatever the text's.
    marks: Option<AbsoluteColor>,
}

// Pieces of a line about to be drawn, the words of one element side by side: from the left edge of the first to the right
// edge of the last, on one baseline, in one font.
pub(super) struct Words {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) font: Font,
    marker: bool,
    // …how far above it the middle of its line is, a vertical one's (`central`).
    central: f64,
    // (…how far from it its emphasis marks are, over it and under it)
    marks: [f64; 2],
    pub(super) glyphs: Vec<Glyphs>,
}
impl Words {
    // Part of it: `width` of it from `x` on, whose glyphs are `glyphs`.
    pub(super) fn part(&self, x: f64, width: f64, glyphs: Vec<Glyphs>) -> Words {
        Words { x, y: self.y, width, font: self.font, marker: self.marker, central: self.central, marks: self.marks, glyphs }
    }
}
// What a piece is drawn in: its own style, the lines on it with the baseline of each and whether they skip ink, and the
// highlights on it, the bottommost first.
struct Dress<'a> {
    style: &'a ComputedValues,
    decorations: &'a [(Decoration, f64)],
    skips: bool,
    lit: &'a [Lit],
}

// The triangle a `<summary>`'s marker is (Counter Styles 3 §6.1: `disclosure-open` and `disclosure-closed` are for the UA
// to draw), whose character few fonts have: its corners from the marker's left edge and baseline, in ems, as Chrome's.
fn disclosure(text: &str) -> Option<[(f64, f64); 3]> {
    match text.trim_end() {
        "\u{25BE}" => Some([(0.0, -0.61), (0.66, -0.61), (0.33, -0.05)]),
        "\u{25B8}" => Some([(0.0, -0.68), (0.55, -0.35), (0.0, -0.02)]),
        "\u{25C2}" => Some([(0.55, -0.68), (0.55, -0.02), (0.0, -0.35)]),
        _ => None,
    }
}

impl Painter<'_> {
    // The text pieces `rows` of `box_owner`'s, where the flow put them: those of one owner that touch — words with the white
    // space beside them, which is among them where a decoration goes across it — together.
    pub(super) fn paint_runs(&mut self, painted: &Painted, rows: &[(usize, Owner)], box_owner: NodeId) {
        let touches = |a: &(usize, Owner), b: &(usize, Owner)| {
            let (r, s) = (painted.row(a.0), painted.row(b.0));
            let apart = (r[0] + r[3] - s[0]).abs().min((s[0] + s[3] - r[0]).abs());
            (a.1.node, a.1.pseudo, a.1.ellipsis) == (b.1.node, b.1.pseudo, b.1.ellipsis) && r[2] == s[2] && r[10..18] == s[10..18] && apart < 0.01
        };
        for run in rows.chunk_by(touches) {
            let words: Vec<usize> = run.iter().map(|&(row, _)| row).collect();
            self.paint_run(painted, &words, run[0].1, box_owner);
        }
    }
    fn paint_run(&mut self, painted: &Painted, rows: &[usize], owner: Owner, box_owner: NodeId) {
        if !self.visible(owner.element, owner.pseudo) {
            return;
        }
        if self.skipped.contents_of(self.arena, owner.node) {
            return;
        }
        let bands: Option<Vec<([f64; 4], [f64; 6])>> = rows.iter().map(|&row| self.run_frame(painted, row, owner, box_owner)).collect();
        let Some(bands) = bands else { return };
        let Some((band, m)) = bands.into_iter().reduce(|(a, m), (b, _)| (super::around(a, b), m)) else { return };
        // (…its marks past a ruby's annotations)
        let past = self.text_reach(owner) + rows.iter().flat_map(|&row| [painted.row(row)[16], painted.row(row)[17]]).fold(0.0, f64::max);
        let bounds = self.bounds(grown(inked(band), past), m);
        if self.off_frame(bounds) {
            return;
        }
        // (…a placeholder's own opacity, which is no box's: `groups_of`)
        let placeholder = owner.pseudo.filter(|&pseudo| pseudo == "placeholder").and_then(|_| self.style(owner.element, owner.pseudo));
        match placeholder.map(|s| f64::from(s.get_effects().opacity)).filter(|&o| o < 1.0) {
            Some(opacity) => self.group(opacity, bounds, |p| p.paint_words(painted, rows, owner, box_owner, band, m)),
            None => self.paint_words(painted, rows, owner, box_owner, band, m),
        }
    }
    // …the pieces whose `run_frame`s are in `band` under `m`.
    fn paint_words(&mut self, painted: &Painted, rows: &[usize], owner: Owner, box_owner: NodeId, band: [f64; 4], m: [f64; 6]) {
        let Some(style) = self.text_style(owner) else { return };
        let Some(font) = self.font(owner) else { return };
        // (…moved from where the flow placed them as their band is)
        let shift = band[0] - rows.iter().map(|&row| painted.row(row)[0]).fold(f64::INFINITY, f64::min);
        let glyphs = rows.iter().flat_map(|&row| self.glyphs(painted.row(row), &painted.texts[row], painted.steps_of(row), owner, shift)).collect();
        let piece = Words { x: band[0], y: band[1] + band[3] / 2.0, width: band[2], font, marker: owner.pseudo == Some("marker"), central: central(self.arena, &style), marks: [painted.row(rows[0])[16], painted.row(rows[0])[17]], glyphs };
        let parts = if self.stencil { Vec::new() } else { self.highlighted_parts(painted, rows, owner, &style, &piece, shift) };
        let decorations: Vec<(Decoration, f64)> = self.decorations(owner).into_iter().map(|d| {
            let baseline = self.baseline_of(painted, rows[0], owner, &d, &piece);
            (d, baseline)
        }).collect();
        let shadows = &style.get_inherited_text().text_shadow.0;
        let skips = style.get_inherited_text().text_decoration_skip_ink != TextDecorationSkipInk::None;
        let dress = |lit| Dress { style: &style, decorations: &decorations, skips, lit };
        // (…a drop-down's beside its arrow)
        let room = super::widgets::text_room(self.arena, box_owner).filter(|r| band[0] < r[0] || band[0] + band[2] > r[0] + r[2]);
        // (…where the flow put the first of it)
        let first = painted.row(rows[0]);
        let turn = <[f64; 6]>::try_from(&first[10..16]).ok().filter(|_| !self.arena.column_gaps.is_empty());
        let upright = <[f64; 6]>::try_from(&first[10..16]).ok().and_then(|turn| crate::canvas_path::invert(&turn));
        let placed = turn.map(|turn| super::transformed_bounds(&turn, [first[0], first[2], first[3], 0.0]));
        self.clipped_at(box_owner, placed, (m != IDENTITY).then_some(m), true, |p| {
            if let Some(room) = room {
                p.list.cmds.extend([Cmd::Save, Cmd::Clip(Region::rect(room))]);
            }
            // (…none of the text a background is clipped to)
            if !p.stencil {
                p.paint_text_shadows(&style, shadows, upright, inked(band), m, |p, moved| p.paint_piece(&piece, &dress(&[]), true, moved));
            }
            if parts.is_empty() {
                p.paint_piece(&piece, &dress(&[]), false, m);
            }
            // (…part by part, each over what of the last reaches into it — Chrome, Firefox: of one with highlights, the background and
            // the shadows of each over those of the ones under it, and the text over them all, css-pseudo-4 §3.5)
            for (part, lit) in &parts {
                for (i, light) in lit.iter().enumerate() {
                    let r = p.line_of(owner, [part.x, band[1], part.width, band[3]]);
                    p.paint_highlight_background(light, r, m);
                    let shadows = &light.style.get_inherited_text().text_shadow.0;
                    p.paint_text_shadows(&light.style, shadows, upright, inked(r), m, |p, moved| p.paint_letters(part, &dress(&lit[..=i]), true, moved));
                }
                p.paint_piece(part, &dress(lit), false, m);
            }
            if room.is_some() {
                p.list.cmds.push(Cmd::Restore);
            }
        });
    }
    // The letters of `piece`, its marks and the lines on it, dressed so — or, for a `shadow`, what of it casts one.
    fn paint_piece(&mut self, piece: &Words, dress: &Dress<'_>, shadow: bool, m: [f64; 6]) {
        let lines = |p: &mut Self, which: TextDecorationLine, skips: bool| {
            // (…those of the text itself in the colour of the topmost highlight that gives one: css-pseudo-4 §3.6)
            let over = topmost_color(dress.lit);
            for (d, baseline) in dress.decorations {
                p.paint_lines(piece, &d.style, over, *baseline, which, skips && dress.skips);
            }
            for light in dress.lit {
                let skip_ink = light.style.get_inherited_text().text_decoration_skip_ink != TextDecorationSkipInk::None;
                p.paint_lines(piece, &light.style, None, piece.y, which, skips && skip_ink);
            }
        };
        lines(self, !TextDecorationLine::LINE_THROUGH, true);
        self.paint_letters(piece, dress, shadow, m);
        lines(self, TextDecorationLine::LINE_THROUGH, false);
    }
    // …its letters and its marks alone.
    fn paint_letters(&mut self, piece: &Words, dress: &Dress<'_>, shadow: bool, m: [f64; 6]) {
        let style = dress.style;
        let own = style.get_inherited_text();
        // (…in the colour of the topmost highlight on it, whatever `-webkit-text-fill-color` is, and with no stroke: Chrome, Firefox)
        let lit = dress.lit.last().map(|light| light.style.get_inherited_text().color);
        let width = if lit.is_none() { stroke_width(style) } else { 0.0 };
        // (…its fill and its stroke, one over the other as `paint-order` has them, Compat §5.2 — but in a shadow, which
        // is that of the fill alone: Chrome and Firefox)
        let fill = self.ink(lit.unwrap_or_else(|| style.resolve_color(&own._webkit_text_fill_color))).map(|color| (color, None));
        let stroke = if width > 0.0 && !shadow { self.ink(style.resolve_color(&own._webkit_text_stroke_color)) } else { None }.map(|color| (color, Some(width)));
        let passes = if crate::svg_paint::stroke_under(style) { [stroke, fill] } else { [fill, stroke] };
        for (color, stroke) in passes.into_iter().flatten() {
            self.paint_glyphs(piece, color, stroke, m);
        }
        if let Some(marks) = Marks::of(style) {
            let color = topmost_color(dress.lit).unwrap_or_else(|| style.resolve_color(&own.text_emphasis_color));
            if let Some(color) = self.ink(color) {
                self.paint_marks(piece, &marks, style, color, m);
            }
        }
    }
    // The `shadows` of a text, in the colours a box of `style` has, each of what `draw` draws — "the first shadow is on top" —
    // its offsets across the page and down it whichever way the line runs (`upright` undoes its turn), CSS Text Decoration 4 §4:
    // Firefox — Chrome turns them with a vertical line.
    fn paint_text_shadows(&mut self, style: &ComputedValues, shadows: &[SimpleShadow], upright: Option<[f64; 6]>, band: [f64; 4], m: [f64; 6], draw: impl Fn(&mut Self, [f64; 6])) {
        for shadow in shadows.iter().rev() {
            let color = Color::of(style.resolve_color(&shadow.color));
            let [dx, dy, blur] = [shadow.horizontal.px(), shadow.vertical.px(), shadow.blur.0.px()].map(f64::from);
            let offset = upright.map_or([dx, dy], |up| [up[0] * dx + up[2] * dy, up[1] * dx + up[3] * dy]);
            self.paint_text_shadow(color, offset, blur, band, m, &draw);
        }
    }
    // The place of a text's colour among the list's: black for one drawn for its shape alone, whatever its colour.
    fn ink(&mut self, color: AbsoluteColor) -> Option<usize> {
        if self.stencil { Some(self.list.color(Color::rgba([0; 3], 1.0))) } else { self.color(color) }
    }

    // The emphasis marks of the characters of `piece`, in `color`: each over the middle of its character — the letters of a
    // piece as wide to one another as the font has them — or under it. In a vertical line a mark
    // stands as the line's upright characters do, whichever its own character does (Chrome; CSS Writing Modes 4 §5.1).
    fn paint_marks(&mut self, piece: &Words, marks: &Marks, style: &ComputedValues, color: usize, m: [f64; 6]) {
        let mode = style.writing_mode;
        let stands = mode.is_vertical() && !mode.is_sideways();
        let font = Font { face: piece.font.face, size: piece.font.size * crate::emphasis::SCALE };
        let measured = |text: &[u16], size: f64| crate::font::with_font(font.face, |f| f.measure_run(text, size, 0.0, 0.0, 0.0, 0.0, 0.0)).unwrap_or(0.0);
        let away = if marks.under { piece.marks[1] } else { -piece.marks[0] };
        let baseline = piece.y + away + crate::emphasis::baseline(marks, font.face, piece.font.size);
        // (…where the middle of an upright one is, from that of the line)
        let across = piece.font.size * (0.5 + crate::emphasis::SCALE / 2.0) * if marks.under { 1.0 } else { -1.0 } + away;
        let middle = piece.y - piece.central + across;
        let mark: Vec<u16> = marks.mark.encode_utf16().collect();
        // (…one that stands as wide as it is across the line)
        let width = if stands { crate::font::width_across(font.face, &mark, font.size).unwrap_or(0.0) } else { measured(&mark, font.size) };
        let mut centres = Vec::new();
        for g in &piece.glyphs {
            let units: Vec<u16> = g.text.encode_utf16().collect();
            let (mut at, mut widths) = (0, Vec::new());
            while at < units.len() {
                let end = crate::layout::cluster_end(&units, at, units.len(), true);
                let first = char::decode_utf16(units[at..end].iter().copied()).next().and_then(Result::ok);
                widths.push((first.is_some_and(crate::emphasis::is_marked), measured(&units[at..end], piece.font.size)));
                at = end;
            }
            let whole: f64 = widths.iter().map(|(_, width)| width).sum();
            let scale = if whole > 0.0 { g.advance / whole } else { 0.0 };
            let mut pen = 0.0;
            for (marked, width) in widths {
                let middle = pen + width * scale / 2.0;
                pen += width * scale;
                if marked {
                    centres.push(g.at + if g.rtl { g.advance - middle } else { middle });
                }
            }
        }
        for centre in centres {
            let baseline = if stands { middle + EM_MIDDLE * font.size } else { baseline };
            let text = Cmd::Text { color, font, rtl: false, text: marks.mark.clone(), at: [centre - width / 2.0, baseline], max: None, stroke: None };
            if stands {
                let turned = self.under(Some(&affine_product(&m, &[0.0, -1.0, 1.0, 0.0, centre - middle, middle + centre])));
                self.list.cmds.extend([turned, text, self.under(Some(&m))]);
            } else {
                self.list.cmds.push(text);
            }
        }
    }
    // …and those of a control's label of the painter's own making (paint/widgets.rs `label_on`), `width` wide on a line across.
    pub(super) fn mark_label(&mut self, style: &ComputedValues, font: Font, text: &str, [x, y]: [f64; 2], width: f64) {
        let Some(marks) = Marks::of(style).filter(|_| style.writing_mode.is_horizontal()) else { return };
        let Some(color) = self.color(style.resolve_color(&style.get_inherited_text().text_emphasis_color)) else { return };
        let glyphs = Glyphs { text: text.to_owned(), at: x, advance: width, rtl: false, upright: false, joins: false, cursive: false, within: None };
        self.paint_marks(&Words { x, y, width, font, marker: false, central: 0.0, marks: [0.0; 2], glyphs: vec![glyphs] }, &marks, style, color, IDENTITY);
    }
    // How far past a text its marks, its stroke and its shadows reach.
    pub(super) fn text_reach(&mut self, owner: Owner) -> f64 {
        let Some(s) = self.text_style(owner) else { return 0.0 };
        let reach = |s: &SimpleShadow| s.horizontal.px().abs().max(s.vertical.px().abs()) + 1.5 * s.blur.0.px();
        // (…a mark's box as far as twice its size from the text's)
        let marks = if Marks::of(&s).is_some() { super::drawn_em(self.arena, &s) * 2.0 * crate::emphasis::SCALE } else { 0.0 };
        marks.max(stroke_reach(&s)) + s.get_inherited_text().text_shadow.0.iter().map(|s| f64::from(reach(s))).fold(0.0, f64::max)
    }
    // What `draw` draws within `band` under `m`, as a shadow `[dx, dy]` from it: told the matrix it is then drawn under.
    fn paint_text_shadow(&mut self, color: Color, [dx, dy]: [f64; 2], blur: f64, band: [f64; 4], m: [f64; 6], draw: impl Fn(&mut Self, [f64; 6])) {
        if color.a <= 0.0 {
            return;
        }
        let map = affine_product(&self.view.map, &m);
        let blur = blur * map[0].hypot(map[1]).max(map[2].hypot(map[3]));
        let reach = 1.5 * blur + 1.0;
        let moved = affine_product(&m, &[1.0, 0.0, 0.0, 1.0, dx, dy]);
        let bounds = grown(self.bounds(band, moved), reach);
        // (…one spread so thin that none of it shows, its middle the deepest: a normal distribution's of all its ink)
        let [_, _, w, h] = self.bounds(band, moved);
        let deepest = w * h / (std::f64::consts::TAU * (blur / 2.0).powi(2));
        if self.off_frame(bounds) || deepest * color.a < 0.5 / 255.0 {
            return;
        }
        // (…the text just out of the frame casting one into it)
        let [left, top, right, bottom] = self.view.reach;
        let frame = std::mem::replace(&mut self.view.reach, [left - reach, top - reach, right + reach, bottom + reach]);
        let stencil = std::mem::replace(&mut self.stencil, true);
        let made = self.apart(bounds, |p| {
            let under = p.under(Some(&moved));
            p.list.cmds.push(under);
            draw(p, moved);
        });
        self.stencil = stencil;
        self.view.reach = frame;
        if let Some((list, rect)) = made {
            let opacity = color.a;
            let color = self.list.color(color);
            self.list.group(Group { opacity, shadow: Some((color, blur)), ..Group::of(list, rect) });
        }
    }

    // What of the `band` of a piece (`run_frame`) its line is: its font's ascent and descent about its baseline.
    pub(super) fn line_of(&mut self, owner: Owner, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
        let (over, under) = self.text_style(owner).and_then(|s| ascent(self.arena, &s)).unwrap_or((h / 2.0, h / 2.0));
        [x, y + h / 2.0 - over, w, over + under]
    }

    // What the piece of the row `r`, its text and its pen steps, is drawn as, `shift` along the line from where the flow placed it.
    pub(super) fn glyphs(&mut self, r: &[f64], text: &[u16], steps: &[f64], owner: Owner, shift: f64) -> Vec<Glyphs> {
        // The piece's text in the direction its bidi level gives it (the line put the pieces themselves in visual order),
        // drawn from its left edge whichever that is.
        let (x, width, rtl) = (r[0] + shift, r[3], r[9] != 0.0);
        let text = String::from_utf16_lossy(text);
        if text.is_empty() {
            return Vec::new();
        }
        // Condensed to the advance the FLOW reserved: the layout's figure is the one every geometry query reports, so
        // it wins where the canvas shapes the piece a little differently (it kerns; the flow sums advances).
        if steps.is_empty() {
            return vec![Glyphs { text, at: x, advance: width, rtl, upright: false, joins: true, cursive: false, within: None }];
        }
        // A piece the flow placed a character at a time — spaced, justified, tabbed, or split across faces — is
        // drawn the same way, each glyph at the pen step native measured it by, so it lands where the box says it
        // does: from its right edge leftwards where it reads right to left.
        let upright = self.upright(owner, &text);
        let cursive = |c: char| crate::unicode::is_cursive(u32::from(c));
        let mut pen = if rtl { x + width } else { x };
        let mut glyphs: Vec<Glyphs> = Vec::new();
        let mut before = -1;
        for (k, ch) in text.chars().enumerate() {
            let (adv, step) = (steps.get(3 * k).copied().unwrap_or(0.0), steps.get(3 * k + 1).copied().unwrap_or(0.0));
            let at = if rtl { pen - step } else { pen };
            pen = if rtl { at } else { pen + step };
            let stands = upright.get(k) == Some(&true);
            let rides = crate::font::rides(u32::from(ch), std::mem::replace(&mut before, i64::from(u32::from(ch))));
            match glyphs.last_mut() {
                // (…one glyph with the character before it, which has the spacing of both)
                Some(last) if rides => {
                    last.text.push(ch);
                    last.advance += adv;
                    last.at = last.at.min(at);
                }
                // (…what takes no room with the character before it: a mark on a letter, the rest of an emoji of several)
                Some(last) if adv == 0.0 && !ch.is_whitespace() => last.text.push(ch),
                // (…and a vertical line's letters lying on their side as they join, but where a spacing parts them — and those of a
                // cursive script anywhere, which none parts)
                Some(last) if last.joins && adv == step && !stands && !last.upright && (!upright.is_empty() || cursive(ch) && last.cursive) => {
                    last.text.push(ch);
                    last.advance += adv;
                    last.at = last.at.min(at);
                }
                _ => glyphs.push(Glyphs { text: ch.to_string(), at, advance: adv, rtl, upright: stands, joins: adv == step, cursive: cursive(ch), within: None }),
            }
        }
        glyphs.retain(|g| g.advance > 0.0 && !g.text.chars().all(|c| matches!(c, ' ' | '\u{a0}' | '\t')));
        // (…from left to right, each over the one before)
        if rtl {
            glyphs.reverse();
        }
        glyphs
    }
    // The glyphs of `piece` in `color`, filled or stroked as wide as `stroke`.
    fn paint_glyphs(&mut self, piece: &Words, color: usize, stroke: Option<f64>, m: [f64; 6]) {
        let &Words { y, font, marker, central, .. } = piece;
        let mut within = None;
        for &Glyphs { ref text, at, advance, rtl, upright, within: part, .. } in &piece.glyphs {
            if part != within {
                self.list.cmds.extend(within.map(|_| Cmd::Restore));
                self.list.cmds.extend(part.into_iter().flat_map(|[left, right]| [Cmd::Save, Cmd::Clip(Region::rect([left, y - 2.0 * font.size, right - left, 4.0 * font.size]))]));
                within = part;
            }
            if let Some(corners) = disclosure(text).filter(|_| marker) {
                let ring = corners.map(|(right, down)| (at + right * font.size, y + down * font.size)).to_vec();
                let rings = match stroke {
                    Some(width) => stroked(&[ring], &Pen::lettering(width)),
                    None => vec![ring],
                };
                self.list.cmds.push(Cmd::Fill(color, rings, false));
                continue;
            }
            if upright {
                let units: Vec<u16> = text.encode_utf16().collect();
                let width = crate::font::width_across(font.face, &units, font.size).unwrap_or(advance);
                // (…turned back about the middle of its em box, which is on the central baseline of the line: Firefox. Chrome
                // has its alphabetic one as far from that as the box's middle is, 7px across at 60px of Arial)
                let (cx, cy) = (at + advance / 2.0, y - central);
                let turned = self.under(Some(&affine_product(&m, &[0.0, -1.0, 1.0, 0.0, cx - cy, cy + cx])));
                let stands = Font { face: crate::font::register_upright(font.face), ..font };
                let upright = Cmd::Text { color, font: stands, rtl, text: text.clone(), at: [cx - width / 2.0, cy + EM_MIDDLE * font.size], max: None, stroke };
                self.list.cmds.extend([turned, upright, self.under(Some(&m))]);
            } else {
                self.list.cmds.push(Cmd::Text { color, font, rtl, text: text.clone(), at: [at, y], max: (advance > 0.0).then_some(advance), stroke });
            }
        }
        self.list.cmds.extend(within.map(|_| Cmd::Restore));
    }

    // Which of the characters of `text`, written in `owner`, stand upright in its line — empty for a horizontal line: none in
    // a sideways one, all of them under `text-orientation: upright`, and those of `mixed` UAX #50 says (CSS Writing Modes 4 §5.1).
    pub(super) fn upright(&mut self, owner: Owner, text: &str) -> Vec<bool> {
        let Some(style) = self.style(owner.element, owner.pseudo) else { return Vec::new() };
        let mode = style.writing_mode;
        if !mode.is_vertical() {
            return Vec::new();
        }
        text.chars().map(|c| !mode.is_sideways() && (mode.is_upright() || crate::unicode::upright_in_vertical(c))).collect()
    }

    // The boxes the text of `owner` is decorated by, the outermost first: those it is in up to the nearest that is out of
    // flow or an inline one of a formatting context of its own, into which none is propagated (§2.1) — nor into a marker
    // of `list-style-position: outside`, an inline item's too, which CSS Lists 3 §3.5 has as one inside or as a box before the
    // item's (Firefox; Chrome has the line under an inline item's number, and not under its disc), where one inside is as any
    // inline box of the item.
    pub(super) fn decorations(&mut self, owner: Owner) -> Vec<Decoration> {
        let arena = self.arena;
        let mut out = Vec::new();
        // (…nor into the ellipsis of a line: Chrome, Firefox)
        if owner.ellipsis {
            return out;
        }
        let (mut node, mut style) = (owner.node, self.style(owner.element, owner.pseudo));
        // (…a control's placeholder in the control)
        let mut within = (owner.pseudo.is_some() && owner.node == owner.element).then_some(owner.element);
        // (…the first line's own box the innermost of its block)
        let mut first_line = if owner.first_line { style.as_deref().and_then(|own| self.engine.first_line_around(self.arena, owner.node, own)) } else { None };
        while let Some(s) = style {
            let own = !s.get_text().text_decoration_line.is_empty();
            let display = arena.get(node).map(|n| s.get_box().walk_display(n.rendering_tag()));
            let apart = within.is_none()
                && (owner.pseudo == Some("marker") && node == owner.node && crate::style::primary_style(arena, owner.element).is_none_or(|item| item.get_list().list_style_position == ListStylePosition::Outside)
                    || s.get_box().clone_position().is_absolutely_positioned()
                    || s.get_box().clone_float() != Float::None
                    // (…a ruby's base is on the line all the same: its annotation is what none goes into)
                    || s.get_box().clone_display().inside() != DisplayInside::RubyBase
                        && display.is_some_and(|d| d.outside() == DisplayOutside::Inline && !matches!(d.inside(), DisplayInside::Flow | DisplayInside::Contents)));
            if let Some((_, first)) = first_line.take_if(|_| !crate::style::in_line(arena, node, &s)).filter(|(_, first)| !first.get_text().text_decoration_line.is_empty()) {
                out.push(Decoration { style: first, node });
            }
            if own {
                out.push(Decoration { style: s, node });
            }
            if apart {
                break;
            }
            let Some(next) = within.take().or_else(|| crate::geometry::flat_parent(arena, node)).filter(|&next| arena.is_element(next)) else { break };
            node = next;
            style = self.style(node, None);
        }
        out.reverse();
        out
    }
    // The baseline the lines of `decoration` go by at `piece`: its own box's (§2.1: "drawn at the same position across the
    // decorated text"), which text raised, lowered or of another size in it does not move.
    fn baseline_of(&mut self, painted: &Painted, row: usize, owner: Owner, decoration: &Decoration, piece: &Words) -> f64 {
        let r = painted.row(row);
        let turned = r[10..16] != IDENTITY;
        if decoration.node == owner.node || turned {
            return piece.y;
        }
        let shift = piece.y - r[2];
        let Some(node) = self.arena.get(decoration.node) else { return piece.y };
        if let (Some(fragments), Some((over, _))) = (crate::geometry::line_frags(self.arena, node), ascent(self.arena, &decoration.style)) {
            let border = crate::walk::used_borders(&decoration.style)[0];
            let padding = crate::geometry::edges(self.arena, decoration.node).map_or(0.0, |e| e[0]);
            let baselines = fragments.iter().filter(|f| r[0] + r[3] / 2.0 >= f[0] - 1.0 && r[0] + r[3] / 2.0 <= f[0] + f[2] + 1.0).map(|f| f[1] + border + padding + over);
            return baselines.min_by(|a, b| (a - r[2]).abs().total_cmp(&(b - r[2]).abs())).map_or(piece.y, |baseline| baseline + shift);
        }
        // (…a block's the line's: that of the text it holds itself there, if any does)
        let lines = self.baselines.get_or_insert_with(|| {
            let mut lines: FxHashMap<u64, Vec<f64>> = FxHashMap::default();
            for row in painted.rows.chunks_exact(ROW) {
                lines.entry(row[5].to_bits()).or_default().push(row[2]);
            }
            lines
        });
        let near = lines.get(&decoration.node.to_f64().to_bits()).into_iter().flatten().copied().min_by(|a, b| (a - r[2]).abs().total_cmp(&(b - r[2]).abs()));
        near.filter(|b| (b - r[2]).abs() < piece.font.size).map_or(piece.y, |baseline| baseline + shift)
    }
    // The lines a box of `style` decorates its text with that are among `which`, across the piece, by the baseline they are drawn
    // from — in their own colour, or in `over`.
    fn paint_lines(&mut self, piece: &Words, style: &ComputedValues, over: Option<AbsoluteColor>, baseline: f64, which: TextDecorationLine, skips: bool) {
        let text = style.get_text();
        if !text.text_decoration_line.intersects(which) || !(piece.width > 0.0) {
            return;
        }
        let color = over.unwrap_or_else(|| style.resolve_color(&text.text_decoration_color));
        for line in lines(self.arena, style, which) {
            let Some(color) = self.ink(line.marks.unwrap_or(color)) else { continue };
            self.paint_line(piece, color, baseline, &Line { skips: skips && line.skips, ..line });
        }
    }
    fn paint_line(&mut self, piece: &Words, color: usize, baseline: f64, line: &Line) {
        let thick = line.thickness.floor().max(1.0);
        // (…a line's top on a whole pixel, as the browsers draw it sharp)
        let whole = |y: f64| if self.view.map[1] == 0.0 { (y + self.view.map[5] + 0.5).floor() - self.view.map[5] } else { y };
        let top = whole(baseline + line.top);
        let second = whole(baseline + line.top + line.outward * (line.thickness + 1.0));
        let ([low, high], stripes) = match line.style {
            DecorationStyle::Double => ([top.min(second), top.max(second) + thick], vec![top, second]),
            DecorationStyle::Wavy => {
                let middle = baseline + line.top + line.outward * (line.thickness + 1.0);
                let reach = CREST * wave(line.thickness)[1] + line.thickness / 2.0;
                ([middle - reach, middle + reach], vec![middle])
            }
            _ => ([top, top + thick], vec![top]),
        };
        let spans = self.uncrossed(piece, line, [low, high]);
        let (from, to) = (piece.x, piece.x + piece.width);
        for at in stripes {
            match line.style {
                DecorationStyle::Dotted | DecorationStyle::Dashed => {
                    let middle = at + thick / 2.0;
                    let dashes = broken_line(&[(from, middle), (to, middle)], false, thick, line.style == DecorationStyle::Dotted, [from, middle, to - from, 0.0]);
                    let within = |[l, r]: &[f64; 2]| dashes.iter().map(|ring| super::half_plane(&super::half_plane(ring, [-1.0, 0.0, *l]), [1.0, 0.0, -r])).filter(|ring| ring.len() > 2).collect::<Vec<Ring>>();
                    let rings = if spans == [[from, to]] { dashes } else { spans.iter().flat_map(within).collect() };
                    self.list.cmds.push(Cmd::Fill(color, rings, false));
                }
                DecorationStyle::Wavy => {
                    let rings = spans.iter().flat_map(|&[l, r]| line_rings(&waves(line.thickness, from, at, [l, r]), false, line.thickness, Vec::new())).collect();
                    self.list.cmds.push(Cmd::Fill(color, rings, false));
                }
                _ => self.list.cmds.extend(spans.iter().map(|[l, r]| Cmd::FillRect(color, [*l, at, r - l, thick]))),
            }
        }
    }
    // The parts of a line across `piece`, which is between `low` and `high`, that no glyph's ink is in the way of — nor, of
    // ideographs, which stand on it (§5.2: "UAs should not skip ink of ideographs").
    fn uncrossed(&self, piece: &Words, line: &Line, [low, high]: [f64; 2]) -> Vec<[f64; 2]> {
        let (from, to) = (piece.x, piece.x + piece.width);
        if !line.skips {
            return vec![[from, to]];
        }
        let past = line.thickness.min(MOST_SKIPPED);
        let mut inks: Vec<[f64; 2]> = Vec::new();
        for g in piece.glyphs.iter().filter(|g| !g.upright && !g.text.chars().any(|c| crate::font::is_wide_char(u32::from(c)))) {
            let ink = crate::text::ink_across(&g.text, piece.font.face, piece.font.size, g.rtl, g.advance, [low - piece.y, high - piece.y]);
            inks.extend(ink.into_iter().map(|[l, r]| [g.at + l - past, g.at + r + past]));
        }
        inks.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let (mut at, mut out) = (from, Vec::new());
        for [l, r] in inks {
            if l > at {
                out.push([at, l.min(to)]);
            }
            at = at.max(r);
        }
        if at < to {
            out.push([at, to]);
        }
        out
    }
}

// How wide the line round the letters of a text of style `s` is, and how far out of them it reaches.
fn stroke_width(s: &ComputedValues) -> f64 {
    s.get_inherited_text()._webkit_text_stroke_width.to_f64_px()
}
fn stroke_reach(s: &ComputedValues) -> f64 {
    stroke_width(s) / 2.0 * LETTERING_MITER
}
// How far a line of text of style `s` reaches over and under its baseline, in whole px.
pub(super) fn ascent(arena: &RealmArena, s: &ComputedValues) -> Option<(f64, f64)> {
    let f = s.get_font();
    let size = f64::from(f.font_size.computed_size().px());
    let face = arena.faces.with(|faces| faces.laid_out(&crate::walk::face_key(f)))?.setting(s);
    Some((crate::walk::js_round(face.asc * size), crate::walk::js_round(face.desc * size)))
}
// …and how far above it the line's central baseline is, the middle of that, by which a vertical line's text is aligned.
pub(super) fn central(arena: &RealmArena, s: &ComputedValues) -> f64 {
    ascent(arena, s).map_or(0.0, |(over, under)| over - crate::font::central_ascent(over + under))
}
// The lines a box of style `s` decorates its text with that are among `which`, by the figures of its own font (§2.5, §2.8).
pub(crate) fn lines(arena: &RealmArena, s: &ComputedValues, which: TextDecorationLine) -> Vec<Line> {
    let text = s.get_text();
    let lines = text.text_decoration_line & which;
    if lines.is_empty() {
        return Vec::new();
    }
    let size = f64::from(s.get_font().font_size.computed_size().px());
    let (ascent, descent) = ascent(arena, s).unwrap_or((0.8 * size, 0.2 * size));
    let own = || {
        let face = arena.faces.with(|faces| faces.laid_out(&crate::walk::face_key(s.get_font())))?.setting(s);
        crate::text::own_underline(face.handle).map(|u| u.map(|v| v * size))
    };
    // (…a tenth of the font's size where it is `auto`, and no thinner than a pixel)
    let auto = (size / 10.0).max(1.0);
    let thickness = match &text.text_decoration_thickness {
        GenericTextDecorationLength::Auto => auto,
        GenericTextDecorationLength::FromFont => own().map_or(auto, |[_, thickness]| thickness.max(1.0)),
        GenericTextDecorationLength::LengthPercentage(lp) => f64::from(lp.resolve(Length::new(size as f32)).px()).round().max(1.0),
    };
    let inherited = s.get_inherited_text();
    let offset = match &inherited.text_underline_offset {
        GenericLengthPercentageOrAuto::Auto => None,
        GenericLengthPercentageOrAuto::LengthPercentage(lp) => Some(f64::from(lp.resolve(Length::new(size as f32)).px())),
    };
    let line = |top: f64, outward: f64, skips: bool| Line { style: text.text_decoration_style, top, thickness, outward, skips, marks: None };
    let mut out = Vec::new();
    if lines.contains(TextDecorationLine::UNDERLINE) {
        let position = inherited.text_underline_position;
        let gap = (thickness / 2.0).ceil().max(1.0);
        let top = if position.contains(TextUnderlinePosition::UNDER) || s.writing_mode.is_vertical() {
            descent + offset.unwrap_or(0.0) + if offset.is_none() { gap } else { 0.0 }
        } else if let Some([top, _]) = position.contains(TextUnderlinePosition::FROM_FONT).then(own).flatten() {
            top + offset.unwrap_or(0.0)
        } else {
            // (…a pixel or more under the letters, or where it is asked to be from the baseline)
            offset.unwrap_or(gap)
        };
        out.push(line(top, 1.0, true));
    }
    if lines.contains(TextDecorationLine::OVERLINE) {
        out.push(line(-ascent - thickness.floor(), -1.0, true));
    }
    if lines.contains(TextDecorationLine::LINE_THROUGH) {
        out.push(line(-ascent / 3.0 - thickness / 2.0, 1.0, false));
    }
    // (…the browser's own wave under a spelling or a grammar error, that heeds no other of the text's decoration properties:
    // §2.1. Its colours Chrome's; Firefox's are red and green)
    for (error, color) in [(TextDecorationLine::SPELLING_ERROR, [255, 0, 0]), (TextDecorationLine::GRAMMAR_ERROR, [192; 3])] {
        if lines.contains(error) {
            let marks = Some(AbsoluteColor::srgb_legacy(color[0], color[1], color[2], 1.0));
            out.push(Line { style: DecorationStyle::Wavy, top: 1.0, thickness: 1.0, outward: 1.0, skips: false, marks });
        }
    }
    out
}

// A wavy line's length from crest to crest and how far its curves' control points are from its middle, by its thickness
// (Chrome's, which the specification leaves to the browser).
fn wave(thickness: f64) -> [f64; 2] {
    [1.0 + 2.0 * (2.0 * thickness + 0.5).round(), 0.5 + (3.0 * thickness + 0.5).round()]
}
// …and how much of that its crests reach: the most of `3 t (1 - t) (1 - 2 t)`, the curve's height over them.
const CREST: f64 = 0.288_675;
// The points of one that starts at `from`, about `middle`, between `l` and `r`.
fn waves(thickness: f64, from: f64, middle: f64, [l, r]: [f64; 2]) -> Vec<(f64, f64)> {
    const STEPS: f64 = 16.0;
    let [length, control] = wave(thickness);
    // (…a cubic from the middle to the middle, both of its control points half way along it, one down and one up)
    let first = ((l - from) / length * STEPS).floor() as i64 - 1;
    let last = ((r - from) / length * STEPS).ceil() as i64 + 1;
    let point = |k: i64| {
        let (period, t) = (k.div_euclid(STEPS as i64) as f64, k.rem_euclid(STEPS as i64) as f64 / STEPS);
        let u = 1.0 - t;
        let x = 1.5 * u * t + t * t * t;
        (from + (period + x) * length, middle + 3.0 * control * u * t * (u - t))
    };
    let points: Vec<(f64, f64)> = (first..=last).map(point).collect();
    // (…from `l` to `r` exactly)
    let mut out = Vec::new();
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b.0 <= l || a.0 >= r || b.0 <= a.0 {
            continue;
        }
        let at = |x: f64| (x, a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0));
        if out.is_empty() {
            out.push(at(l.max(a.0)));
        }
        out.push(at(r.min(b.0)));
    }
    out
}
