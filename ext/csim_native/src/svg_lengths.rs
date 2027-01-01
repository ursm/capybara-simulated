// SVG's LENGTHS (SVG 2 §4.3, CSS Values 4 §5, §6, §10): the text of an attribute that is one — a line's `x1`, a `<text>`'s
// `dx`, a gradient's `r`, an `<svg>`'s natural `width` — parsed, and the user units it comes to: one resolver for what is
// drawn (svg_geometry.rs, svg_paint.rs), what the layout takes of an `<svg>` (walk.rs), an image's natural size
// (svg_image.rs) and the SVG DOM's `SVGLength` (svg_values.rs). A geometry property's is not of these: the style engine
// computed it.
//
// What a unit of a font's or the viewport's is of, it is with no `zoom`, as a user space is. A face not told yet is stood in
// for and noted, to be told (`walk::Faces::for_metrics`), and what was resolved by it asked again (font_resolve.rs
// `with_style_faces`).

use crate::dom::{NodeData, NodeId, RealmArena};
use crate::svg_geometry::{number_list, Axis};
use cssparser::{Parser, ParserInput};
use style::properties::ComputedValues;
use style::stylesheets::CssRuleType;
use style::values::specified::calc::{AllowAnchorPositioningFunctions, CalcNode, Leaf};
use style::values::specified::length::NoCalcLength;
use style_traits::values::specified::AllowedNumericType;
use style_traits::ToCss as _;

// The units a length has: those SVGLength numbers from 1 (`SVG_LENGTHTYPE_*`, a number's none), and after
// them the ones it knows no number of: the rest of CSS's (Values 4 §6) and a container's (CSS Conditional 5 §6).
pub(crate) const UNITS: [&str; 51] = [
    "", "%", "em", "ex", "px", "cm", "mm", "in", "pt", "pc", "q", "ch", "cap", "ic", "lh", "rem", "rex", "rch", "rcap", "ric", "rlh",
    "vw", "vh", "vi", "vb", "vmin", "vmax", "svw", "svh", "svi", "svb", "svmin", "svmax", "lvw", "lvh", "lvi", "lvb", "lvmin", "lvmax",
    "dvw", "dvh", "dvi", "dvb", "dvmin", "dvmax", "cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax",
];
// A length as [its number, its unit's place in `UNITS`], and so any dimension by its table of units.
pub(crate) fn length(s: &str) -> Option<[f64; 2]> {
    dimension(s, &UNITS)
}
pub(crate) fn dimension(s: &str, units: &[&str]) -> Option<[f64; 2]> {
    let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.')).len();
    // (…an exponent of digits alone: `3em` is three ems)
    let exponent = s[digits..].strip_prefix(['e', 'E']).map_or(0, |rest| {
        let unsigned = rest.strip_prefix(['+', '-']).unwrap_or(rest);
        let count = unsigned.len() - unsigned.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if count == 0 { 0 } else { 1 + rest.len() - unsigned.len() + count }
    });
    let (number, unit) = s.split_at(digits + exponent);
    let at = units.iter().position(|u| u.eq_ignore_ascii_case(unit))?;
    let numbers = number_list(number)?;
    (numbers.len() == 1).then(|| [numbers[0], at as f64])
}

