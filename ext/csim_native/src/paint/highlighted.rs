// The highlights over a page's text and its images (css-pseudo-4 §3, highlights.rs): which are on which part of a piece, what
// each makes of it, its background, and what it lays over an image.

use style::color::AbsoluteColor;
use style::properties::ComputedValues;
use style::servo_arc::Arc;

use super::text::{Glyphs, Words};
use super::{Cmd, Owner, Painted, Painter, IDENTITY};
use crate::dom::NodeId;

// A highlight as it is on a text: the text's style with the highlight's properties, the colour under it in the place of one it
// gives none of — and the one it gives.
pub(super) struct Lit {
    pub(super) style: Arc<ComputedValues>,
    pub(super) color: Option<AbsoluteColor>,
}
// The colour the topmost of `lit` to give one gives.
pub(super) fn topmost_color(lit: &[Lit]) -> Option<AbsoluteColor> {
    lit.iter().rev().find_map(|light| light.color)
}

impl Painter<'_> {
    // Whether a highlight is on some of the piece `row`.
    pub(super) fn is_highlighted(&self, painted: &Painted, row: usize) -> bool {
        self.highlights.zip(painted.places(row)).is_some_and(|(on, (run, places))| on.is_on(run, places))
    }
    // The pieces `rows` of `owner`'s, which `piece` is, in parts, each with the highlights on all of it — none where none is on
    // any.
    pub(super) fn highlighted_parts(&mut self, painted: &Painted, rows: &[usize], owner: Owner, style: &ComputedValues, piece: &Words, shift: f64) -> Vec<(Words, Vec<Lit>)> {
        let Some(on) = self.highlights.filter(|_| rows.iter().any(|&row| self.is_highlighted(painted, row))) else { return Vec::new() };
        // (…from left to right, those side by side with the same on them as one)
        let mut parts: Vec<([f64; 2], Vec<Glyphs>, Vec<usize>)> = Vec::new();
        for &row in rows {
            let r = painted.row(row);
            let whole = self.glyphs(r, &painted.texts[row], painted.steps_of(row), owner, shift);
            let mut stretches = painted.places(row).map_or_else(Vec::new, |(run, places)| on.stretches(run, places));
            let across = if stretches.len() < 2 { vec![[0.0, r[3]]] } else { self.across(painted, row, piece, &stretches) };
            if r[9] != 0.0 {
                stretches.reverse();
            }
            let count = across.len();
            for (i, [from, width]) in across.into_iter().enumerate() {
                let left = r[0] + shift + from;
                let edges = [left, left + width];
                let stretch = stretches.get(i);
                let glyphs = match stretch {
                    Some(stretch) if count > 1 => self.glyphs_of(painted, row, owner, &whole, stretch.places, [left, width]),
                    _ => whole.clone(),
                };
                let layers = stretch.map_or_else(Vec::new, |stretch| stretch.layers.clone());
                match parts.iter_mut().find(|(sides, _, on)| *on == layers && ((sides[1] - edges[0]).abs() < 0.01 || (sides[0] - edges[1]).abs() < 0.01)) {
                    Some((sides, of, _)) => {
                        *sides = [sides[0].min(edges[0]), sides[1].max(edges[1])];
                        of.extend(glyphs);
                    }
                    None => parts.push((edges, glyphs, layers)),
                }
            }
        }
        let element = crate::geometry::originating_element(self.arena, owner.element);
        let mut out = Vec::with_capacity(parts.len());
        for ([left, right], glyphs, layers) in parts {
            out.push((piece.part(left, right - left, glyphs), self.lit(element, style, &layers)));
        }
        out
    }
    // Where along the piece `row`, of the font of `piece`, each of `stretches` is, from its left edge, and how wide it is: from left
    // to right.
    fn across(&self, painted: &Painted, row: usize, piece: &Words, stretches: &[crate::highlights::Stretch]) -> Vec<[f64; 2]> {
        let (r, text, steps) = (painted.row(row), &painted.texts[row], painted.steps_of(row));
        let first = r[19] as u32;
        let measured = |text: &[u16]| crate::font::with_font(piece.font.face, |f| f.measure_run(text, piece.font.size, 0.0, 0.0, 0.0, 0.0, 0.0)).unwrap_or(0.0);
        // (…a word condensed to the room it has, as it is drawn, and white space as wide throughout)
        let whole = if steps.is_empty() { measured(text) } else { 0.0 };
        let condensed = if (r[3] - whole).abs() < 0.01 { 1.0 } else { r[3] / whole };
        let width = |[from, to]: [u32; 2]| {
            if text.is_empty() || steps.is_empty() && whole <= 0.0 {
                return r[3] * f64::from(to - from) / (r[20] - r[19]);
            }
            let [from, to] = [from, to].map(|at| ((at - first) as usize).min(text.len()));
            if steps.is_empty() {
                return measured(&text[from..to]) * condensed;
            }
            let [before, through] = [from, to].map(|at| 3 * crate::font::code_points(&text[..at]).count());
            steps[before..through].chunks_exact(3).map(|step| step[1]).sum()
        };
        let mut widths: Vec<f64> = stretches.iter().map(|stretch| width(stretch.places)).collect();
        if r[9] != 0.0 {
            widths.reverse();
        }
        let after = |pen: &mut f64, width: f64| {
            let at = *pen;
            *pen += width;
            Some([at, width])
        };
        widths.into_iter().scan(0.0, after).collect()
    }
    // The glyphs of the piece `row`, `whole` those of all of it, between two `places` of its run, from `left` on, `width` wide: its
    // letters there — or, as those of a cursive script join, all of them where they are in that.
    fn glyphs_of(&mut self, painted: &Painted, row: usize, owner: Owner, whole: &[Glyphs], places: [u32; 2], [left, width]: [f64; 2]) -> Vec<Glyphs> {
        let (r, text, steps) = (painted.row(row), &painted.texts[row], painted.steps_of(row));
        if text.is_empty() {
            return Vec::new();
        }
        if crate::font::code_points(text).any(crate::unicode::is_cursive) {
            return whole.iter().map(|glyphs| glyphs.between([left, left + width])).collect();
        }
        let [from, to] = places.map(|at| ((at - r[19] as u32) as usize).min(text.len()));
        let [before, through] = [from, to].map(|at| 3 * crate::font::code_points(&text[..at]).count());
        let mut part = r.to_vec();
        [part[0], part[3]] = [left, width];
        self.glyphs(&part, &text[from..to], if steps.is_empty() { steps } else { &steps[before..through] }, owner, 0.0)
    }
    // The highlights `layers` as they are on a text of `element`, itself of `style`, the bottommost first: those that have a style.
    fn lit(&mut self, element: NodeId, style: &ComputedValues, layers: &[usize]) -> Vec<Lit> {
        let Some(on) = self.highlights else { return Vec::new() };
        let mut under = style.get_inherited_text().color;
        let mut out = Vec::new();
        for &layer in layers {
            let mut found = |under: AbsoluteColor| {
                let of = [under.components.0, under.components.1, under.components.2, under.alpha].map(f32::to_bits);
                let kept = self.highlight_styles.entry((layer, of)).or_default();
                self.engine.highlight_style(self.arena, element, &on.pseudos[layer], under, kept)
            };
            let Some(highlight) = found(under) else { continue };
            let color = highlight.get_inherited_text().color;
            // (…the colour it gives may be the one under it: one that gives none has whatever that is)
            let given = color != under || {
                let other = if under == AbsoluteColor::BLACK { AbsoluteColor::WHITE } else { AbsoluteColor::BLACK };
                found(other).is_some_and(|highlight| highlight.get_inherited_text().color != other)
            };
            out.push(Lit { style: self.engine.highlighted(style, Some(&highlight), under), color: given.then_some(color) });
            under = color;
        }
        out
    }
    // The background of the highlight `light` over `r`, on whole pixels as an inline box's is.
    pub(super) fn paint_highlight_background(&mut self, light: &Lit, r: [f64; 4], m: [f64; 6]) {
        let Some(color) = self.color(light.style.resolve_color(&light.style.get_background().background_color)) else { return };
        let map = super::affine_product(&self.view.map, &m);
        self.list.cmds.push(Cmd::FillRect(color, super::edges::on_pixels(r, &map)));
    }
    // What the highlights on the replaced element `el` lay over what it shows (§3.5, Replaced Elements: "a semi-transparent wash
    // … of the specified background-color if that is not transparent, else of the specified color").
    pub(super) fn paint_highlights_over(&mut self, el: NodeId) {
        let layers = self.highlights.map_or_else(Vec::new, |on| on.on_element(self.arena, el));
        if layers.is_empty() || !self.visible(el, None) || self.skipped.contents_of(self.arena, el) {
            return;
        }
        let (Some(style), Some((r, m))) = (self.style(el, None), self.box_frame(el)) else { return };
        let lit = self.lit(el, &style, &layers);
        let [top, right, bottom, left] = self.content_inset(el);
        let content = [r[0] + left, r[1] + top, r[2] - left - right, r[3] - top - bottom];
        if content[2] <= 0.0 || content[3] <= 0.0 {
            return;
        }
        self.clipped(el, m, true, |p| {
            for light in lit {
                let background = light.style.resolve_color(&light.style.get_background().background_color);
                let Some(mut wash) = Some(background).filter(|color| color.alpha > 0.0).or(light.color) else { continue };
                wash.alpha *= 0.5;
                let map = super::affine_product(&p.view.map, &m.unwrap_or(IDENTITY));
                if let Some(color) = p.color(wash) {
                    p.list.cmds.push(Cmd::FillRect(color, super::edges::on_pixels(content, &map)));
                }
            }
        });
    }
}
