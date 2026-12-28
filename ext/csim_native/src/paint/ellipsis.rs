// Where a line's text goes past the end of its block (`text-overflow`, CSS Overflow 4 §4.1), or its block's lines past the last
// it shows (`line-clamp`, §5.3): the pieces of the line as they show there, up to the last character with room for the ellipsis
// after it. Painting alone: the layout has the text whole, as every other reader does.

use style::computed_values::overflow_x::T as Overflow;
use style::computed_values::text_wrap_mode::T as TextWrapMode;
use style::values::specified::text::TextOverflowSide;

use super::{CutLine, Owner, Painted, Painter, AN_ELLIPSIS, IN_PLACEHOLDER, ROW};
use crate::dom::{NodeId, STATE_FOCUSED};

const ELLIPSIS: &str = "\u{2026}";
// How far a line goes past the end before it is past it: the layout's own rounding.
const SLACK: f64 = 0.02;
// …and one of a block scrolled, whose offsets are whole pixels.
const SCROLLED_SLACK: f64 = 1.0;

impl Painter<'_> {
    // The page's pieces as the ellipses of its lines leave them. None where it has none.
    pub(super) fn elided(&mut self, painted: &Painted) -> Option<Painted> {
        let mut out: Option<Painted> = None;
        let mut at = 0;
        // (…what a block ends its lines in, asked once for all of them)
        let mut last: Option<(NodeId, Option<String>)> = None;
        for line in &painted.cut_lines {
            if last.as_ref().is_none_or(|(block, _)| *block != line.block) {
                last = Some((line.block, self.mark_of(line.block)));
            }
            let mark = last.as_ref().and_then(|(_, mark)| mark.as_deref());
            if mark.is_none() && !line.clamped {
                continue;
            }
            let line = self.in_room(line);
            let Some(mark) = (if line.clamped { Some(ELLIPSIS) } else { mark.filter(|_| self.goes_past(painted, &line)) }) else { continue };
            let out = out.get_or_insert_with(|| Painted { first_lines: painted.first_lines.clone(), ..Painted::default() });
            (at..line.pieces.start).for_each(|row| out.copy(painted, row));
            self.elide(painted, &line, mark, out);
            at = line.pieces.end;
        }
        let mut out = out?;
        (at..painted.texts.len()).for_each(|row| out.copy(painted, row));
        Some(out)
    }
    // What the lines of `block` that go past its end show there: none where they are cut as they are.
    fn mark_of(&mut self, block: NodeId) -> Option<String> {
        let style = self.style(block, None)?;
        // (…not in a control being edited: Chrome and Firefox)
        let edited = self.arena.get(block).is_some_and(|n| n.state & STATE_FOCUSED != 0 && matches!(n.rendering_tag(), "input" | "textarea"));
        match &style.get_text().text_overflow.second {
            _ if edited || style.get_box().overflow_x == Overflow::Visible => None,
            TextOverflowSide::Clip => None,
            TextOverflowSide::Ellipsis => Some(ELLIPSIS.to_owned()),
            TextOverflowSide::String(text) => Some(text.0.to_string()),
        }
    }
    // `line` between the edges it shows between: as far on as its block is scrolled, which reveals what it then has room for (§4.1;
    // Firefox), and as a drop-down's arrow leaves it room.
    fn in_room(&self, line: &CutLine) -> CutLine {
        let mut line = line.clone();
        let [shift, _] = crate::geometry::shift_below(self.arena, line.block);
        let scrolled = shift - crate::geometry::scroll_shift(self.arena, line.block)[0];
        line.edges = line.edges.map(|x| x + scrolled);
        line.scrolled = scrolled != 0.0;
        if let Some([x, _, w, _]) = super::widgets::text_room(self.arena, line.block) {
            line.edges = [line.edges[0].max(x + shift), line.edges[1].min(x + w + shift)];
        }
        line
    }
    // Whether what is on `line` goes past its end: a character of it, or white space that would not hang there.
    fn goes_past(&mut self, painted: &Painted, line: &CutLine) -> bool {
        let end = line.width() + if line.scrolled { SCROLLED_SLACK } else { SLACK };
        line.pieces.clone().any(|row| line.span(painted, row).1 > end && (!painted.texts[row].is_empty() || self.is_unwrapped(painted, row)))
    }
    fn is_unwrapped(&mut self, painted: &Painted, row: usize) -> bool {
        let style = self.owner(painted, row).and_then(|owner| self.text_style(owner));
        style.is_some_and(|style| style.get_inherited_text().text_wrap_mode == TextWrapMode::Nowrap)
    }
    // The pieces of `line` with `mark` where they leave room for it, or after the first thing on it, which always shows.
    fn elide(&mut self, painted: &Painted, line: &CutLine, mark: &str, out: &mut Painted) {
        // From the line's start on, whichever way each of them runs.
        let mut rows: Vec<usize> = line.pieces.clone().collect();
        rows.sort_by(|&a, &b| line.span(painted, a).0.total_cmp(&line.span(painted, b).0));
        let units: Vec<u16> = mark.encode_utf16().collect();
        // (…a placeholder's in its colour)
        let drawn_in = if rows.iter().any(|&row| painted.row(row)[6] == IN_PLACEHOLDER) { IN_PLACEHOLDER } else { AN_ELLIPSIS };
        let mut mark = vec![0.0; ROW];
        [mark[2], mark[5], mark[6], mark[9], mark[10], mark[13]] = [line.baseline, line.block.to_f64(), drawn_in, f64::from(u8::from(line.rtl)), 1.0, 1.0];
        let owner = Owner { ellipsis: drawn_in == AN_ELLIPSIS, pseudo: (drawn_in == IN_PLACEHOLDER).then_some("placeholder"), ..Owner::of(line.block) };
        let Some(font) = self.font(owner) else { return };
        let room = width(font.face, &units, font.size);
        let limit = (line.width() - room).max(0.0);
        let (mut end, mut none_yet, mut cut) = (0.0f64, !line.begun, false);
        let mut shows = false;
        for row in rows {
            let (start, till) = line.span(painted, row);
            if till <= limit + SLACK {
                out.copy(painted, row);
                if !painted.texts[row].is_empty() {
                    (none_yet, shows) = (false, true);
                }
                end = end.max(till);
                continue;
            }
            cut = true;
            // (…as far as there is room, where nothing of it has any, or after the box that is first on the line)
            end = end.max(if line.begun && !shows { start } else { start.min(limit) });
            if painted.texts[row].is_empty() {
                // (…white space as many whole spaces as there is room for)
                let space = self.owner(painted, row).and_then(|owner| self.font(owner)).map_or(0.0, |own| width(own.face, &[0x20], own.size));
                if space > 0.0 {
                    end = end.max(start + ((limit - start).max(0.0) / space).floor() * space);
                }
            } else if let Some(own) = self.owner(painted, row).and_then(|owner| self.font(owner)) {
                if let Some(shown) = line.cut(painted, row, limit - start, none_yet, |text| width(own.face, text, own.size), out) {
                    end = end.max(start + shown);
                }
            }
            break;
        }
        // (…after all that is on it, where that is no text)
        if !cut {
            let [left, right] = [line.content[0] - line.edges[0], line.edges[1] - line.content[1]];
            end = end.max((line.width() - if line.rtl { left } else { right }).min(limit));
        }
        if units.is_empty() {
            return;
        }
        (mark[0], mark[3]) = (if line.rtl { line.edges[1] - end - room } else { line.edges[0] + end }, room);
        out.with.extend(self.drawn_with(painted, line).map(|el| (out.texts.len(), el)));
        out.push_piece(mark, units, &[]);
    }
    // The inline box the ellipsis of `line` is drawn with, over the backgrounds of all that have text on it: the last of them. None
    // where the block alone does.
    fn drawn_with(&mut self, painted: &Painted, line: &CutLine) -> Option<NodeId> {
        let mut last = None;
        for row in line.pieces.clone() {
            let Some(el) = self.owner(painted, row).and_then(|owner| self.box_around(owner.node, line.block)) else { continue };
            if last.is_none_or(|last| self.arena.tree_order(last, el).is_some_and(std::cmp::Ordering::is_lt)) {
                last = Some(el);
            }
        }
        last
    }
    // The innermost inline box round `node` in a line of `block`, but for one in a layer of its own, which is over the ellipsis
    // (Chrome and Firefox). None for the block itself.
    fn box_around(&self, node: NodeId, block: NodeId) -> Option<NodeId> {
        let mut inner = None;
        let mut at = Some(node);
        while let Some(el) = at.filter(|&el| el != block) {
            let style = crate::geometry::box_style(self.arena, el)?;
            inner = if is_apart(&style) { None } else { inner.or(Some(el)) };
            at = crate::geometry::flat_parent(self.arena, el);
        }
        inner
    }
}
// Whether an inline box of style `s` is painted as a layer of its own.
fn is_apart(s: &style::properties::ComputedValues) -> bool {
    use style::computed_values::{isolation::T as Isolation, mix_blend_mode::T as MixBlendMode, position::T as Position};
    let effects = s.get_effects();
    s.get_box().clone_position() != Position::Static || effects.opacity < 1.0 || !effects.filter.0.is_empty() || effects.mix_blend_mode != MixBlendMode::Normal || s.get_box().isolation == Isolation::Isolate
}

