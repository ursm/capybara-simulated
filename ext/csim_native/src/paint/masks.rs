// The masks of a box (CSS Masking 1 §4): the images of its `mask-image`, laid out as a background's layers are
// (paint/background.rs) and put together as `mask-composite` says, are a picture as deep as the box and all it holds show —
// its group's (paint/effects.rs) — a `<mask>` it names a layer among them, drawn over all of its own region (svg_paint.rs
// `mask_document`).

use style::computed_values::mask_composite::single_value::T as MaskComposite;
use style::computed_values::mask_mode::single_value::T as MaskMode;
use style::properties::ComputedValues;
use style::values::computed::Image as CssImage;
use style::values::specified::background::BackgroundClip;

use super::background::{edge, mask_layer, nth};
use super::edges::{Piece, Rounded};
use super::effects::{Step, Subject};
use super::{affine_product, transformed_bounds, Cmd, Group, List, Painter, Svg, IDENTITY};
use crate::canvas_state::Color;
use crate::dom::NodeId;

// Whether a box of style `s` is masked.
pub(super) fn has_mask(s: &ComputedValues) -> bool {
    s.get_svg().mask_image.0.iter().any(|image| !matches!(image, CssImage::None))
}

impl Painter<'_> {
    // What of the rectangle `[left, top, w, h]` of the canvas the mask of `of` shows — None for a box of none.
    pub(super) fn mask_of(&mut self, of: &Subject<'_>, rect @ [left, top, w, h]: [f64; 4]) -> Option<List> {
        if !has_mask(of.s) {
            return None;
        }
        let pieces = of.pieces(self.arena);
        self.picture([left, top, left + w, top + h], |p| p.paint_mask(of, rect, &pieces, 0)).map(|(list, _)| list)
    }
    // Its layers from `i` on, each composited with those under it, which are the rest.
    fn paint_mask(&mut self, of: &Subject<'_>, rect: [f64; 4], pieces: &[Piece], i: usize) {
        let (s, m) = (of.s, of.m);
        let svg = s.get_svg();
        let mode = *nth(&svg.mask_mode.0, i);
        let element = self.mask_element(of.el, &svg.mask_image.0[i]);
        let image = |p: &mut Self| {
            let under = p.under(Some(&m));
            p.list.cmds.push(under);
            for piece in pieces {
                let shown = match *nth(&svg.mask_clip.0, i) {
                    BackgroundClip::NoClip => Rounded::square(p.canvas_under(&m)),
                    clip => edge(piece, clip),
                };
                p.paint_layer(s, &mask_layer(s, i), piece, &shown, Some(m));
            }
        };
        // (…an image by its alpha unless told otherwise, a `<mask>` as its `mask-type` says unless it is)
        let layer = |p: &mut Self| match element {
            Some(mask) => p.paint_mask_element(of, rect, mask, mode),
            None if mode == MaskMode::Luminance => {
                if let Some((list, rect)) = p.apart(p.everywhere(), image) {
                    p.list.group(Group { steps: vec![Step::Luminance], ..Group::of(list, rect) });
                }
            }
            None => image(p),
        };
        if i + 1 == svg.mask_image.0.len() {
            return layer(self);
        }
        let everywhere = self.everywhere();
        let composite = *nth(&svg.mask_composite.0, i);
        if matches!(composite, MaskComposite::Add | MaskComposite::Exclude) {
            self.paint_mask(of, rect, pieces, i + 1);
        }
        if composite == MaskComposite::Add {
            return layer(self);
        }
        let Some((list, at)) = self.apart(everywhere, layer) else { return };
        let mask = match composite {
            MaskComposite::Exclude => None,
            _ => self.apart(everywhere, |p| p.paint_mask(of, rect, pieces, i + 1)).map(|(rest, _)| (rest, composite == MaskComposite::Subtract)),
        };
        // (…only where the rest is not, and the rest only where it is not)
        let op = if composite == MaskComposite::Exclude { "xor" } else { "source-over" };
        self.under_op(op, |p| p.list.group(Group { mask, ..Group::of(list, at) }));
    }
    // The `<mask>` an image of a mask names, where it does: a reference to anything else is an image that is none, and shows
    // nothing.
    fn mask_element(&self, el: NodeId, image: &CssImage) -> Option<NodeId> {
        let CssImage::Url(url) = image else { return None };
        let id = crate::svg_geometry::url_target(self.arena, el, url)?;
        self.arena.get(id).filter(|n| crate::svg_geometry::is_svg(n) && &*n.local_name == "mask").map(|_| id)
    }
    fn paint_mask_element(&mut self, of: &Subject<'_>, [left, top, w, h]: [f64; 4], mask: NodeId, mode: MaskMode) {
        let by_alpha = match mode {
            MaskMode::MatchSource => None,
            mode => Some(mode == MaskMode::Alpha),
        };
        // (…of a box of no size, which bounding box units cannot be of, none: the box as it is, in Chrome and Firefox)
        let units = |name: &str, or: &str| self.arena.get(mask).and_then(|n| n.plain_attr(name)).unwrap_or(or) == "objectBoundingBox";
        if of.rect[2] <= 0.0 && of.rect[3] <= 0.0 && (units("maskUnits", "objectBoundingBox") || units("maskContentUnits", "userSpaceOnUse")) {
            let black = self.list.color(Color::of(style::color::AbsoluteColor::BLACK));
            self.list.cmds.extend([Cmd::Save, Cmd::Matrix(IDENTITY), Cmd::FillRect(black, [0.0, 0.0, w, h]), Cmd::Restore]);
            return;
        }
        let Some(document) = crate::svg_paint::mask_document(self.arena, self.engine, &Subject { bbox: None, ..*of }.applied([left, top], [w, h]), mask, by_alpha) else { return };
        self.list.cmds.push(Cmd::Svg(self.list.svgs.len()));
        self.list.svgs.push(Svg { document, limit: [0.0, 0.0, w, h], objects: Vec::new() });
    }
    // All the paint can reach, in the space `m` maps to the page.
    fn canvas_under(&self, m: &[f64; 6]) -> [f64; 4] {
        let [left, top, right, bottom] = self.view.reach;
        let back = crate::canvas_path::invert(&affine_product(&self.view.map, m));
        back.map_or([0.0; 4], |back| transformed_bounds(&back, [left, top, right - left, bottom - top]))
    }
}
