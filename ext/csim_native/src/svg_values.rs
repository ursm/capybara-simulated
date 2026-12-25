// The values of SVG's list attributes (SVG 2 §4.5.4), parsed and written for the objects the bindings make of them
// (svg-values.js): a `points`'s, a `transform`'s, and the numbers and lengths of a text's or a filter primitive's. An
// attribute that is not of its grammar is the empty list, as it is to Chrome and Firefox.

use crate::dom::{f64_arg, f64_array, realm, realm_id, register, NodeId};
use crate::svg_geometry::{number_list, then, transform_functions, Affine, TransformFunction, IDENTITY};

// An SVGTransform's numbers, flat: its type (`SVG_TRANSFORM_*`), its angle, the centre it turns about, its matrix.
const TRANSFORM_NUMBERS: usize = 10;
type TransformNumbers = [f64; TRANSFORM_NUMBERS];

fn transform_numbers(function: &TransformFunction) -> TransformNumbers {
    use TransformFunction::{Matrix, Rotate, Scale, SkewX, SkewY, Translate};
    let (kind, angle, cx, cy) = match *function {
        Matrix(_) => (1.0, 0.0, 0.0, 0.0),
        Translate(..) => (2.0, 0.0, 0.0, 0.0),
        Scale(..) => (3.0, 0.0, 0.0, 0.0),
        Rotate(angle, cx, cy) => (4.0, angle, cx, cy),
        SkewX(angle) => (5.0, angle, 0.0, 0.0),
        SkewY(angle) => (6.0, angle, 0.0, 0.0),
    };
    let [a, b, c, d, e, f] = function.matrix();
    [kind, angle, cx, cy, a, b, c, d, e, f]
}
fn matrix_of(t: &[f64]) -> Affine {
    [t[4], t[5], t[6], t[7], t[8], t[9]]
}
// …the function they are, of `setTranslate(x, y)`'s kind: `x`, `y` and `z` its arguments, those it takes.
fn function_of(kind: u32, [x, y, z]: [f64; 3]) -> TransformFunction {
    match kind {
        2 => TransformFunction::Translate(x, y),
        3 => TransformFunction::Scale(x, y),
        4 => TransformFunction::Rotate(x, y, z),
        5 => TransformFunction::SkewX(x),
        _ => TransformFunction::SkewY(x),
    }
}

// A number as an attribute is written with it: six significant digits of its single-precision value, as `%g` has them
// (Firefox's; Chrome's but for the exponent's own digits).
fn number_text(v: f64) -> String {
    let v = f64::from(v as f32);
    if v == 0.0 || !v.is_finite() {
        return "0".to_owned();
    }
    let scientific = format!("{v:.5e}");
    let Some((mantissa, exponent)) = scientific.split_once('e') else { return scientific };
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trimmed = |s: &str| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s.to_owned() };
    if (-4..6).contains(&exponent) {
        return trimmed(&format!("{v:.*}", (5 - exponent) as usize));
    }
    format!("{}e{}{:02}", trimmed(mantissa), if exponent < 0 { '-' } else { '+' }, exponent.abs())
}
fn texts(numbers: &[f64], separator: &str) -> String {
    numbers.iter().map(|&n| number_text(n)).collect::<Vec<_>>().join(separator)
}
// A transform as a function of its type, the numbers it need not say left out.
fn transform_text(t: &[f64]) -> String {
    let (angle, centre, [a, _, _, d, x, y]) = (t[1], &t[2..4], matrix_of(t));
    match t[0] as u32 {
        2 if y == 0.0 => format!("translate({})", number_text(x)),
        2 => format!("translate({})", texts(&[x, y], ", ")),
        3 if a == d => format!("scale({})", number_text(a)),
        3 => format!("scale({})", texts(&[a, d], ", ")),
        4 if centre == [0.0, 0.0] => format!("rotate({})", number_text(angle)),
        4 => format!("rotate({})", texts(&[angle, centre[0], centre[1]], ", ")),
        5 => format!("skewX({})", number_text(angle)),
        6 => format!("skewY({})", number_text(angle)),
        _ => format!("matrix({})", texts(&matrix_of(t), ", ")),
    }
}

