// What of a table is not one box's to draw: the background of a row, a column or a group of either, which shows in the
// table's cells and nowhere between them (CSS 2.1 §17.5.1), and the borders of a table that collapses them, each edge of
// its grid drawn once, in the border that wins it (§17.6.2.1).

use std::collections::BTreeMap;

use rustc_hash::FxHashMap;
use style::computed_values::border_collapse::T as BorderCollapse;
use style::properties::ComputedValues;
use style::values::specified::box_::DisplayInside;
use style::values::specified::BorderStyle;

use super::borders::Sides;
use super::edges::{snapped, Piece, Rounded};
use super::{affine_product, Painter, IDENTITY};
use crate::canvas_state::Color;
use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeId, RealmArena};
use crate::geometry::{box_children, box_style, laid, laid_frags, laid_out_box};
use crate::walk::{Side, WalkDisplay};

// What a box is of a table: the table, a row or a row group, a column or a column group, or a cell.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Table,
    Rows,
    Columns,
    Cell,
}
fn part(arena: &RealmArena, el: NodeId, s: &ComputedValues) -> Option<Part> {
    Some(match s.get_box().walk_display(arena.get(el)?.rendering_tag()).inside() {
        DisplayInside::Table => Part::Table,
        DisplayInside::TableRow | DisplayInside::TableRowGroup | DisplayInside::TableHeaderGroup | DisplayInside::TableFooterGroup => Part::Rows,
        DisplayInside::TableColumn | DisplayInside::TableColumnGroup => Part::Columns,
        DisplayInside::TableCell => Part::Cell,
        _ => return None,
    })
}
fn collapses(s: &ComputedValues) -> bool {
    s.get_inherited_table().border_collapse == BorderCollapse::Collapse
}
// The table a part of one is in: none for one in a table of no element.
fn table_of(arena: &RealmArena, el: NodeId) -> Option<NodeId> {
    let mut at = crate::hit_test::box_parent(arena, el)?;
    loop {
        match part(arena, at, &*box_style(arena, at)?)? {
            Part::Table => return Some(at),
            Part::Cell => return None,
            _ => at = crate::hit_test::box_parent(arena, at)?,
        }
    }
}

// Whether `el`, of style `s`, is a table whose cells share their borders, which `paint_collapsed` draws.
pub(super) fn is_collapsing(arena: &RealmArena, el: NodeId, s: &ComputedValues) -> bool {
    collapses(s) && part(arena, el, s) == Some(Part::Table)
}
// Whether a box draws its own borders: a row, a column and a group of either have none but in a table that collapses them,
// and there they are the table's to draw, with its cells' and its own.
pub(super) fn owns_borders(arena: &RealmArena, el: NodeId, s: &ComputedValues) -> bool {
    match part(arena, el, s) {
        None => true,
        Some(Part::Table) => !collapses(s),
        Some(Part::Cell) => !collapses(s) || !table_of(arena, el).and_then(|table| box_style(arena, table)).is_some_and(|s| collapses(&s)),
        Some(Part::Rows | Part::Columns) => false,
    }
}

// The cells under `el`, a table or a part of one, each with its box; the flag set where some of its rows hold content in no
// cell of an element's own.
fn cells_under(arena: &RealmArena, el: NodeId, out: &mut Vec<(NodeId, [f64; 4])>, bare: &mut bool) {
    for child in box_children(arena, el) {
        let Some(s) = box_style(arena, child) else { continue };
        match part(arena, child, &s) {
            Some(Part::Cell) => out.extend(laid_out_box(arena, child).map(|r| (child, r))),
            Some(Part::Rows) => on_deep_stack(|| cells_under(arena, child, out, bare)),
            Some(Part::Columns) => {}
            _ => *bare = true,
        }
    }
}

