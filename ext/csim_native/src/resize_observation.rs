// Resize Observer's sizes (§3.4): a target's border box, content box and device pixel content box (the content box at
// `device_pixel_ratio`, rounded), each `[inline, block]` in its writing mode, and its content rect at its padding edge
// in physical axes — all 0 where it has no box it measures (`geometry::observed_sizes`), an observation's size of the
// box it observes among them; and the target's DEPTH, the elements on its flat-tree path to the root, by which "gather
// active observations at depth" keeps a loop of resizes from running on. One answer for both the gather and the entries
// it makes (resize_observers.rs `measure`, which keeps whether a size moved since the last one reported).

use crate::dom::{NodeId, NodeKind, RealmArena};

// A target's sizes: border, content and device-pixel content `[inline, block]`, then the content rect `[x, y, w, h]`.
pub(crate) type Sizes = [f64; 10];

impl RealmArena {
    pub(crate) fn observed_box_sizes(&self, id: NodeId, device_pixel_ratio: f64) -> Sizes {
        let Some([w, h, cw, ch, left, top, vertical, zoom]) = crate::geometry::observed_sizes(self, id) else { return [0.0; 10] };
        let logical = |[x, y]: [f64; 2]| if vertical != 0.0 { [y, x] } else { [x, y] };
        let [bi, bb] = logical([w, h]);
        let [ci, cb] = logical([cw, ch]);
        // (…the device pixels its content box covers, its zoom applied: Chrome's `zoom: 2` 50px box covers 100)
        let [di, db] = logical([(cw * zoom * device_pixel_ratio).round(), (ch * zoom * device_pixel_ratio).round()]);
        [bi, bb, ci, cb, di, db, left, top, cw, ch]
    }

    // "Calculate depth for node": the elements on `id`'s flat-tree path, itself included.
    pub(crate) fn flat_depth(&self, id: NodeId) -> u32 {
        let mut depth = 0;
        let mut at = Some(id);
        while let Some(n) = at.filter(|&n| self.get(n).is_some_and(|d| d.kind == NodeKind::Element)) {
            depth += 1;
            at = crate::geometry::flat_parent(self, n);
        }
        depth
    }
}
