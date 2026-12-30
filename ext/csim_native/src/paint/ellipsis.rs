// Where what is on a line goes past an edge of its block (`text-overflow`, CSS Overflow 4 §4.1), or its block's lines past the last
// it shows (`line-clamp`, §5.3): the pieces of the line as they show there, and its atomic inlines, as far as there is room for the
// ellipsis beside them. Painting alone: the layout has the line whole, as every other reader does, a click on what is hidden too.

use style::computed_values::text_wrap_mode::T as TextWrapMode;
use style::values::specified::text::TextOverflowSide;

use rustc_hash::FxHashMap;

use super::{CutLine, Owner, Painted, Painter, AN_ELLIPSIS, IN_PLACEHOLDER, ROW};
use crate::dom::{NodeId, RealmArena, STATE_FOCUSED};
use crate::writing_modes::WM_SIDEWAYS_LR;

// What a line that is cut ends in, and in a font with no such character (Chrome and Firefox).
const ELLIPSIS: char = '\u{2026}';
const DOTS: &str = "...";
// How far a line goes past an edge before it is past it: the layout's own rounding.
const SLACK: f64 = 0.02;
// …and one of a block scrolled, whose offsets are whole pixels.
const SCROLLED_SLACK: f64 = 1.0;

// What a line shows where it goes past its start and where it goes past its end: nothing where it is cut as it is.
type Marks<T> = [Option<T>; 2];
// …one as it is drawn: its text, its characters' pen steps in a vertical line, and how wide it is.
struct Mark {
    text: String,
    steps: Vec<f64>,
    room: f64,
}
// What an ellipsis takes the place of: a piece of text, or an atomic inline.
#[derive(Clone, Copy)]
enum Item {
    Piece(usize),
    Atomic(Option<NodeId>),
}
// A piece as it is drawn: its row, its text and its pen steps.
type Piece = (Vec<f64>, Vec<u16>, Vec<f64>);
// What the lines that are cut show: of each piece that does not show whole what does, and the ellipses, each with the inline box it is
// drawn with where that is not its block.
#[derive(Default)]
struct Cuts {
    pieces: FxHashMap<usize, Option<Piece>>,
    marks: Vec<(Piece, Option<NodeId>)>,
}

