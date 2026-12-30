// The boxes a painted element's decorations are drawn round: its box's, or, for an inline box broken over lines, one for
// each piece (`Piece`) — each with the edges it has, its corners' radii, and the rectangles and curves inside and outside
// of its border edge that its backgrounds, borders, shadows and outline are of (CSS Backgrounds 3).

use style::computed_values::box_decoration_break::T as BoxDecorationBreak;
use style::computed_values::float::T as Float;
use style::properties::ComputedValues;
use style::values::specified::box_::DisplayOutside;

use super::IDENTITY;
use crate::canvas::Region;
use crate::canvas_path::Ring;
use crate::clip_path::{border_radii, declared_radii, fitted};
use crate::dom::{NodeId, RealmArena};
use crate::geometry::BorderArea;
use crate::svg_geometry::Shape;
use crate::walk::WalkDisplay;

// A rectangle `[x, y, w, h]` with rounded corners, their radii from the top left clockwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rounded {
    pub(super) rect: [f64; 4],
    pub(super) corners: [[f64; 2]; 4],
}
impl Rounded {
    pub(super) fn square(rect: [f64; 4]) -> Rounded {
        Rounded { rect, corners: [[0.0; 2]; 4] }
    }
    pub(super) fn is_square(&self) -> bool {
        self.corners.iter().all(|c| c[0] <= 0.0 || c[1] <= 0.0)
    }
    pub(super) fn is_empty(&self) -> bool {
        !(self.rect[2] > 0.0 && self.rect[3] > 0.0)
    }
    pub(super) fn moved(&self, dx: f64, dy: f64) -> Rounded {
        let [x, y, w, h] = self.rect;
        Rounded { rect: [x + dx, y + dy, w, h], corners: self.corners }
    }
    pub(super) fn rings(&self) -> Vec<Ring> {
        if self.is_empty() {
            return Vec::new();
        }
        if self.is_square() { Shape::Rect(self.rect).rings() } else { Shape::rounded(self.rect, self.corners).rings() }
    }
    // The curve this far inside it on each side, top / right / bottom / left: a corner as much less round (§4.2).
    pub(super) fn inset(&self, [top, right, bottom, left]: [f64; 4]) -> Rounded {
        let [x, y, w, h] = self.rect;
        let less = |[rx, ry]: [f64; 2], dx: f64, dy: f64| if rx > dx && ry > dy { [rx - dx, ry - dy] } else { [0.0; 2] };
        let [tl, tr, br, bl] = self.corners;
        Rounded {
            rect: [x + left, y + top, (w - left - right).max(0.0), (h - top - bottom).max(0.0)],
            corners: [less(tl, left, top), less(tr, right, top), less(br, right, bottom), less(bl, left, bottom)],
        }
    }
    // The curve `by` outside it all round: a sharp corner stays sharp, and one less round than `by` grows by less
    // (`clip_path::outset_radii`); inside it where `by` is negative.
    pub(super) fn outset(&self, by: f64) -> Rounded {
        if by <= 0.0 {
            return self.inset([-by; 4]);
        }
        let [x, y, w, h] = self.rect;
        let corner = |radii: [f64; 2]| if radii.iter().all(|&r| r > 0.0) { crate::clip_path::outset_radii(radii, [w, h], [by; 2]) } else { [0.0; 2] };
        Rounded { rect: [x - by, y - by, w + 2.0 * by, h + 2.0 * by], corners: self.corners.map(corner) }
    }
}

// One of the boxes: its border edge; the borders and the padding inside it, top / right / bottom / left, none on a side the
// box was broken at; and the box whole, as if it had not been — its pieces "rendered with no breaks present" one after the
// other — which its backgrounds are placed in (CSS Fragmentation 3 §5.4.1, `box-decoration-break: slice`), with all its
// borders and padding — and which of them it is, of those the layout made. A fieldset's borders have a gap in them behind its legend (geometry.rs `BorderArea`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Piece {
    pub(super) edge: Rounded,
    pub(super) border: [f64; 4],
    pub(super) padding: [f64; 4],
    pub(super) cut: [bool; 4],
    pub(super) whole: [f64; 4],
    pub(super) sides: [[f64; 4]; 2],
    pub(super) gap: Option<[f64; 4]>,
    pub(super) place: usize,
}
impl Piece {
    pub(super) fn unbroken(s: &ComputedValues, rect: [f64; 4], border: [f64; 4], padding: [f64; 4]) -> Piece {
        Piece { edge: Rounded { rect, corners: border_radii(s, rect) }, border, padding, cut: [false; 4], whole: rect, sides: [border, padding], gap: None, place: 0 }
    }
    pub(super) fn padding_edge(&self) -> Rounded {
        self.edge.inset(self.border)
    }
    pub(super) fn content_edge(&self) -> Rounded {
        self.edge.inset(std::array::from_fn(|k| self.border[k] + self.padding[k]))
    }
}

