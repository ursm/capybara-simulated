// The masks of a box (CSS Masking 1 §4): the images of its `mask-image`, laid out as a background's layers are
// (paint/background.rs) and put together as `mask-composite` says, are a picture as deep as the box and all it holds show —
// its group's (`Painter::paint_grouped`).
//
// Not painted: a `<mask>` element's on a box of no `<svg>`, and the luminance of an image (`mask-mode: luminance`), which
// masks by its alpha.

use style::computed_values::mask_composite::single_value::T as MaskComposite;
use style::properties::ComputedValues;
use style::values::computed::Image as CssImage;
use style::values::specified::background::BackgroundClip;

use super::background::{edge, mask_layer, nth};
use super::edges::{self, Piece, Rounded};
use super::{affine_product, transformed_bounds, Group, List, Painter, IDENTITY};
use crate::dom::{NodeId, RealmArena};

// Whether a box of style `s` is masked by images: any but a reference into its own document, which names a `<mask>`.
pub(super) fn has_mask(arena: &RealmArena, el: NodeId, s: &ComputedValues) -> bool {
    let images = &s.get_svg().mask_image.0;
    let element = |image: &CssImage| matches!(image, CssImage::Url(url) if crate::svg_geometry::url_target(arena, el, url).is_some());
    images.iter().any(|image| !matches!(image, CssImage::None)) && !images.iter().any(element)
}

impl Painter<'_> {
    // What of the rectangle `reach` of the canvas `el`'s mask shows — None for a box of none.
    pub(super) fn mask_of(&mut self, el: NodeId, reach: [f64; 4]) -> Option<List> {
        let s = self.style(el, None).filter(|s| has_mask(self.arena, el, s))?;
        let rect = crate::geometry::laid_out_box(self.arena, el)?;
        let m = crate::geometry::paint_transform(self.arena, el).unwrap_or(Some(IDENTITY))?;
        let map = affine_product(&self.view.map, &m);
        let pieces = edges::pieces(self.arena, el, &s, rect, &map);
        self.apart(reach, |p| p.paint_mask(&s, &pieces, m, 0)).map(|(list, _)| list)
    }
    // Its layers from `i` on, each composited with those under it, which are the rest.
    fn paint_mask(&mut self, s: &ComputedValues, pieces: &[Piece], m: [f64; 6], i: usize) {
        let svg = s.get_svg();
        let layer = |p: &mut Self| {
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
        if i + 1 == svg.mask_image.0.len() {
            return layer(self);
        }
        let [left, top, right, bottom] = self.view.reach;
        let everywhere = [left, top, right - left, bottom - top];
        let composite = *nth(&svg.mask_composite.0, i);
        if matches!(composite, MaskComposite::Add | MaskComposite::Exclude) {
            self.paint_mask(s, pieces, m, i + 1);
        }
        if composite == MaskComposite::Add {
            return layer(self);
        }
        let Some((list, rect)) = self.apart(everywhere, layer) else { return };
        let mask = match composite {
            MaskComposite::Exclude => None,
            _ => self.apart(everywhere, |p| p.paint_mask(s, pieces, m, i + 1)).map(|(rest, _)| (rest, composite == MaskComposite::Subtract)),
        };
        self.list.group(Group { mask, excludes: composite == MaskComposite::Exclude, ..Group::of(list, rect) });
    }
    // All the paint can reach, in the space `m` maps to the page.
    fn canvas_under(&self, m: &[f64; 6]) -> [f64; 4] {
        let [left, top, right, bottom] = self.view.reach;
        let back = crate::canvas_path::invert(&affine_product(&self.view.map, m));
        back.map_or([0.0; 4], |back| transformed_bounds(&back, [left, top, right - left, bottom - top]))
    }
}