// The units a length of these lists has: those SVGLength numbers from 1 (`SVG_LENGTHTYPE_*`, a number's none), and after
// them the ones it knows no number of: the rest of CSS's (Values 4 §6), but for a container's.
const UNITS: [&str; 45] = [
    "", "%", "em", "ex", "px", "cm", "mm", "in", "pt", "pc", "q", "ch", "cap", "ic", "lh", "rem", "rex", "rch", "rcap", "ric", "rlh",
    "vw", "vh", "vi", "vb", "vmin", "vmax", "svw", "svh", "svi", "svb", "svmin", "svmax", "lvw", "lvh", "lvi", "lvb", "lvmin", "lvmax",
    "dvw", "dvh", "dvi", "dvb", "dvmin", "dvmax",
];
// A length as [its number, its unit's place in `UNITS`].
fn length(s: &str) -> Option<[f64; 2]> {
    let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.')).len();
    // (…an exponent of digits alone: `3em` is three ems)
    let exponent = s[digits..].strip_prefix(['e', 'E']).map_or(0, |rest| {
        let unsigned = rest.strip_prefix(['+', '-']).unwrap_or(rest);
        let count = unsigned.len() - unsigned.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if count == 0 { 0 } else { 1 + rest.len() - unsigned.len() + count }
    });
    let (number, unit) = s.split_at(digits + exponent);
    let at = UNITS.iter().position(|u| u.eq_ignore_ascii_case(unit))?;
    let numbers = number_list(number)?;
    (numbers.len() == 1).then(|| [numbers[0], at as f64])
}
fn lengths(s: &str) -> Option<Vec<f64>> {
    let s = s.trim_ascii();
    if s.is_empty() {
        return Some(Vec::new());
    }
    let items: Option<Vec<[f64; 2]>> = s.split(',').flat_map(|part| {
        // (…one comma at most between two: an empty part none of a length)
        let words: Vec<&str> = part.split_ascii_whitespace().collect();
        if words.is_empty() { vec![""] } else { words }
    }).map(length).collect();
    items.map(|items| items.concat())
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "svgPoints", points_op);
    register(scope, ns, "svgPointsText", points_text_op);
    register(scope, ns, "svgNumbers", numbers_op);
    register(scope, ns, "svgNumberText", number_text_op);
    register(scope, ns, "svgTransforms", transforms_op);
    register(scope, ns, "svgTransformsText", transforms_text_op);
    register(scope, ns, "svgTransform", transform_op);
    register(scope, ns, "svgTransformsProduct", transforms_product_op);
    register(scope, ns, "svgLengths", lengths_op);
    register(scope, ns, "svgStrings", strings_op);
    register(scope, ns, "svgUnitText", unit_text_op);
    register(scope, ns, "svgUnitPx", unit_px_op);
}