// The pieces the background of a row, a column or a group, `el` of the box `rect`, shows in: its cells, placed in its own
// box whole (§17.5.1), if any is. None for any other box, and for one of stray content, whose cells are no element's.
pub(super) fn cell_pieces(arena: &RealmArena, el: NodeId, s: &ComputedValues, rect: [f64; 4], map: &[f64; 6]) -> Option<Vec<Piece>> {
    let (mut cells, mut bare) = (Vec::new(), false);
    match part(arena, el, s)? {
        Part::Rows => cells_under(arena, el, &mut cells, &mut bare),
        Part::Columns => {
            cells_under(arena, table_of(arena, el)?, &mut cells, &mut bare);
            // (…those that start in it)
            let rtl = !s.writing_mode.is_bidi_ltr();
            let inside = |at: f64| at > rect[0] - 0.01 && at < rect[0] + rect[2] + 0.01;
            cells.retain(|(_, [x, _, w, _])| inside(if rtl { x + w - 0.1 } else { x + 0.1 }));
        }
        _ => return None,
    }
    if bare {
        return None;
    }
    let snap = |r: [f64; 4]| if map[..4] == IDENTITY[..4] { snapped(r, [map[4], map[5]]) } else { r };
    let whole = snap(rect);
    // (…inside the cell's own corners)
    let edge = |cell: NodeId, r: [f64; 4]| box_style(arena, cell).map_or(Rounded::square(r), |s| Piece::unbroken(&s, r, [0.0; 4], [0.0; 4]).edge);
    Some(cells.into_iter().map(|(cell, r)| Piece { edge: edge(cell, snap(r)), whole, ..Piece::unbroken(s, whole, [0.0; 4], [0.0; 4]) }).collect())
}

// Piece `k` of `el` where the page's scrolling carried it.
fn client_piece(arena: &RealmArena, el: NodeId, k: usize) -> Option<[f64; 4]> {
    let node = arena.get(el)?;
    let (b, whole) = (laid(arena, node)?, laid_out_box(arena, el)?);
    let [x, y, w, h] = *laid_frags(arena, node)?.get(k)?;
    Some([x - b.x + whole[0], y - b.y + whole[1], w, h])
}
// What of `el`, of the box `whole`, is in `piece` of its table: its own pieces there, or it — all of it where the table is
// in one.
fn parts_within(arena: &RealmArena, el: NodeId, whole: [f64; 4], piece: Option<[f64; 4]>) -> Vec<[f64; 4]> {
    let Some([left, top, w, h]) = piece else { return vec![whole] };
    let own = arena.get(el).and_then(|n| laid_frags(arena, n)).map_or(0, |pieces| pieces.len());
    let rects = if own == 0 { vec![whole] } else { (0..own).filter_map(|k| client_piece(arena, el, k)).collect() };
    rects.into_iter().filter(|r| {
        let [x, y] = [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0];
        x >= left && x <= left + w && y >= top && y <= top + h
    }).collect()
}

// A border that would be drawn on an edge of the grid.
#[derive(Clone, PartialEq)]
struct Border {
    width: f64,
    style: BorderStyle,
    color: Color,
}
impl Border {
    // Whether it wins an edge over one that comes before it: "narrow borders are discarded in favor of wider ones", then "in
    // this order: 'double', 'solid', 'dashed', 'dotted', 'ridge', 'outset', 'groove', and the lowest: 'inset'"; one like it
    // does not, the cells coming before the rows, and so on out to the table, and the first of each before the next.
    fn beats(&self, other: &Border) -> bool {
        let rank = |s: BorderStyle| match s {
            BorderStyle::Double => 8,
            BorderStyle::Solid => 7,
            BorderStyle::Dashed => 6,
            BorderStyle::Dotted => 5,
            BorderStyle::Ridge => 4,
            BorderStyle::Outset => 3,
            BorderStyle::Groove => 2,
            BorderStyle::Inset => 1,
            BorderStyle::None | BorderStyle::Hidden => 0,
        };
        (self.width, rank(self.style)) > (other.width, rank(other.style))
    }
    // …as it is drawn: "inset" as "ridge" and "outset" as "groove" (§17.6.3).
    fn drawn(mut self) -> Border {
        self.style = match self.style {
            BorderStyle::Inset => BorderStyle::Ridge,
            BorderStyle::Outset => BorderStyle::Groove,
            style => style,
        };
        self
    }
}
fn borders_of(s: &ComputedValues) -> [Border; 4] {
    let b = s.get_border();
    let [top, right, bottom, left] = crate::walk::used_borders(s);
    let border = |width, style, color| Border { width, style, color: Color::of(s.resolve_color(color)) };
    [
        border(top, b.border_top_style, &b.border_top_color),
        border(right, b.border_right_style, &b.border_right_color),
        border(bottom, b.border_bottom_style, &b.border_bottom_color),
        border(left, b.border_left_style, &b.border_left_color),
    ]
}