// The pieces of `el`'s box `rect`, which it is laid out at in the viewport, of style `s`: moved onto the whole pixels of
// the canvas where the `map` it is drawn under only moves it, as Chrome and Firefox snap a box's edges.
pub(super) fn pieces(arena: &RealmArena, el: NodeId, s: &ComputedValues, rect: [f64; 4], map: &[f64; 6]) -> Vec<Piece> {
    pieces_of(arena, el, s, crate::geometry::border_area(arena, el, rect), Some(map), false)
}
// Whether the point `p`, in the space the box `rect` is laid out in, is on a piece of a box broken in several, outside the
// curve a `border-radius` rounds a corner of it by. (A run of blocks an inline box is broken around has none.)
pub(crate) fn rounded_off(arena: &RealmArena, el: NodeId, s: &ComputedValues, rect: [f64; 4], [x, y]: [f64; 2]) -> bool {
    let pieces = pieces_of(arena, el, s, crate::geometry::border_area(arena, el, rect), None, false);
    let under = pieces.iter().map(|piece| piece.edge).find(|edge| {
        let [left, top, w, h] = edge.rect;
        x >= left && x < left + w && y >= top && y < top + h
    });
    under.is_some_and(|edge| !edge.is_square() && !Shape::rounded(edge.rect, edge.corners).holds([x, y], true))
}
// The pieces of a box broken in several: the part of the plane a clip of the whole box leaves to each (CSS Masking 1 §5.1, "sliced
// together with the box's decorations") — cut where the box was broken, open on every other side — and the box whole as it is
// placed there (`Piece::whole`).
pub(crate) fn sliced(arena: &RealmArena, el: NodeId, s: &ComputedValues, rect: [f64; 4]) -> Vec<([f64; 4], [f64; 4])> {
    let part = |piece: &Piece| {
        let [x, y, w, h] = piece.edge.rect;
        let (edges, open) = ([y, x + w, y + h, x], [-OPEN, OPEN, OPEN, -OPEN]);
        let [top, right, bottom, left] = std::array::from_fn(|side| if piece.cut[side] { edges[side] } else { open[side] });
        [left, top, right - left, bottom - top]
    };
    pieces_of(arena, el, s, crate::geometry::border_area(arena, el, rect), None, false).iter().map(|piece| (part(piece), piece.whole)).collect()
}
// As far as any box is.
const OPEN: f64 = 1e7;
// What the pieces of a box broken over columns leave of what overflows it, each at its own edge.
#[derive(Default)]
pub(crate) struct ClipPieces {
    // What each leaves, and which one it is of those the layout made.
    edges: Vec<(usize, Rounded)>,
    clips: [bool; 2],
}
impl ClipPieces {
    // …of `el`, whose box `rect` clips `insets` inside its border edge, of its edges: no further in on a side it was broken
    // at, where it has none; and of all of the plane in an axis it does not clip in (`clips`, across and down).
    pub(crate) fn of(arena: &RealmArena, el: NodeId, s: &ComputedValues, rect: [f64; 4], clips: [bool; 2], insets: impl FnOnce([f64; 12]) -> [f64; 4]) -> ClipPieces {
        let area = crate::geometry::border_area(arena, el, rect);
        let insets = insets(area.edges);
        let clipped = |piece: &Piece| piece.edge.inset(std::array::from_fn(|side| if piece.cut[side] { 0.0 } else { insets[side] }));
        let both = clips == [true; 2];
        // (…past the end of the box too, where what overflows it down the columns goes on, clipped across: Chrome and Firefox)
        let pieces = pieces_of(arena, el, s, area, None, !both);
        let all = [-OPEN, -OPEN, 2.0 * OPEN, 2.0 * OPEN];
        let open = |edge: Rounded| Rounded::square(std::array::from_fn(|k| if clips[k % 2] { edge.rect[k] } else { all[k] }));
        let left = |piece: Piece| (piece.place, if both { clipped(&piece) } else { open(clipped(&piece)) });
        ClipPieces { edges: pieces.into_iter().map(left).collect(), clips }
    }
    // …of what is in the column `at` along the axis `across` from where it would be with them all in one, the pieces themselves
    // being at `shifts`: its own piece alone, or, past the end of the box, where the next would be — nothing where they clip
    // down the columns.
    pub(crate) fn in_column(mut self, across: usize, shifts: &[f64], at: f64) -> ClipPieces {
        let away = |&(place, _): &(usize, Rounded)| shifts.get(place).map_or(f64::INFINITY, |shift| at - shift);
        let beside = |piece: &(usize, Rounded)| away(piece).abs() < 0.5;
        if self.edges.iter().any(beside) {
            self.edges.retain(beside);
        } else {
            self.edges.truncate(usize::from(!self.clips[1 - across]));
            for piece in &mut self.edges {
                let by = away(piece);
                piece.1.rect[across] += if self.clips[across] && by.is_finite() { by } else { 0.0 };
            }
        }
        self
    }
    pub(crate) fn holds(&self, [x, y]: [f64; 2]) -> bool {
        self.edges.iter().any(|(_, edge)| {
            let [left, top, w, h] = edge.rect;
            let inside = x >= left && x < left + w && y >= top && y < top + h;
            inside && (edge.is_square() || Shape::rounded(edge.rect, edge.corners).holds([x, y], true))
        })
    }
    pub(crate) fn region(&self) -> Region {
        Region::Fill(self.edges.iter().flat_map(|(_, edge)| edge.rings()).collect(), false)
    }
}
// …the pieces its outline goes round: a fieldset's border box, its legend with it (Chrome and Firefox).
pub(super) fn outlined_pieces(arena: &RealmArena, el: NodeId, s: &ComputedValues, rect: [f64; 4], map: &[f64; 6]) -> Vec<Piece> {
    pieces_of(arena, el, s, BorderArea { rect, edges: [0.0; 12], gap: None, above: 0.0 }, Some(map), false)
}
// (…on no pixels with no `map`: where they are laid out; and with `past_end` those of no length too, in the columns past the end
// of a box, where what overflows it goes on and there is none of it to draw)
fn pieces_of(arena: &RealmArena, el: NodeId, s: &ComputedValues, area: BorderArea, map: Option<&[f64; 6]>, past_end: bool) -> Vec<Piece> {
    let edges = area.edges;
    let of = |k: usize| -> [f64; 4] { std::array::from_fn(|i| edges[k + i]) };
    let (padding, border) = (of(0), of(4));
    let snap = |r: [f64; 4]| map.map_or(r, |map| on_pixels(r, map));
    let node = arena.get(el);
    let fragments = node.and_then(|n| crate::geometry::laid_frags(arena, n)).filter(|f| f.len() > 1);
    // (…a box broken over columns down its block axis, an inline one over lines along its inline axis)
    let columns = node.is_some_and(|n| crate::geometry::laid(arena, n).is_some());
    let Some(fragments) = fragments else {
        return vec![Piece { gap: area.gap.map(snap), ..Piece::unbroken(s, snap(area.rect), border, padding) }];
    };
    // (…a run of blocks the box is broken around is one of its client rects, and none of its boxes)
    let mut lines = if columns { fragments.to_vec() } else { lines_and_block_runs(arena, el, fragments).0 };
    let [sx, sy] = crate::geometry::scroll_shift(arena, el);
    let vertical = s.writing_mode.is_vertical() != columns;
    let reversed = if columns { s.writing_mode.is_vertical_rl() } else { !s.writing_mode.is_bidi_ltr() };
    // (…along that axis: its start side and its end side, and how long each piece is)
    let (start, end, length) = match (vertical, reversed) {
        (false, false) => (3, 1, 2),
        (false, true) => (1, 3, 2),
        (true, false) => (0, 2, 3),
        (true, true) => (2, 0, 3),
    };
    // (…a fieldset's first without what of its legend is above its border)
    if let Some(first) = lines.first_mut() {
        first[length] -= area.above;
        first[length - 2] += if reversed { 0.0 } else { area.above };
    }
    let sliced = s.get_border().box_decoration_break == BoxDecorationBreak::Slice;
    let total: f64 = lines.iter().map(|f| f[length]).sum();
    let mut before = 0.0;
    let shown = |(i, f): &(usize, [f64; 4])| past_end || !columns || *i == 0 || f[length] > 0.0;
    let lines: Vec<(usize, [f64; 4])> = lines.into_iter().enumerate().filter(shown).collect();
    let count = lines.len();
    lines
        .into_iter()
        .enumerate()
        .map(|(i, (place, [x, y, w, h]))| {
            let rect = snap([x - sx, y - sy, w, h]);
            let mut piece = Piece { place, gap: area.gap.filter(|_| place == 0).map(snap), ..Piece::unbroken(s, rect, border, padding) };
            if !sliced {
                return piece;
            }
            let own = [w, h][length - 2];
            let ahead = if reversed { total - before - own } else { before };
            piece.whole[length - 2] -= ahead;
            piece.whole[length] = total;
            before += own;
            // (…each corner of the box as the piece it is on has it: a percentage of the piece's sides, and fitted to them alone)
            piece.edge.corners = declared_radii(s, [rect[2], rect[3]], [0.0; 4]);
            let mut cut = |side: usize| {
                piece.cut[side] = true;
                piece.border[side] = 0.0;
                piece.padding[side] = 0.0;
                // (…the corners at that side's ends: the top side's the first and the second, and so on round)
                piece.edge.corners[side] = [0.0; 2];
                piece.edge.corners[(side + 1) % 4] = [0.0; 2];
            };
            if i > 0 {
                cut(start);
            }
            if i + 1 < count {
                cut(end);
            }
            piece.edge.corners = fitted(rect, piece.edge.corners);
            piece
        })
        .collect()
}