fn text_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> String {
    args.get(0).to_rust_string_lossy(scope)
}
fn set_text(scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>, text: &str) {
    if let Some(s) = v8::String::new(scope, text) {
        rv.set(s.into());
    }
}
// __dom.svgPoints(text) -> [x, y, …] of a `points`, a last x with no y of none.
fn points_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let numbers = point_numbers(&text_arg(scope, &args));
    rv.set(f64_array(scope, &numbers).into());
}
// …a last one with no `y` left out, its comma with it.
fn point_numbers(text: &str) -> Vec<f64> {
    let text = text.trim_ascii();
    let halved = text.strip_suffix(',').and_then(number_list).filter(|numbers| numbers.len() % 2 == 1);
    let mut numbers = halved.or_else(|| number_list(text)).unwrap_or_default();
    numbers.truncate(numbers.len() / 2 * 2);
    numbers
}
// __dom.svgPointsText([x, y, …]) -> the attribute of them: `x,y x,y`.
fn points_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = f64_arg(args.get(0)).chunks_exact(2).map(|p| texts(p, ",")).collect::<Vec<_>>().join(" ");
    set_text(scope, &mut rv, &text);
}
// __dom.svgNumbers(text) -> the numbers of a list of them; __dom.svgNumberText(number) -> one as it is written.
fn numbers_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let numbers = number_list(&text_arg(scope, &args)).unwrap_or_default();
    rv.set(f64_array(scope, &numbers).into());
}
fn number_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = number_text(args.get(0).number_value(scope).unwrap_or(0.0));
    set_text(scope, &mut rv, &text);
}
// __dom.svgTransforms(text) -> the numbers of each function of a transform list (`TransformNumbers`), one after another.
fn transforms_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let functions = transform_functions(&text_arg(scope, &args)).unwrap_or_default();
    let numbers: Vec<f64> = functions.iter().flat_map(transform_numbers).collect();
    rv.set(f64_array(scope, &numbers).into());
}
// __dom.svgTransformsText(numbers) -> the attribute of the transforms they are.
fn transforms_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = f64_arg(args.get(0)).chunks_exact(TRANSFORM_NUMBERS).map(transform_text).collect::<Vec<_>>().join(" ");
    set_text(scope, &mut rv, &text);
}
// __dom.svgTransform(type, x, y, z) -> the numbers of the function of `type` of those arguments (`function_of`).
fn transform_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let kind = args.get(0).uint32_value(scope).unwrap_or(0);
    let numbers = [1, 2, 3].map(|i| args.get(i)).map(|v| if v.is_undefined() { 0.0 } else { v.number_value(scope).unwrap_or(0.0) });
    rv.set(f64_array(scope, &transform_numbers(&function_of(kind, numbers))).into());
}
// __dom.svgTransformsProduct(numbers) -> the numbers of the one matrix the transforms they are come to, in order.
fn transforms_product_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let product = f64_arg(args.get(0)).chunks_exact(TRANSFORM_NUMBERS).fold(IDENTITY, |m, t| then(&m, &matrix_of(t)));
    rv.set(f64_array(scope, &transform_numbers(&TransformFunction::Matrix(product))).into());
}
// __dom.svgLengths(text) -> [number, unit, …] of a list of lengths, `unit` its place in `UNITS`; null for text that is
// none — which a list has as empty, and one length's `valueAsString` refuses.
fn lengths_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    match lengths(&text_arg(scope, &args)) {
        Some(numbers) => rv.set(f64_array(scope, &numbers).into()),
        None => rv.set_null(),
    }
}
// __dom.svgStrings(text, commas) -> the strings of a list of them: its tokens, white space between, or (`commas`) what is
// between its commas.
fn strings_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = text_arg(scope, &args);
    let strings: Vec<&str> = if args.get(1).is_true() { text.split(',').map(str::trim_ascii).collect() } else { text.split_ascii_whitespace().collect() };
    let items: Vec<v8::Local<v8::Value>> = strings.iter().filter_map(|s| v8::String::new(scope, s)).map(Into::into).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.svgUnitText(unit) -> the unit at that place in `UNITS`.
