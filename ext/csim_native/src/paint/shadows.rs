// A box's shadows (CSS Backgrounds 3 §7): each the shape of its border box — or, inset, of its padding box's hole — spread,
// moved and blurred, and drawn only outside of it, or inside. A blurred one is looked up in a small picture of its corners
// (canvas.rs `Blurred`), which every box of the same corners and blur shares: a page of cards costs their edges' pixels.

use std::rc::Rc;

use style::properties::ComputedValues;

use super::edges::{Piece, Rounded};
use super::images::{Brush, Tile};
use super::{around, Painter};
use crate::canvas::Blurred;

struct Shadow {
    color: crate::canvas_state::Color,
    offset: [f64; 2],
    sigma: f64,
    spread: f64,
}

// The shadows of a box of style `s`, `inset` or not, the last first, as they are painted.
fn shadows(s: &ComputedValues, inset: bool) -> Vec<Shadow> {
    let shadows = s.get_effects().box_shadow.0.iter().rev().filter(|shadow| shadow.inset == inset);
    shadows
        .map(|shadow| Shadow {
            color: crate::canvas_state::Color::of(s.resolve_color(&shadow.base.color)),
            offset: [f64::from(shadow.base.horizontal.px()), f64::from(shadow.base.vertical.px())],
            sigma: f64::from(shadow.base.blur.0.px()) / 2.0,
            spread: f64::from(shadow.spread.px()),
        })
        .filter(|shadow| shadow.color.a > 0.0)
        .collect()
}
// How far past its border box the shadows of a box of style `s` reach.
pub(super) fn shadow_reach(s: &ComputedValues) -> f64 {
    let reach = |shadow: Shadow| shadow.offset[0].abs().max(shadow.offset[1].abs()) + shadow.spread + Blurred::reach(shadow.sigma) + 1.0;
    shadows(s, false).into_iter().map(reach).fold(0.0, f64::max)
}
// The rectangle around its border box `r` and those shadows.
pub(super) fn shadowed(s: &ComputedValues, r: [f64; 4]) -> [f64; 4] {
    let cast = |shadow: Shadow| {
        let [x, y, w, h] = super::grown(r, shadow.spread + Blurred::reach(shadow.sigma));
        [x + shadow.offset[0], y + shadow.offset[1], w, h]
    };
    shadows(s, false).into_iter().map(cast).fold(r, around)
}
pub(super) fn has_inset_shadow(s: &ComputedValues) -> bool {
    s.get_effects().box_shadow.0.iter().any(|shadow| shadow.inset)
}

impl Painter<'_> {
    pub(super) fn paint_outer_shadows(&mut self, s: &ComputedValues, pieces: &[Piece], scale: f64) {
        for shadow in shadows(s, false) {
            for piece in pieces {
                let reach = Blurred::reach(shadow.sigma) + 1.0;
                // (…a box broken over lines casts one as if it had not been, cut where it is)
                let past = |by: f64| piece.cut.map(|cut| if cut { by } else { 0.0 });
                let mut shape = piece.edge.outset(shadow.spread).moved(shadow.offset[0], shadow.offset[1]);
                let mut around = shape.outset(reach).rect;
                if piece.cut.contains(&true) {
                    let far = 2.0 * reach + shadow.offset[0].abs().max(shadow.offset[1].abs()) + shadow.spread.abs();
                    shape = Rounded { rect: grown(shape.rect, past(far)), corners: shape.corners };
                    around = held(around, piece.edge.rect, piece.cut);
                }
                if shape.is_empty() {
                    continue;
                }
                // (…a sharp one all round the box — a ring — is what is between the two edges)
                let around_box = shadow.offset == [0.0; 2] && shadow.spread >= 0.0;
                if shadow.sigma == 0.0 && around_box && !piece.cut.contains(&true) {
                    let color = self.list.color(shadow.color.clone());
                    let rings = shape.rings().into_iter().chain(piece.edge.rings()).collect();
                    self.list.cmds.push(super::Cmd::Fill(color, rings, true));
                    continue;
                }
                let rings = Rounded::square(around).rings().into_iter().chain(piece.edge.rings()).collect();
                self.blurred(&shape, &shadow, false, around, rings, true, scale);
            }
        }
    }
    pub(super) fn paint_inset_shadows(&mut self, s: &ComputedValues, pieces: &[Piece], scale: f64) {
        for shadow in shadows(s, true) {
            for piece in pieces {
                let edge = piece.padding_edge();
                if edge.is_empty() {
                    continue;
                }
                let mut hole = edge.outset(-shadow.spread);
                if piece.cut.contains(&true) {
                    let far = 2.0 * Blurred::reach(shadow.sigma) + shadow.offset[0].abs().max(shadow.offset[1].abs()) + shadow.spread.abs() + 1.0;
                    hole = Rounded { rect: grown(hole.rect, piece.cut.map(|cut| if cut { far } else { 0.0 })), corners: hole.corners };
                }
                let hole = hole.moved(shadow.offset[0], shadow.offset[1]);
                if hole.is_empty() {
                    let color = self.list.color(shadow.color.clone());
                    self.fill_box(color, &edge);
                } else {
                    self.blurred(&hole, &shadow, true, edge.rect, edge.rings(), false, scale);
                }
            }
        }
    }
    // The rings filled as deep as `shape` blurred is there, or is not.
    #[allow(clippy::too_many_arguments)]
    fn blurred(&mut self, shape: &Rounded, shadow: &Shadow, inset: bool, around: [f64; 4], rings: Vec<crate::canvas_path::Ring>, even_odd: bool, scale: f64) {
        let [x, y, w, h] = shape.rect;
        let kept = Blurred::kept([w, h], &shape.corners, shadow.sigma);
        let key: Vec<u64> = kept.into_iter().chain(shape.corners.into_iter().flatten()).chain([shadow.sigma, scale]).map(f64::to_bits).collect();
        let mask = self.blurs.entry(key).or_insert_with(|| {
            let small = Rounded { rect: [0.0, 0.0, kept[0], kept[1]], corners: shape.corners };
            Rc::new(Blurred::new(&small.rings(), kept, kept, shadow.sigma, scale))
        });
        let brush = Brush::Blurred { mask: mask.sized([w, h]), at: [x - around[0], y - around[1]], inset, color: shadow.color.clone() };
        self.list.tile(Tile { brush, from: [0.0; 2], scale: [1.0; 2], at: [around[0], around[1]], size: [around[2], around[3]], step: [None; 2] }, rings, even_odd);
    }
}

fn grown([x, y, w, h]: [f64; 4], [top, right, bottom, left]: [f64; 4]) -> [f64; 4] {
    [x - left, y - top, w + left + right, h + top + bottom]
}
// `rect` no further than `edge` on the sides cut.
fn held([x, y, w, h]: [f64; 4], [ex, ey, ew, eh]: [f64; 4], [top, right, bottom, left]: [bool; 4]) -> [f64; 4] {
    let (x0, y0) = (if left { x.max(ex) } else { x }, if top { y.max(ey) } else { y });
    let (x1, y1) = (if right { (x + w).min(ex + ew) } else { x + w }, if bottom { (y + h).min(ey + eh) } else { y + h });
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}