// A line of the grid: the sides of boxes that lie on it, each from where to where along it, those of the cells first; and
// where the cells lie that span it.
#[derive(Default)]
struct Line {
    sides: Vec<([i64; 2], Border)>,
    spanned: Vec<[i64; 2]>,
}
impl Line {
    // The borders to draw along it, one for each run of edges won by borders alike.
    fn won(&self) -> Vec<([i64; 2], Border)> {
        let mut stops: Vec<i64> = self.sides.iter().map(|(span, _)| span).chain(&self.spanned).flatten().copied().collect();
        stops.sort_unstable();
        stops.dedup();
        let mut winners: Vec<Option<&Border>> = vec![None; stops.len().saturating_sub(1)];
        let edges = |[from, to]: &[i64; 2]| stops.partition_point(|s| s < from)..stops.partition_point(|s| s < to);
        // (…a row's side inside a cell that spans it and the next is no edge; one where a short row has no cell is)
        let mut inside = vec![false; winners.len()];
        self.spanned.iter().for_each(|span| inside[edges(span)].fill(true));
        for (span, border) in &self.sides {
            for k in edges(span).filter(|&k| !inside[k]) {
                let winner = &mut winners[k];
                match winner {
                    None => *winner = Some(border),
                    Some(held) if held.style != BorderStyle::Hidden && (border.style == BorderStyle::Hidden || border.beats(held)) => *winner = Some(border),
                    _ => {}
                }
            }
        }
        let mut out: Vec<([i64; 2], Border)> = Vec::new();
        for (k, border) in winners.into_iter().enumerate() {
            let Some(border) = border.filter(|b| b.width > 0.0) else { continue };
            match out.last_mut() {
                Some((span, last)) if span[1] == stops[k] && last == border => span[1] = stops[k + 1],
                _ => out.push(([stops[k], stops[k + 1]], border.clone())),
            }
        }
        out
    }
}