fn unit_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let at = args.get(0).uint32_value(scope).unwrap_or(0) as usize;
    set_text(scope, &mut rv, UNITS.get(at).copied().unwrap_or_default());
}
// __dom.svgUnitPx(element, unit, axis) -> how many user units one of `unit` is for a length of `element` along `axis` (0
// horizontal, 1 vertical); NaN for one relative to an element there is none of, or that is in no viewport.
fn unit_px_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let unit = UNITS.get(args.get(1).uint32_value(scope).unwrap_or(0) as usize).copied().unwrap_or_default();
    let axis = usize::from(args.get(2).uint32_value(scope) == Some(1));
    let id = crate::node_handle::node_arg(scope, args.get(0));
    let cid = realm_id(scope);
    let px = match unit {
        "%" => id.and_then(|id| crate::svg_geometry::percent_in(realm(scope, cid), id, axis)),
        _ if FONT_UNITS.contains(&unit) => id.and_then(|id| font_unit_px(scope, args.get(0), id, unit)),
        _ => viewport_unit_px(scope, id, unit).or_else(|| crate::svg_geometry::unit_px(unit, None, 0.0)),
    };
    rv.set_double(px.unwrap_or(f64::NAN));
}
const FONT_UNITS: [&str; 12] = ["em", "ex", "ch", "cap", "ic", "lh", "rem", "rex", "rch", "rcap", "ric", "rlh"];
// …of a unit of `id`'s font's, or of its root element's (`rem` …), as either is with no `zoom`; none where it has no style.
fn font_unit_px(scope: &mut v8::PinScope<'_, '_>, element: v8::Local<'_, v8::Value>, id: NodeId, unit: &str) -> Option<f64> {
    let cid = realm_id(scope);
    let root = unit.starts_with('r');
    let doc = crate::dom::node_document(scope, id)?;
    let of = if root { crate::scroll_boxes::document_element(realm(scope, cid), doc)? } else { id };
    let zoom = f64::from(crate::style::primary_style(realm(scope, cid), of)?.effective_zoom.value());
    let font = crate::canvas_state::font_base(scope, element, root);
    let px = match unit.strip_prefix('r').unwrap_or(unit) {
        "em" => font.size,
        "ex" => font.ex,
        "ch" => font.ch,
        "cap" => font.cap,
        "ic" => font.ic,
        _ => font.line,
    };
    Some(px / zoom)
}
// …and of the viewport's, which is the small, the large and the dynamic one; none for another's.
fn viewport_unit_px(scope: &mut v8::PinScope<'_, '_>, id: Option<NodeId>, unit: &str) -> Option<f64> {
    let side = ["sv", "lv", "dv", "v"].iter().find_map(|prefix| unit.strip_prefix(prefix))?;
    let [w, h] = crate::viewport::here(scope);
    let cid = realm_id(scope);
    let vertical = id.and_then(|id| crate::style::primary_style(realm(scope, cid), id)).is_some_and(|s| s.writing_mode.is_vertical());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_out_a_point_of_one_number() {
        for (text, count) in [("0,0 100,0 20", 4), ("0,0 100,0 20 ,", 4), ("0,0 100,0,", 0), ("0,0 5 x", 0), (",0,0", 0), (",", 0), ("", 0)] {
            assert_eq!(point_numbers(text).len(), count, "{text}");
        }
    }
    #[test]
    fn writes_six_digits_of_a_number() {
        let cases = [
            (0.1, "0.1"), (1.0 / 3.0, "0.333333"), (1e7, "1e+07"), (123_456.789, "123457"), (1e-7, "1e-07"), (-0.0, "0"),
            (16_777_217.0, "1.67772e+07"), (1e21, "1e+21"), (-2.5, "-2.5"), (100_000.0, "100000"), (0.0001, "0.0001"), (999_999.9, "1e+06"),
        ];
        for (v, text) in cases {
            assert_eq!(number_text(v), text);
        }
    }

    #[test]
    fn reads_a_transform_list_and_writes_it() {
        let read = |s: &str| transform_functions(s).map(|f| f.iter().map(|f| transform_text(&transform_numbers(f))).collect::<Vec<_>>().join(" "));
        assert_eq!(read("rotate(30 1,2) translate(5),scale(2)skewX( 3 )").as_deref(), Some("rotate(30, 1, 2) translate(5) scale(2) skewX(3)"));
        assert_eq!(read(" translate ( 1 , 2 ) scale(1 3)").as_deref(), Some("translate(1, 2) scale(1, 3)"));
        assert_eq!(read("").as_deref(), Some(""));
        for bad in ["rotate(30 1)", "foo(1)", "translate(1) foo(2)", "none", "translate(1px)", "scale(2)translate(1", "translate(1,2),", "translate(1,2) , , scale(2)", ",scale(2)", "translate(1,,2)", "translate()", "Translate(1)"] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }

    #[test]
    fn reads_lengths_and_numbers() {
        assert_eq!(lengths("10 20%,3em"), Some(vec![10.0, 0.0, 20.0, 1.0, 3.0, 2.0]));
        assert_eq!(lengths("1e2px -2e-1Q"), Some(vec![100.0, 4.0, -0.2, 10.0]));
        assert_eq!((lengths(""), lengths("1 x"), lengths("1,,2"), lengths("1,"), lengths("1 px")), (Some(vec![]), None, None, None, None));
        assert_eq!(number_list("1e1 -2-3.5.5"), Some(vec![10.0, -2.0, -3.5, 0.5]));
        assert_eq!((number_list("1 2 x 3"), number_list(",1,2"), number_list("1,2,"), number_list("1,,2")), (None, None, None, None));
        assert_eq!(number_list("  1 2  "), Some(vec![1.0, 2.0]));
        // (…a digit after the point, and a single-precision number)
        assert_eq!((number_list("5. 1"), number_list("1.e2"), number_list("1e39"), lengths("5.em")), (None, None, None, None));
        assert_eq!(number_list(".5 1e38"), Some(vec![0.5, 1e38]));
    }
}