// The rectangle as a box drawn under `map` has it: its edges on whole pixels where that only moves it.
pub(super) fn on_pixels(r: [f64; 4], map: &[f64; 6]) -> [f64; 4] {
    if map[..4] == IDENTITY[..4] { snapped(r, [map[4], map[5]]) } else { r }
}
// The rectangle with its edges on whole pixels once moved by `by`.
pub(super) fn snapped([x, y, w, h]: [f64; 4], by: [f64; 2]) -> [f64; 4] {
    let round = |v: f64, by: f64| crate::walk::js_round(v + by) - by;
    let (left, top) = (round(x, by[0]), round(y, by[1]));
    let far = |near: f64, end: f64, by: f64, length: f64| if length > 0.0 { round(end, by) - near } else { 0.0 };
    [left, top, far(left, x + w, by[0], w), far(top, y + h, by[1], h)]
}

// The fragments of the inline box `el` that are of lines, and those of the runs of blocks it is broken around.
fn lines_and_block_runs(arena: &RealmArena, el: NodeId, fragments: &[[f64; 4]]) -> (Vec<[f64; 4]>, Vec<[f64; 4]>) {
    let blocks = blocks_in(arena, el);
    let of_line = |f: &[f64; 4]| !blocks.iter().any(|b| b[0] >= f[0] - 0.01 && b[1] >= f[1] - 0.01 && b[0] + b[2] <= f[0] + f[2] + 0.01 && b[1] + b[3] <= f[1] + f[3] + 0.01);
    fragments.iter().copied().partition(of_line)
}
// What a mask of the inline box `el` is placed in and shows of the runs of blocks it is broken around: each a box of its own,
// with no border or padding (Chrome 159 and Firefox 162, 2026-12-30).
pub(super) fn block_runs(arena: &RealmArena, el: NodeId, s: &ComputedValues, map: &[f64; 6]) -> Vec<Piece> {
    let fragments = arena.get(el).and_then(|node| crate::geometry::line_frags(arena, node)).filter(|f| f.len() > 1);
    let Some(fragments) = fragments else { return Vec::new() };
    let [sx, sy] = crate::geometry::scroll_shift(arena, el);
    let placed = |[x, y, w, h]: [f64; 4]| Piece::unbroken(s, on_pixels([x - sx, y - sy, w, h], map), [0.0; 4], [0.0; 4]);
    lines_and_block_runs(arena, el, fragments).1.into_iter().map(placed).collect()
}

// The boxes of the block-level boxes an inline box holds, through the inline ones in it, where the layout placed them.
fn blocks_in(arena: &RealmArena, el: NodeId) -> Vec<[f64; 4]> {
    let mut out = Vec::new();
    let mut stack = crate::geometry::box_children(arena, el);
    while let Some(at) = stack.pop() {
        let Some(node) = arena.get(at) else { continue };
        if let Some(b) = crate::geometry::laid(arena, node) {
            let in_flow_block = crate::geometry::box_style(arena, at).is_some_and(|s| {
                let d = s.get_box().walk_display(node.rendering_tag());
                b.out_of_flow == 0 && s.get_box().clone_float() == Float::None && !matches!(d.outside(), DisplayOutside::Inline)
            });
            if in_flow_block {
                out.push([b.x, b.y, b.w, b.h]);
            }
        } else if crate::geometry::laid_frags(arena, node).is_some() {
            stack.extend(crate::geometry::box_children(arena, at));
        }
    }
    out
}