impl Painter<'_> {
    // The page's pieces as the ellipses of its lines leave them. None where it has none.
    pub(super) fn elided(&mut self, painted: &Painted) -> Option<Painted> {
        let mut cuts = Cuts::default();
        // (…what a block ends its lines in, and the last a `line-clamp` shows, asked once for all of them)
        let mut last: Option<(NodeId, Marks<String>, String)> = None;
        for line in &painted.cut_lines {
            if last.as_ref().is_none_or(|(block, ..)| *block != line.block) {
                last = Some((line.block, self.marks_of(line.block, line.rtl), self.ellipsis(line.block)));
            }
            let Some((_, [start, end], ellipsis)) = &last else { continue };
            if start.is_none() && end.is_none() && !line.clamped {
                continue;
            }
            let line = self.in_room(line);
            let [before, after] = self.goes_past(painted, &line);
            let marks = [start.as_deref().filter(|_| before), if line.clamped { Some(ellipsis.as_str()) } else { end.as_deref().filter(|_| after) }];
            if marks != [None, None] {
                self.elide(painted, &line, marks, &mut cuts);
            }
        }
        if cuts.pieces.is_empty() && cuts.marks.is_empty() {
            return None;
        }
        let mut out = Painted { first_lines: painted.first_lines.clone(), ..Painted::default() };
        for row in 0..painted.texts.len() {
            match cuts.pieces.remove(&row) {
                None => out.push_piece(painted.row(row).to_vec(), painted.texts[row].clone(), painted.steps_of(row)),
                Some(shown) => shown.into_iter().for_each(|(row, text, steps)| out.push_piece(row, text, &steps)),
            }
        }
        for ((row, text, steps), with) in cuts.marks {
            out.with.extend(with.map(|el| (out.texts.len(), el)));
            out.push_piece(row, text, &steps);
        }
        Some(out)
    }
    // The ellipsis of the lines of `block`, as its font has it.
    fn ellipsis(&mut self, block: NodeId) -> String {
        let has = self.font(Owner::of(block)).is_none_or(|font| crate::text::maps(font.face, ELLIPSIS));
        if has { ELLIPSIS.to_string() } else { DOTS.to_owned() }
    }
    // What the lines of `block` that go past its edges show there: one value at their end, and of two the first at the left edge —
    // the top one, of a vertical line — and the second at the other (§4.1; Firefox, Chrome taking one alone).
    fn marks_of(&mut self, block: NodeId, rtl: bool) -> Marks<String> {
        // (…not in a control being edited: Chrome and Firefox)
        let edited = self.arena.get(block).is_some_and(|n| n.state & STATE_FOCUSED != 0 && matches!(n.rendering_tag(), "input" | "textarea"));
        let Some(style) = self.style(block, None).filter(|style| !edited && crate::walk::clips_lines(style)) else { return [None, None] };
        let sides = &style.get_text().text_overflow;
        let mut marks = [&sides.first, &sides.second].map(|side| match side {
            TextOverflowSide::Clip => None,
            TextOverflowSide::Ellipsis => Some(self.ellipsis(block)),
            TextOverflowSide::String(text) => Some(text.0.to_string()),
        });
        if rtl && !sides.sides_are_logical {
            marks.reverse();
        }
        marks
    }
    // `line` between the edges it shows between: as far on as its block is scrolled, which reveals what it then has room for (§4.1;
    // Firefox), and as a drop-down's arrow leaves it room.
    fn in_room(&self, line: &CutLine) -> CutLine {
        let mut line = line.clone();
        let shift = crate::geometry::shift_below(self.arena, line.block);
        let own = crate::geometry::scroll_shift(self.arena, line.block);
        let scrolled = match line.mode {
            0 => shift[0] - own[0],
            WM_SIDEWAYS_LR => own[1] - shift[1],
            _ => shift[1] - own[1],
        };
        line.edges = line.edges.map(|x| x + scrolled);
        line.scrolled = scrolled != 0.0;
        if let Some([x, _, w, _]) = super::widgets::text_room(self.arena, line.block).filter(|_| line.mode == 0) {
            line.edges = [line.edges[0].max(x + shift[0]), line.edges[1].min(x + w + shift[0])];
        }
        line
    }
    // Whether what is on `line` goes past its start, and its end: a character of it, white space that would not hang there, or what
    // is round them — the padding of an inline box (Chrome and Firefox) or its margin (Chrome).
    fn goes_past(&mut self, painted: &Painted, line: &CutLine) -> [bool; 2] {
        if line.pieces.is_empty() && line.boxes.is_empty() {
            return [false; 2];
        }
        let slack = if line.scrolled { SCROLLED_SLACK } else { SLACK };
        let past = |[start, till]: [f64; 2]| [start < -slack, till > line.width() + slack];
        let mut out = past(line.along(line.content[0], line.content[1] - line.content[0]));
        for &row in &line.pieces {
            let [before, after] = past(line.span(painted, row));
            if (before || after) && (!painted.texts[row].is_empty() || self.is_unwrapped(painted, row)) {
                out = [out[0] || before, out[1] || after];
            }
        }
        out
    }
    fn is_unwrapped(&mut self, painted: &Painted, row: usize) -> bool {
        let style = self.owner(painted, row).and_then(|owner| self.text_style(owner));
        style.is_some_and(|style| style.get_inherited_text().text_wrap_mode == TextWrapMode::Nowrap)
    }
    // `line` with `marks` beside what of it leaves them room, or beside the first thing on it, which always shows.
    fn elide(&mut self, painted: &Painted, line: &CutLine, marks: Marks<&str>, cuts: &mut Cuts) {
        // From the line's start on, whichever way each of them runs.
        let pieces = line.pieces.iter().map(|&row| (Item::Piece(row), line.span(painted, row)));
        let boxes = line.boxes.iter().map(|&(node, [x, w])| (Item::Atomic(node), line.along(x, w)));
        let mut items: Vec<(Item, [f64; 2])> = pieces.chain(boxes).collect();
        items.sort_by(|(_, a), (_, b)| a[0].total_cmp(&b[0]));
        // (…on the baseline of a line of the block's own font, which in a vertical line is not what the line is aligned by)
        let style = self.style(line.block, None).filter(|style| crate::walk::central_lines(line.mode, style));
        let drop = style.map_or(0.0, |style| super::text::central(self.arena, &style));
        // (…a placeholder's in its colour)
        let drawn_in = if line.pieces.iter().any(|&row| painted.row(row)[6] == IN_PLACEHOLDER) { IN_PLACEHOLDER } else { AN_ELLIPSIS };
        let owner = Owner { ellipsis: drawn_in == AN_ELLIPSIS, pseudo: (drawn_in == IN_PLACEHOLDER).then_some("placeholder"), ..Owner::of(line.block) };
        let [mut first, last] = marks.map(|mark| self.mark(owner, mark?));
        // (…the one at the end alone where there is no room for both: Firefox)
        if let (Some(a), Some(b)) = (&first, &last) {
            first = if a.room + b.room > line.width() { None } else { first };
        }
        let from = first.as_ref().map_or(f64::NEG_INFINITY, |mark| mark.room);
        let to = last.as_ref().map_or(f64::INFINITY, |mark| (line.width() - mark.room).max(0.0));
        // How far what is left of the line goes, whether a character or a box of it is, and whether the line has ended.
        let (mut left, mut shows, mut ended): (Option<[f64; 2]>, bool, bool) = (None, false, false);
        for (item, [start, till]) in items {
            let fits = start >= from - SLACK && till <= to + SLACK;
            let first = !shows && !ended && start >= from - SLACK;
            let kept = match item {
                Item::Atomic(node) => {
                    let kept = !ended && (fits || first);
                    shows |= kept;
                    if let Some(node) = node.filter(|_| !kept) {
                        self.skipped.elide(node);
                    }
                    kept.then_some([start, till])
                }
                Item::Piece(row) if ended => {
                    cuts.pieces.insert(row, None);
                    None
                }
                Item::Piece(row) if fits => {
                    shows |= !painted.texts[row].is_empty();
                    Some([start, till])
                }
                Item::Piece(row) => {
                    let size = |own: super::Font| move |text: &[u16]| width(own.face, text, own.size);
                    let (shown, kept) = match self.owner(painted, row).and_then(|owner| self.font(owner)).map(size) {
                        // (…white space as many whole spaces as there is room for)
                        Some(size) if painted.texts[row].is_empty() => {
                            let space = size(&[0x20]);
                            let [a, b] = [((from - start) / space).ceil().max(0.0), ((to.min(till) - start) / space).floor()];
                            (None, (space > 0.0 && a <= b).then(|| [start + a * space, start + b * space]))
                        }
                        Some(size) => {
                            let (shown, kept) = line.cut(painted, row, [from - start, to - start], !shows, size).unzip();
                            shows |= shown.is_some();
                            (shown, kept.map(|kept| kept.map(|x| start + x)))
                        }
                        None => (None, None),
                    };
                    cuts.pieces.insert(row, shown);
                    kept
                }
            };
            ended |= till > to + SLACK;
            left = match (left, kept) {
                (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1].max(b[1])]),
                (a, b) => a.or(b),
            };
        }
        // (…an annotation with its base, where all of that shows: Firefox)
        for [base, over] in &line.annotated {
            if base.iter().any(|row| cuts.pieces.contains_key(row)) {
                cuts.pieces.extend(over.iter().map(|&row| (row, None)));
            }
        }
        let left = left.unwrap_or_else(|| [line.along(line.content[0], line.content[1] - line.content[0])[0].min(to).max(from).max(0.0); 2]);
        for (mark, at) in [(first, left[0] - from), (last, left[1])] {
            let Some(Mark { text, steps, room }) = mark else { continue };
            let Some(font) = self.font(owner) else { continue };
            let with = self.drawn_with(line);
            let mut x = if line.rtl { line.edges[1] - at - room } else { line.edges[0] + at };
            // (…a paragraph of the line's direction)
            for (run, rtl) in crate::bidi::visual_runs(&text, line.rtl) {
                let units: Vec<u16> = text[run.clone()].encode_utf16().collect();
                let first = text[..run.start].chars().count();
                let steps = if steps.is_empty() { Vec::new() } else { steps[3 * first..][..3 * text[run].chars().count()].to_vec() };
                let wide = room_of(font, &units, &steps);
                let mut row = vec![0.0; ROW];
                row[18] = -1.0;
                [row[0], row[2], row[3], row[5], row[6], row[9]] = [x, line.baseline + drop, wide, line.block.to_f64(), drawn_in, f64::from(u8::from(rtl))];
                row[10..16].copy_from_slice(&line.turn);
                cuts.marks.push(((row, units, steps), with));
                x += wide;
            }
        }
    }
    // The ellipsis `mark` of a line, drawn as `owner`'s.
    fn mark(&mut self, owner: Owner, mark: &str) -> Option<Mark> {
        let font = self.font(owner)?;
        let units: Vec<u16> = mark.encode_utf16().collect();
        let mut steps = Vec::new();
        // (…what stands alike together, as an emoji and its skin tone are one glyph)
        let characters: Vec<(char, bool)> = mark.chars().zip(self.upright(owner, mark)).collect();
        for alike in characters.chunk_by(|a, b| a.1 == b.1) {
            let face = if alike[0].1 { crate::font::register_upright(font.face) } else { font.face };
            let units: Vec<u16> = alike.iter().map(|&(c, _)| c).collect::<String>().encode_utf16().collect();
            steps.extend(crate::font::with_font(face, |fm| fm.pen_steps(&units, font.size, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0))?);
        }
        Some(Mark { text: mark.to_owned(), room: room_of(font, &units, &steps), steps })
    }
    // The inline box the ellipsis of `line` is drawn with, over the backgrounds of all that are on it: the last of them. None where the
    // block alone is.
    fn drawn_with(&mut self, line: &CutLine) -> Option<NodeId> {
        let mut last = None;
        for &inline in &line.inlines {
            let Some(el) = self.box_around(inline, line.block) else { continue };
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
            inner = if is_apart(self.arena, el, &style) { None } else { inner.or(Some(el)) };
            at = crate::geometry::flat_parent(self.arena, el);
        }
        inner
    }
}
// How wide a stretch of an ellipsis is, of pen steps `steps` in a vertical line.
fn room_of(font: super::Font, units: &[u16], steps: &[f64]) -> f64 {
    if steps.is_empty() { width(font.face, units, font.size) } else { steps.chunks_exact(3).map(|step| step[1]).sum() }
}
// Whether the inline box `id`, of style `s`, is painted as a layer of its own.
fn is_apart(arena: &RealmArena, id: NodeId, s: &style::properties::ComputedValues) -> bool {
    use style::computed_values::position::T as Position;
    let contains = |n| crate::walk::contains_out_of_flow(s, arena, id, n);
    s.get_box().clone_position() != Position::Static || crate::hit_test::composites_as_group(arena, id, s) || arena.get(id).is_some_and(contains)
}

