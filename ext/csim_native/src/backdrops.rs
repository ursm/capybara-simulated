// The box of a top layer element's `::backdrop` (CSS Positioned Layout 4 §3.2): the UA sheet's `position: fixed; inset: 0`
// unless a rule places it elsewhere. No layout record is made of one — nothing is in it, and no DOM API reports it — so the
// painter and the hit test place it here, of its style and the viewport alone. Left out: its `clip-path`, `justify-self` and
// `align-self`, an `offset-path`, and an anchor it names, whose functions come to their fallbacks; and
// one in perspective is drawn as a parallelogram (geometry.rs `drawn_affine`).

use style::properties::ComputedValues;
use style::values::computed::{Length, LengthPercentage, MaxSize, Size};

use crate::dom::RealmArena;
use crate::geometry::{drawn_affine, inverse_homography, project, style_transform, transformed_rect, M4};
use crate::walk::{inset_lp, preferred_ratio};

// Its border box in the viewport, the borders and the padding inside it, top / right / bottom / left, and what its transforms
// make of it, None for none.
pub(crate) struct BackdropBox {
    pub(crate) rect: [f64; 4],
    pub(crate) border: [f64; 4],
    pub(crate) padding: [f64; 4],
    map: Option<M4>,
}
impl BackdropBox {
    // Whether the point of the viewport is in it, `s` its style.
    pub(crate) fn holds(&self, s: &ComputedValues, x: f64, y: f64) -> bool {
        let [left, top, w, h] = self.rect;
        let point = match &self.map {
            None => Some([x, y]),
            Some(m) => inverse_homography(m).and_then(|back| project(&back, x, y)),
        };
        point.is_some_and(|p @ [x, y]| x >= left && x < left + w && y >= top && y < top + h && !crate::clip_path::off_corner(s, self.rect, p))
    }
    // The matrix it is drawn under: None where that leaves nothing of it to draw.
    pub(crate) fn drawn_under(&self) -> Option<[f64; 6]> {
        self.map.as_ref().map_or(Some(crate::svg_geometry::IDENTITY), |m| drawn_affine(m, || Some(self.rect)))
    }
    pub(crate) fn meets(&self, [x, y, w, h]: [f64; 4]) -> bool {
        let [left, top, bw, bh] = self.map.as_ref().map_or(self.rect, |m| transformed_rect(m, self.rect));
        left < x + w && x < left + bw && top < y + h && y < top + bh
    }
}

// The box of a backdrop of style `s`: a fixed one's containing block is the viewport, an absolute one's the initial containing
// block, which the page's scroll moves — an element in the top layer and its backdrop have no other (§3.1).
pub(crate) fn backdrop_box(arena: &RealmArena, s: &ComputedValues) -> BackdropBox {
    let viewport = arena.viewport;
    let (pos, margin) = (s.get_position(), s.get_margin());
    let of_width = |lp: &LengthPercentage| lp.resolve(Length::new(viewport[0] as f32)).px() as f64;
    let border = crate::walk::used_borders(s);
    let p = s.get_padding();
    let padding = [&p.padding_top, &p.padding_right, &p.padding_bottom, &p.padding_left].map(|side| of_width(&side.0));
    let scrolled = if s.get_box().clone_position() == style::values::computed::PositionProperty::Fixed { [0.0; 2] } else { arena.viewport_offset(arena.cur) };
    let border_box = pos.box_sizing == style::computed_values::box_sizing::T::BorderBox;
    // (…a size its `aspect-ratio` gives it from the other, however its insets would stretch it — but a width is stretched where
    // no height is declared: Chrome, Firefox)
    let ratio = preferred_ratio(s).map(|(ratio, auto)| (ratio, border_box && !auto));
    let by_height = ratio.is_some() && matches!(pos.width, Size::Auto) && matches!(pos.height, Size::LengthPercentage(_));
    let mut rect = [0.0; 4];
    let mut other: Option<(f64, f64)> = None;
    let axes = [
        ([&pos.left, &pos.right], [&margin.margin_left, &margin.margin_right], [&pos.width, &pos.min_width], &pos.max_width, [3, 1]),
        ([&pos.top, &pos.bottom], [&margin.margin_top, &margin.margin_bottom], [&pos.height, &pos.min_height], &pos.max_height, [0, 2]),
    ];
    for axis in if by_height { [1, 0] } else { [0, 1] } {
        let (insets, margins, [size, min], max, sides) = axes[axis];
        let room = viewport[axis];
        let resolved = |lp: &LengthPercentage| lp.resolve(Length::new(room as f32)).px() as f64;
        let [near, far] = insets.map(|inset| inset_lp(inset).ok().flatten().map(resolved));
        let [lead, trail] = margins.map(|m| if let style::values::generics::length::GenericMargin::LengthPercentage(lp) = m { Some(of_width(lp)) } else { None });
        let edges: f64 = sides.iter().map(|&k| border[k] + padding[k]).sum();
        let filling = room - near.unwrap_or(0.0) - far.unwrap_or(0.0) - lead.unwrap_or(0.0) - trail.unwrap_or(0.0);
        // (…a length it declares as its border box's; and, with nothing in it, a size by its content is none)
        let declared = |lp: &LengthPercentage| if border_box { resolved(lp) } else { resolved(lp) + edges };
        let sized = |size: &Size, auto: f64| match size {
            Size::LengthPercentage(lp) => declared(&lp.0),
            Size::Stretch | Size::WebkitFillAvailable => filling,
            Size::Auto => auto,
            _ => 0.0,
        };
        let most = match max {
            MaxSize::LengthPercentage(lp) => declared(&lp.0),
            MaxSize::Stretch | MaxSize::WebkitFillAvailable => filling,
            MaxSize::None => f64::INFINITY,
            _ => 0.0,
        };
        let fills = near.is_some() && far.is_some();
        let by_ratio = ratio.zip(other).map(|((ratio, whole), (size, inside))| {
            let ratio = if axis == 1 { 1.0 / ratio } else { ratio };
            if whole { size * ratio } else { (size - inside) * ratio + edges }
        });
        let used = sized(size, by_ratio.unwrap_or(if fills { filling } else { 0.0 })).min(most).max(sized(min, 0.0)).max(edges);
        // (…an `auto` margin of a box between two insets taking the room it leaves: CSS 2.1 §10.3.7, §10.6.4)
        let free = if fills { filling - used } else { 0.0 };
        let lead = match (lead, trail) {
            (Some(lead), _) => lead,
            (None, None) if free >= 0.0 || axis == 1 => free / 2.0,
            (None, None) => 0.0,
            (None, Some(_)) => free,
        };
        let start = match (near, far) {
            (Some(near), _) => near + lead,
            (None, Some(far)) => room - far - trail.unwrap_or(0.0) - used,
            (None, None) => lead,
        };
        rect[axis] = start - scrolled[axis];
        rect[axis + 2] = used;
        other = Some((used, edges));
    }
    let map = style_transform(s.get_box(), rect, |_| None);
    BackdropBox { rect, border, padding, map }
}