// A length that is a math function (`calc()`, `min()` …: CSS Values 4 §10), a number's too: as it is written, and the user
// units it comes to, each length and percentage in it `px` of a number and its unit's place in `UNITS`.
pub(crate) struct Math(CalcNode);
impl Math {
    pub(crate) fn of(text: &str) -> Option<Self> {
        let text = text.trim_ascii();
        // (…no value of a function has one that is no math function's)
        text.ends_with(')').then_some(())?;
        let url = crate::cssom_decl::url_data("");
        let context = crate::cssom_decl::rule_context(&url, CssRuleType::Style, false);
        let parsed = |number: bool| {
            let mut input = ParserInput::new(text);
            let mut parser = Parser::new(&mut input);
            let location = parser.current_source_location();
            let name = parser.expect_function().ok()?.clone();
            let function = CalcNode::math_function(&context, &name, location).ok()?;
            let node = if number {
                CalcNode::parse_number(&context, &mut parser, AllowedNumericType::All, function).ok()?.node
            } else {
                CalcNode::parse_length_or_percentage(&context, &mut parser, AllowedNumericType::All, function, AllowAnchorPositioningFunctions::No).ok()?.0.node
            };
            // (…nor is one of a function nothing here resolves: a sibling's)
            Some(Self(node)).filter(|math| parser.is_exhausted() && math.px(|number, _| Some(number)).is_some())
        };
        parsed(false).or_else(|| parsed(true))
    }
    pub(crate) fn text(&self) -> String {
        self.0.to_css_string()
    }
    pub(crate) fn px(&self, mut px: impl FnMut(f64, usize) -> Option<f64>) -> Option<f64> {
        let mut user_units = |number: f32, unit: &str| {
            let at = UNITS.iter().position(|u| *u == unit).ok_or(())?;
            // (…a number that is none 0, and an infinite one the greatest: CSS Values 4 §10.9)
            let number = if number.is_nan() { 0.0 } else { f64::from(number).clamp(f64::from(f32::MIN), f64::from(f32::MAX)) };
            Ok(Leaf::Length(NoCalcLength::from_px((px(number, at).ok_or(())?) as f32)))
        };
        let resolved = self.0.resolve_map(|leaf| match leaf {
            Leaf::Number(_) => Ok(leaf.clone()),
            Leaf::Length(l) => user_units(l.unitless_value(), l.unit()),
            Leaf::Percentage(p) => user_units(p.get() * 100.0, "%"),
            _ => Err(()),
        });
        match resolved.ok()? {
            Leaf::Length(l) => Some(f64::from(l.unitless_value())),
            Leaf::Number(n) => Some(f64::from(n.value())),
            _ => None,
        }
        .map(|px: f64| px.clamp(f64::from(f32::MIN), f64::from(f32::MAX)))
    }
}