impl CutLine {
    fn width(&self) -> f64 {
        self.edges[1] - self.edges[0]
    }
    // How far from the line's start what is `w` wide from `x` on is, and its end.
    fn along(&self, x: f64, w: f64) -> [f64; 2] {
        let start = if self.rtl { self.edges[1] - x - w } else { x - self.edges[0] };
        [start, start + w]
    }
    // …the piece `row`.
    fn span(&self, painted: &Painted, row: usize) -> [f64; 2] {
        let r = painted.row(row);
        self.along(r[0], r[3])
    }
    // What of the piece `row` is between `from` and `to`, from its start on, and where: whole characters, one of them at least
    // where `some`. None where that is nothing.
    fn cut(&self, painted: &Painted, row: usize, [from, to]: [f64; 2], some: bool, measure: impl Fn(&[u16]) -> f64) -> Option<(Piece, [f64; 2])> {
        let (r, text, steps) = (painted.row(row), &painted.texts[row], painted.steps_of(row));
        // (…of one that runs against its line, what is at the line's start is its end)
        let against = (r[9] != 0.0) != self.rtl;
        let among = |a: usize, b: usize| if against { text.len() - b..text.len() - a } else { a..b };
        // (…a character three figures, of a piece that has steps)
        let steps_in = |part: std::ops::Range<usize>| if steps.is_empty() { steps } else { &steps[3 * points(&text[..part.start])..3 * points(&text[..part.end])] };
        // (…how many units each of its characters is, and how wide, from the line's start on)
        let (mut characters, mut at, mut unread) = (Vec::new(), 0, steps);
        while at < text.len() {
            let end = crate::layout::cluster_end(text, at, text.len(), true);
            let character = &text[std::mem::replace(&mut at, end)..end];
            let wide = if steps.is_empty() {
                measure(character)
            } else {
                unread.split_off(..3 * points(character)).map_or(0.0, |steps| steps.chunks_exact(3).map(|step| step[1]).sum())
            };
            characters.push((character.len(), wide));
        }
        if against {
            characters.reverse();
        }
        let (mut first, mut last, mut shown) = (0, 0, [0.0; 2]);
        let mut end = 0.0;
        for (length, wide) in characters {
            end += wide;
            if first == last && shown[1] < from - SLACK {
                (first, shown) = (last + length, [end; 2]);
            } else if end <= to + SLACK || some && first == last {
                shown[1] = end;
            } else {
                break;
            }
            last += length;
        }
        if first == last {
            return None;
        }
        let mut cut = r.to_vec();
        (cut[0], cut[3]) = (if self.rtl { r[0] + r[3] - shown[1] } else { r[0] + shown[0] }, shown[1] - shown[0]);
        let units = among(first, last);
        (cut[19], cut[20]) = (r[19] + units.start as f64, r[19] + units.end as f64);
        Some(((cut, text[units].to_vec(), steps_in(among(first, last)).to_vec()), shown))
    }
}

impl Painted {
    pub(super) fn steps_of(&self, row: usize) -> &[f64] {
        let r = self.row(row);
        &self.steps[r[7] as usize..][..3 * r[8] as usize]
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