impl CutLine {
    fn width(&self) -> f64 {
        self.edges[1] - self.edges[0]
    }
    // How far from the line's start the piece `row` is, and its end.
    fn span(&self, painted: &Painted, row: usize) -> (f64, f64) {
        let r = painted.row(row);
        let start = if self.rtl { self.edges[1] - r[0] - r[3] } else { r[0] - self.edges[0] };
        (start, start + r[3])
    }
    // What of the piece `row` there is `room` for, in `out`, and how wide it is: whole characters from its line's start on, one of
    // them at least where `some`. None where that is nothing.
    fn cut(&self, painted: &Painted, row: usize, room: f64, some: bool, measure: impl Fn(&[u16]) -> f64, out: &mut Painted) -> Option<f64> {
        let (r, text, steps) = (painted.row(row), &painted.texts[row], painted.steps_of(row));
        // (…of one that runs against its line, what is at the line's start is its end)
        let against = (r[9] != 0.0) != self.rtl;
        let among = |kept: usize| if against { text.len() - kept..text.len() } else { 0..kept };
        // (…a character three figures, of a piece that has steps)
        let steps_in = |part: std::ops::Range<usize>| if steps.is_empty() { steps } else { &steps[3 * points(&text[..part.start])..3 * points(&text[..part.end])] };
        // (…how many units each of its characters is, from the line's start on)
        let mut ends = Vec::new();
        while ends.last().is_none_or(|&end| end < text.len()) {
            ends.push(crate::layout::cluster_end(text, ends.last().copied().unwrap_or(0), text.len(), true));
        }
        let mut lengths: Vec<usize> = ends.iter().scan(0, |from, &end| Some(end - std::mem::replace(from, end))).collect();
        if against {
            lengths.reverse();
        }
        let (mut kept, mut shown) = (0, 0.0);
        for length in lengths {
            let part = among(kept + length);
            let advance = if steps.is_empty() { measure(&text[part]) } else { steps_in(part).chunks_exact(3).map(|step| step[1]).sum() };
            if advance > room + SLACK && !(some && kept == 0) {
                break;
            }
            (kept, shown) = (kept + length, advance);
        }
        if kept == 0 {
            return None;
        }
        let mut cut = r.to_vec();
        (cut[0], cut[3]) = (if self.rtl { r[0] + r[3] - shown } else { r[0] }, shown);
        out.push_piece(cut, text[among(kept)].to_vec(), steps_in(among(kept)));
        Some(shown)
    }
}

impl Painted {
    fn steps_of(&self, row: usize) -> &[f64] {
        let r = self.row(row);
        &self.steps[r[7] as usize..][..3 * r[8] as usize]
    }
    // The piece `row` of `other`, as it is.
    fn copy(&mut self, other: &Painted, row: usize) {
        self.push_piece(other.row(row).to_vec(), other.texts[row].clone(), other.steps_of(row));
    }
    fn push_piece(&mut self, mut row: Vec<f64>, text: Vec<u16>, steps: &[f64]) {
        debug_assert_eq!(row.len(), ROW);
        (row[7], row[8]) = (self.steps.len() as f64, (steps.len() / 3) as f64);
        self.steps.extend_from_slice(steps);
        self.rows.append(&mut row);
        self.texts.push(text);
    }
}

fn width(face: i32, text: &[u16], size: f64) -> f64 {
    crate::font::with_font(face, |m| m.measure_run(text, size, 0.0, 0.0, 0.0, 0.0, 0.0)).unwrap_or(0.0)
}
fn points(text: &[u16]) -> usize {
    crate::font::code_points(text).count()
}