// What an element's lengths are resolved by: its style and what else its document gives — in an image, which has none of a
// page's, the initial font and a viewport of no size (Chrome and Firefox).
#[derive(Clone, Copy, Default)]
pub(crate) struct Lengths<'a> {
    pub(crate) arena: Option<&'a RealmArena>,
    pub(crate) style: Option<&'a ComputedValues>,
    // …and the parent of the element, whose query containers a container's units are of.
    parent: Option<NodeId>,
}
impl<'a> Lengths<'a> {
    pub(crate) fn new(arena: &'a RealmArena, style: Option<&'a ComputedValues>) -> Self {
        Self { arena: Some(arena), style, parent: None }
    }
    pub(crate) fn of(self, n: &NodeData) -> Self {
        Self { parent: n.parent, ..self }
    }
    // The length the attribute `name` of `n` is, in user units, a percentage of `basis`; none where absent or no length.
    pub(crate) fn attr(&self, n: &NodeData, name: &str, basis: f64) -> Option<f64> {
        self.of(n).px(n.shown_attr(name)?, basis)
    }
    pub(crate) fn px(&self, text: &str, basis: f64) -> Option<f64> {
        let text = text.trim_ascii();
        let user_units = |number: f64, unit: usize| match UNITS[unit] {
            "" => Some(number),
            "%" => Some(number * basis / 100.0),
            unit => Some(number * self.unit(unit)?),
        };
        match length(text) {
            Some([number, unit]) => user_units(number, unit as usize),
            None => Math::of(text)?.px(user_units),
        }
    }
    // …and one that has nothing to be a percentage of: an `<svg>`'s natural width, which a percentage is none of.
    pub(crate) fn declared(&self, text: &str) -> Option<f64> {
        self.px(text, f64::NAN).filter(|px| !px.is_nan())
    }
    // The user units one of `unit` is, but for a percent's: none for a unit there is nothing here to resolve by.
    pub(crate) fn unit(&self, unit: &str) -> Option<f64> {
        if let Some(px) = absolute(unit) {
            return Some(px);
        }
        if let Some(side) = unit.strip_prefix("cq") {
            return self.container_unit(side);
        }
        if unit.contains('v') {
            return self.viewport_unit(unit);
        }
        match unit.strip_prefix('r') {
            Some(unit) => self.font_unit(self.arena.and_then(root_style).as_deref(), unit),
            None => self.font_unit(self.style, unit),
        }
    }
    // …of the font of `style`, its size alone asked for where that is all there is to the unit.
    fn font_unit(&self, style: Option<&ComputedValues>, unit: &str) -> Option<f64> {
        const INITIAL_SIZE: f64 = 16.0;
        let size = style.map_or(INITIAL_SIZE, crate::svg_geometry::font_size);
        if unit == "em" {
            return Some(size);
        }
        let figures = match (self.arena, style) {
            (Some(arena), Some(style)) => crate::style_fonts::figures(&arena.faces, style),
            _ => crate::style_fonts::initial_figures(),
        };
        Some(figures.map_or_else(|| if matches!(unit, "ex" | "ch") { size / 2.0 } else { size }, |f| f.unit(unit) / f.zoom))
    }
    // …of the query containers the element is in, the small viewport where it is in none (CSS Conditional 5 §6).
    fn container_unit(&self, side: &str) -> Option<f64> {
        let vertical = self.style.is_some_and(|s| s.writing_mode.is_vertical());
        let sized = |block: bool| {
            let axis = if block != vertical { Axis::Vertical } else { Axis::Horizontal };
            let held = self.arena.and_then(|arena| crate::container_queries::size_around(arena, self.parent, axis));
            held.map(|size| size / 100.0).or_else(|| self.viewport_unit(if block { "svb" } else { "svi" }))
        };
        match side {
            "w" => sized(vertical),
            "h" => sized(!vertical),
            "i" => sized(false),
            "b" => sized(true),
            "min" => Some(sized(false)?.min(sized(true)?)),
            _ => Some(sized(false)?.max(sized(true)?)),
        }
    }
    // …and of the viewport, the small, the large and the dynamic one (Chrome; Firefox takes no `vi` nor `vb` here, nor any of
    // the three).
    fn viewport_unit(&self, unit: &str) -> Option<f64> {
        let side = ["sv", "lv", "dv", "v"].iter().find_map(|prefix| unit.strip_prefix(prefix))?;
        let [w, h] = self.arena.map_or([0.0; 2], |arena| arena.window_viewport.size());
        let vertical = self.style.is_some_and(|s| s.writing_mode.is_vertical());
        let size = match side {
            "w" => w,
            "h" => h,
            "i" => if vertical { h } else { w },
            "b" => if vertical { w } else { h },
            "min" => w.min(h),
            _ => w.max(h),
        };
        Some(size / 100.0)
    }
}
// …and one that is so many whatever the element, an absolute unit's or a number's.
pub(crate) fn absolute(unit: &str) -> Option<f64> {
    Some(match unit {
        "" | "px" => 1.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "q" => 96.0 / 101.6,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        _ => return None,
    })
}
fn root_style(arena: &RealmArena) -> Option<style::servo_arc::Arc<ComputedValues>> {
    crate::style::primary_style(arena, crate::scroll_boxes::viewport_box(arena, arena.cur())?)
}
// …and what is no length: a number — a `pathLength`, the `dx` of a filter primitive — or, a stop's `offset`, that or a
// percentage of 1.
pub(crate) fn number(text: &str) -> Option<f64> {
    length(text.trim_ascii()).and_then(|[number, unit]| (unit == 0.0).then_some(number))
}
pub(crate) fn number_or_percentage(text: &str) -> Option<f64> {
    number(text).or_else(|| length(text.trim_ascii()).and_then(|[number, unit]| (unit == 1.0).then_some(number / 100.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_length_that_is_a_math_function() {
        // (…an em 20 user units, a percent 2)
        let px = |number: f64, unit: usize| match UNITS[unit] {
            "px" => Some(number),
            "em" => Some(number * 20.0),
            "%" => Some(number * 2.0),
            _ => None,
        };
        let read = |s: &str| Math::of(s).map(|m| (m.text(), m.px(px)));
        let math = |text: &str, px: f64| Some((text.to_owned(), Some(px)));
        assert_eq!(read(" calc( 50% + 10px ) "), math("calc(50% + 10px)", 110.0));
        assert_eq!((read("min(1em, 5px)"), read("calc(-5px)"), read("calc(3 * 2)")), (math("min(1em, 5px)", 5.0), math("calc(-5px)", -5.0), math("calc(6)", 6.0)));
        assert_eq!(read("calc(1em + 1vw)").and_then(|(_, px)| px), None);
        for bad in ["calc(1px + 2deg)", "calc(5px + 3)", "calc(5px) 3", "calc(5px", "var(--x)", "env(x)", "10px", "auto", "", "calc(1px * sibling-index())"] {
            assert!(Math::of(bad).is_none(), "{bad}");
        }
    }
}
