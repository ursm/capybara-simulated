// Resize Observer's sizes (§3.4): a target's border box, content box and device pixel content box (the content box at
// `device_pixel_ratio`, its edges rounded), each `[inline, block]` in its writing mode, and its content rect at its padding edge
// in physical axes — all 0 where it has no box it measures (`geometry::observed_sizes`), an observation's size of the
// box it observes among them — and an SVG element's without a CSS box of its own, each of them its bounding box; and
// the target's DEPTH, the elements on its flat-tree path to the root, by which "gather active observations at depth"
// keeps a loop of resizes from running on. One answer for both the gather and the entries it makes
// (resize_observers.rs `measure`, which keeps whether a size moved since the last one reported).

use crate::dom::{NodeId, NodeKind, RealmArena};

// A target's sizes: border, content and device-pixel content `[inline, block]`, then the content rect `[x, y, w, h]`.
pub(crate) type Sizes = [f64; 10];

impl RealmArena {
    pub(crate) fn observed_box_sizes(&self, id: NodeId, device_pixel_ratio: f64) -> Sizes {
        let observed = if crate::svg_geometry::outer_svg(self, id).is_some() { self.observed_graphics(id) } else { crate::geometry::observed_sizes(self, id) };
        let Some([w, h, cw, ch, left, top, vertical, zoom, x, y]) = observed else { return [0.0; 10] };
        let logical = |[x, y]: [f64; 2]| if vertical != 0.0 { [y, x] } else { [x, y] };
        let [bi, bb] = logical([w, h]);
        let [ci, cb] = logical([cw, ch]);
        // (…the device pixels its content box covers, its zoom applied — Chrome's `zoom: 2` 50px box covers 100 — where it
        // is, its edges on whole ones as it is painted: of three 33.33px boxes in a row the middle one covers 34)
        let covered = |at: f64, length: f64| ((at + length * zoom) * device_pixel_ratio).round() - (at * device_pixel_ratio).round();
        let [di, db] = logical([covered(x, cw), covered(y, ch)]);
        [bi, bb, ci, cb, di, db, left, top, cw, ch]
    }

    // …as `geometry::observed_sizes` gives them, of an SVG element drawn inside an outer `<svg>`, which has no CSS box: "The
    // sizes of these elements are always their bounding box sizes" (§3.4.8) — `getBBox`'s, in its user space, no stroke in
    // it — its content rect's "top and left are 0" (§3.3.1), and its sizes the "bounding box inline length" and block length
    // (Firefox; Chrome's its width and height whatever its writing mode). None for one that is no graphics element.
    fn observed_graphics(&self, id: NodeId) -> Option<[f64; 10]> {
        let style = crate::style::primary_style(self, id)?;
        let [_, _, w, h] = crate::svg_geometry::bbox(self, id, true, false)?;
        Some([w, h, w, h, 0.0, 0.0, f64::from(u8::from(style.writing_mode.is_vertical())), f64::from(style.effective_zoom.value()), 0.0, 0.0])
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
