// The text a pass that paints placed, as the painter draws it (`Painted`): each piece of a line (`layout::TextRow`) a word at a
// time, and the white space the line renders beside it (text_geometry.rs `whites_beside`), which a decoration's line goes on
// across.

use super::{CutLine, FirstLine, Painted, IN_FIRST_LINE, IN_PLACEHOLDER};
use crate::dom::{NodeId, RealmArena};
use crate::layout::{text_row_matrix, text_row_rect, Input, Laid, TextRow, DISPLAY_RUBY, ON_FIRST_LINE, TEXT_ROW_MARKS, TEXT_ROW_WM};
use crate::text_geometry::TextView;
use crate::walk;

impl Painted {
    // …of the pass that `laid` out `inputs`, whose inline boxes are `inline_nids`.
    pub(crate) fn of(arena: &RealmArena, g: &TextView, laid: &Laid, inputs: &[Input], inline_nids: &[f64]) -> Painted {
        let mut out = Painted { first_lines: first_lines_of(&laid.first_lines, inputs), ..Painted::default() };
        // (…where the pieces of each row the layout left are, and of each white space alone, asked where a line may be cut)
        let cuts = !laid.cut_lines.is_empty();
        let (mut row_at, mut white_at) = (Vec::new(), Vec::new());
        let mut alone = g.spaces.iter().peekable();
        let mut parts = Vec::new();
        for (i, r) in g.rows.iter().enumerate() {
            while let Some((_, white)) = alone.next_if(|(before, _)| *before <= i) {
                white_at.extend(cuts.then_some(out.texts.len()));
                out.push(g, white, true);
            }
            let from = out.texts.len();
            let [before, after] = arena.whites_beside(g, i);
            before.iter().for_each(|white| out.push(g, white, true));
            words(g, r, &mut parts);
            parts.drain(..).for_each(|(word, white)| out.push(g, &word, white));
            after.iter().for_each(|white| out.push(g, white, true));
            row_at.extend(cuts.then_some(from..out.texts.len()));
        }
        alone.for_each(|(_, white)| {
            white_at.extend(cuts.then_some(out.texts.len()));
            out.push(g, white, true);
        });
        for line in &laid.cut_lines {
            let Some(block) = block_of(&inputs[line.record], inputs) else { continue };
            let r = &line.room;
            // (…each by its run)
            let (inlines, atomics): (Vec<&TextRow>, Vec<&TextRow>) = line.boxes.iter().partition(|b| b[7] != 0.0);
            let at = |b: &TextRow| usize::try_from(g.run_of(b)?.font).ok();
            let node = |nid: f64| NodeId::from_i64(nid as i64).filter(|_| nid >= 0.0);
            let mut pieces: Vec<usize> = row_at.get(line.texts.clone()).unwrap_or(&[]).iter().cloned().flatten().collect();
            pieces.extend(white_at.get(line.whites.clone()).unwrap_or(&[]));
            let (mut boxes, mut annotated) = (Vec::new(), Vec::new());
            for b in atomics {
                let record = at(b).filter(|&at| at < inputs.len());
                // (…a ruby's base text of the line, as what is in no ruby is: Chrome, Firefox)
                let [base, over] = record.filter(|&at| inputs[at].display == DISPLAY_RUBY).map_or_else(Default::default, |at| ruby_pieces(g, r, at, inputs, &row_at));
                if base.is_empty() {
                    boxes.push((record.and_then(|at| node(inputs[at].nid)), [b[3], b[6]]));
                } else {
                    pieces.extend(&base);
                    annotated.push([base, over]);
                }
            }
            out.cut_lines.push(CutLine {
                block,
                pieces,
                edges: [r[3], r[3] + r[6]],
                content: [r[3] + r[1], r[3] + r[2]],
                baseline: r[5],
                boxes,
                annotated,
                inlines: inlines.into_iter().filter_map(|b| node(*inline_nids.get(at(b)?)?)).collect(),
                turn: text_row_matrix(r),
                mode: r[TEXT_ROW_WM] as u8,
                rtl: inputs[line.record].from_right(),
                clamped: line.is_clamped(),
                scrolled: false,
            });
        }
        out
    }
    // …the piece `r`, or the `white` space there: whether its owner's `::placeholder` is what it is drawn in, or what a
    // `::first-line` makes of its style, and where its characters' pen steps start in the third list and how many there are, for
    // one that cannot be drawn whole (`FontMetrics::pen_steps`): a spaced, justified or tabbed one, one whose characters a split
    // face spreads over several faces, or one of a vertical writing mode, some of whose characters may stand upright.
    fn push(&mut self, g: &TextView, r: &TextRow, white: bool) {
        let (start, end) = (r[1] as usize, r[2] as usize);
        let hyphen = !white && start == end;
        let text = match (white, hyphen) {
            (true, _) => Vec::new(),
            (_, true) => vec![u16::from(b'-')],
            _ => g.text_of(r).get(start..end).unwrap_or(&[]).to_vec(),
        };
        let from = self.steps.len();
        if let Some(run) = g.run_of(r).filter(|_| !white) {
            let by_char = run.ls != 0.0 || run.ws != 0.0 || r[7] != 0.0 || text.contains(&0x09) || r[TEXT_ROW_WM] != 0.0;
            let steps = crate::font::with_font(run.font, |fm| (by_char || fm.splits(&text)).then(|| fm.pen_steps(&text, run.size, run.ls, run.ws, r[7], r[8], run.tab_px, run.tab_min)));
            self.steps.extend(steps.flatten().unwrap_or_default());
        }
        let steps = (self.steps.len() - from) / 3;
        let mark = walk::mark_of(g.marks, r[0] as usize);
        let at = if hyphen { start.saturating_sub(1) } else { start } as u32;
        let owner = mark.and_then(|m| m.owners.iter().rev().find(|&&(o, _)| o <= at)).map_or(-1.0, |&(_, nid)| nid);
        let drawn_in = match mark {
            Some(m) if m.placeholder => IN_PLACEHOLDER,
            _ if r[10] as u8 & ON_FIRST_LINE != 0 => IN_FIRST_LINE,
            _ => 0.0,
        };
        // (…a hyphen with the character before it, and the white space that collapses to one with the first of it)
        let run = r[0] as usize;
        let collapsed = white && !g.preserves(run);
        let places = [if hyphen { start.saturating_sub(1) } else { start }, if collapsed { end.min(start + 1) } else { end }];
        let [a, b, c, d, e, f] = text_row_matrix(r);
        self.rows.extend([r[3], r[4], r[5] - mark.map_or(0.0, |m| m.shift_of(r)), r[6], r[7], owner, drawn_in, from as f64, steps as f64, r[13] % 2.0, a, b, c, d, e, f, r[TEXT_ROW_MARKS], r[TEXT_ROW_MARKS + 1], run as f64, places[0] as f64, places[1] as f64]);
        self.texts.push(text);
    }
}

