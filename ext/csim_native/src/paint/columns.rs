// The rules between a multi-column container's columns (CSS Multicol 1 §5).

use style::values::specified::BorderStyle;

use super::borders::Sides;
use super::edges::{snapped, Rounded};
use super::{affine_product, around, visible, Painter, IDENTITY};
use crate::canvas_state::Color;
use crate::dom::NodeId;

impl Painter<'_> {
    // Each in the middle of its gap and as long as the columns beside it, over the container's borders and scrolled with its
    // content: "column rules are painted just above the border of the multi-column element".
    pub(super) fn paint_column_rules(&mut self, el: NodeId) {
        let arena = self.arena;
        let Some(gaps) = arena.column_gaps.get(&el) else { return };
        let Some(s) = self.style(el, None).filter(|s| visible(s) && !s.get_column().column_rule_style.none_or_hidden()) else { return };
        let column = s.get_column();
        let width = column.column_rule_width.0.to_f64_px();
        let [sx, sy] = crate::geometry::shift_below(arena, el);
        // (…a line across the columns where they are one under the other)
        let across = s.writing_mode.is_vertical();
        let rules: Vec<[f64; 4]> = gaps.iter().map(|&[x, y, w, h]| {
            let (x, y) = (x - sx, y - sy);
            if across { [x, y + (h - width) / 2.0, w, width] } else { [x + (w - width) / 2.0, y, width, h] }
        }).collect();
        let Some(reach) = rules.iter().copied().reduce(around).filter(|_| width > 0.0 && !self.skipped.contents_of(arena, el)) else { return };
        let Some(m) = self.shown_under(el, reach) else { return };
        let map = m.map_or(self.view.map, |m| affine_product(&self.view.map, &m));
        // (…drawn as the collapsing border model has its lines, "inset" and "outset" engraved)
        let style = match column.column_rule_style {
            BorderStyle::Inset => BorderStyle::Ridge,
            BorderStyle::Outset => BorderStyle::Groove,
            style => style,
        };
        let color = Color::of(s.resolve_color(&column.column_rule_color));
        let mut widths = [0.0; 4];
        widths[if across { 0 } else { 3 }] = width;
        self.clipped(el, m, true, |p| {
            for rule in rules {
                let rule = if map[..4] == IDENTITY[..4] { snapped(rule, [map[4], map[5]]) } else { rule };
                p.paint_sides(&Sides { outer: Rounded::square(rule), width: widths, style: [style; 4], color: std::array::from_fn(|_| color.clone()) }, &map);
            }
        });
    }
}