impl Painter<'_> {
    // The borders of a table that collapses them, over the backgrounds of its cells: each half on either side of an edge.
    pub(super) fn paint_collapsed(&mut self, table: NodeId) {
        let arena = self.arena;
        let Some(s) = self.style(table, None).filter(|s| super::visible(s)) else { return };
        if self.skipped.node(arena, table) {
            return;
        }
        let borders = borders_of(&s);
        let Some(pieces) = arena.get(table).and_then(|n| laid_frags(arena, n)).map(|pieces| pieces.len()) else {
            return self.paint_grid(table, borders, None);
        };
        // (…a grid of its own in each piece of one broken over columns, with no border of the table's at a break: `slice`, CSS
        // Fragmentation 3 §5.4)
        let [start, end, ..] = crate::walk::flow_sides(&s).map(|side| match side {
            Side::Top => 0,
            Side::Right => 1,
            Side::Bottom => 2,
            Side::Left => 3,
        });
        for k in 0..pieces {
            let mut borders = borders.clone();
            if k > 0 {
                borders[start].width = 0.0;
            }
            if k + 1 < pieces {
                borders[end].width = 0.0;
            }
            self.paint_grid(table, borders, client_piece(arena, table, k));
        }
    }
    // …the lines of the part of it in `piece`, or of all of it, `borders` the table's own.
    fn paint_grid(&mut self, table: NodeId, borders: [Border; 4], piece: Option<[f64; 4]>) {
        let arena = self.arena;
        let (mut cells, mut bare) = (Vec::new(), false);
        cells_under(arena, table, &mut cells, &mut bare);
        let within = |el: NodeId, whole: [f64; 4]| parts_within(arena, el, whole, piece);
        let cells: Vec<(NodeId, [f64; 4])> = cells.into_iter().flat_map(|(cell, r)| within(cell, r).into_iter().map(move |r| (cell, r))).collect();
        let Some(grid) = cells.iter().map(|c| c.1).reduce(super::around) else { return };
        // The boxes whose borders meet, the cells first and the table last.
        let mut boxes: Vec<([f64; 4], [Border; 4])> = cells.iter().filter_map(|&(cell, r)| Some((r, borders_of(&*box_style(arena, cell)?)))).collect();
        let mut outer = Vec::new();
        self.parts_of(table, piece, &mut outer);
        outer.sort_by_key(|&(rank, ..)| rank);
        boxes.extend(outer.into_iter().map(|(_, r, borders)| (r, borders)));
        boxes.push((grid, borders));

        // Its lines, by where they are, in 64ths of a pixel.
        let units = |v: f64| (v * 64.0).round() as i64;
        let mut lines: [BTreeMap<i64, Line>; 2] = Default::default();
        for ([x, y, w, h], [top, right, bottom, left]) in boxes {
            let (across, down) = ([units(x), units(x + w)], [units(y), units(y + h)]);
            for (axis, at, span, border) in [(0, down[0], across, top), (1, across[1], down, right), (0, down[1], across, bottom), (1, across[0], down, left)] {
                lines[axis].entry(at).or_default().sides.push((span, border));
            }
        }
        for (_, [x, y, w, h]) in cells {
            let (across, down) = ([units(x), units(x + w)], [units(y), units(y + h)]);
            for (axis, [near, far], span) in [(0, down, across), (1, across, down)] {
                for (_, line) in lines[axis].range_mut(near + 1..far.max(near + 1)) {
                    line.spanned.push(span);
                }
            }
        }
        let mut drawn: Vec<(usize, i64, [i64; 2], Border)> = Vec::new();
        for (axis, lines) in lines.iter().enumerate() {
            drawn.extend(lines.iter().flat_map(|(&at, line)| line.won().into_iter().map(move |(span, border)| (axis, at, span, border.drawn()))));
        }
        // How wide the widest of the lines at a corner of the grid is, across each axis: how far the others run on into it.
        let mut corners: FxHashMap<(usize, i64, i64), f64> = FxHashMap::default();
        for (axis, at, span, border) in &drawn {
            for end in span {
                let widest = corners.entry((*axis, *end, *at)).or_default();
                *widest = widest.max(border.width);
            }
        }
        // (…the wider over the narrower)
        drawn.sort_by(|a, b| a.3.width.total_cmp(&b.3.width).then((a.0, a.1, a.2).cmp(&(b.0, b.1, b.2))));

        let Some((_, m)) = self.inked_frame(table, 0.0) else { return };
        let map = m.map_or(self.view.map, |m| affine_product(&self.view.map, &m));
        let upright = map[..4] == IDENTITY[..4];
        let px = |v: i64| v as f64 / 64.0;
        self.clipped(table, m, false, |p| {
            for (axis, at, [from, to], border) in drawn {
                let run_on = |end: i64| corners.get(&(1 - axis, at, end)).map_or(0.0, |w| w / 2.0);
                // (…from a whole pixel, the odd one of an odd width before the line)
                let near = |v: f64, k: usize| if upright { (v + map[4 + k]).round() - map[4 + k] } else { v };
                let start = near(px(at) - border.width / 2.0, 1 - axis);
                let (from, to) = (near(px(from) - run_on(from), axis), near(px(to) + run_on(to), axis));
                let (rect, side) = if axis == 0 { ([from, start, to - from, border.width], 0) } else { ([start, from, border.width, to - from], 3) };
                let mut width = [0.0; 4];
                width[side] = border.width;
                p.paint_sides(&Sides { outer: Rounded::square(rect), width, style: [border.style; 4], color: std::array::from_fn(|_| border.color.clone()) }, &map);
            }
        });
    }
    // The rows, the row groups, the columns and the column groups under `el`, in the order their borders are weighed in.
    fn parts_of(&self, el: NodeId, piece: Option<[f64; 4]>, out: &mut Vec<(u8, [f64; 4], [Border; 4])>) {
        for child in box_children(self.arena, el) {
            let Some(s) = box_style(self.arena, child) else { continue };
            let Some(kind @ (Part::Rows | Part::Columns)) = part(self.arena, child, &s) else { continue };
            let inside = self.arena.get(child).map(|n| s.get_box().walk_display(n.rendering_tag()).inside());
            let rank = match (kind, inside) {
                (Part::Rows, Some(DisplayInside::TableRow)) => 0,
                (Part::Rows, _) => 1,
                (_, Some(DisplayInside::TableColumn)) => 2,
                _ => 3,
            };
            let rects = laid_out_box(self.arena, child).map_or(Vec::new(), |r| parts_within(self.arena, child, r, piece));
            out.extend(rects.into_iter().map(|r| (rank, r, borders_of(&s))));
            on_deep_stack(|| self.parts_of(child, piece, out));
        }
    }
}