// The piece `r` in `parts`, a word each and the white space between them (…each with whether it is that): one the line made of
// several across plain spaces (layout.rs, which keeps one row for them) split back at its spaces, each part where the pen over
// the run's text puts it — the flow's own advance, the figure a painter condenses a word to.
fn words(g: &TextView, r: &TextRow, parts: &mut Vec<(TextRow, bool)>) {
    let (start, end) = (r[1] as usize, r[2] as usize);
    let piece = g.text_of(r).get(start..end).unwrap_or(&[]);
    let is_space = |u: u32| matches!(u, 0x20 | 0x09);
    let steps = piece
        .iter()
        .any(|&u| is_space(u32::from(u)))
        .then(|| g.run_of(r).and_then(|run| crate::font::with_font(run.font, |fm| fm.pen_steps(piece, run.size, run.ls, run.ws, r[7], r[8], run.tab_px, run.tab_min))))
        .flatten();
    let Some(steps) = steps else {
        parts.push((*r, false));
        return;
    };
    // (…walking its code points: a part from its first unit on, its width the steps over it — from the piece's right edge in a
    // right-to-left one)
    let (mut pen, mut unit) = (0.0, start);
    for (k, cp) in crate::font::code_points(piece).enumerate() {
        let step = steps.get(k * 3 + 1).copied().unwrap_or(0.0);
        let next = unit + if cp > 0xFFFF { 2 } else { 1 };
        match parts.last_mut().filter(|(_, white)| *white == is_space(cp)) {
            Some((part, _)) => (part[2], part[6]) = (next as f64, part[6] + step),
            None => {
                let mut part = *r;
                [part[1], part[2], part[3], part[6], part[8]] = [unit as f64, next as f64, pen, step, r[8] + pen];
                parts.push((part, is_space(cp)));
            }
        }
        (pen, unit) = (pen + step, next);
    }
    for (part, _) in parts {
        part[3] = r[3] + if r[13] % 2.0 == 1.0 { r[6] - part[3] - part[6] } else { part[3] };
    }
}

// The element whose block the record `n` is, or is an anonymous one in.
fn block_of(n: &Input, inputs: &[Input]) -> Option<NodeId> {
    std::iter::successors(Some(n), |n| inputs.get(n.parent as usize)).find(|n| n.nid >= 0.0).and_then(|n| NodeId::from_i64(n.nid as i64))
}
// The pieces of the ruby of record `at` on the line of the room `room`, where each row's are in `row_at`: its base's, on the line's
// baseline, and its annotations'. (None in a vertical line, whose figures are not the ruby's.)
fn ruby_pieces(g: &TextView, room: &TextRow, at: usize, inputs: &[Input], row_at: &[std::ops::Range<usize>]) -> [Vec<usize>; 2] {
    let mut out: [Vec<usize>; 2] = Default::default();
    let within = inputs[at + 1..].iter().take_while(|n| n.parent >= at as i32).filter(|n| n.run_count > 0);
    let runs = within.map(|n| n.run_start..n.run_start + n.run_count).reduce(|a, b| a.start.min(b.start)..a.end.max(b.end));
    let Some(runs) = runs.filter(|_| room[TEXT_ROW_WM] == 0.0) else { return out };
    for (r, pieces) in g.rows.iter().zip(row_at).filter(|(r, _)| runs.contains(&(r[0] as i32))) {
        out[usize::from((r[5] - room[5]).abs() > 0.5)].extend(pieces.clone());
    }
    out
}
// The first lines a `::first-line` styles (`layout::Laid::first_lines`, in the records' order): the block of each the one whose
// record has its run, or is around the anonymous one that has. (None of a base or an annotation of a ruby, on the line of that.)
fn first_lines_of(rows: &[TextRow], inputs: &[Input]) -> Vec<FirstLine> {
    let mut rows = rows.iter().peekable();
    let mut out = Vec::new();
    for n in inputs.iter().filter(|n| n.first_line) {
        let Some(r) = rows.next_if(|r| (n.run_start..n.run_start + n.run_count).contains(&(r[0] as i32))) else { continue };
        if inputs.get(n.parent as usize).is_some_and(|around| around.display == DISPLAY_RUBY) {
            continue;
        }
        out.extend(block_of(n, inputs).map(|block| FirstLine {
            block,
            rect: text_row_rect(r, [r[3], r[4], r[6], r[9]]),
        }));
    }
    out
}
