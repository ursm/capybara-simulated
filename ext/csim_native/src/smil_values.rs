// What an animation element makes of its attributes at a point of its simple duration (SVG Animations §4, SMIL Animation §3.2):
// the values it goes through (`values`, or `from`, `to` and `by`), the way it goes from one to the next (`calcMode`,
// `keyTimes`, `keySplines`), and what it adds to (`additive`, `accumulate`) — of values of any kind (`Domain`), an attribute's
// (`Attribute`) here, a CSS property's in smil_style.rs.

use crate::smil_timing::Sample;
use crate::svg_geometry::number_list;
use crate::svg_lengths::{dimension, length, Math, UNITS as UNITS_OF_LENGTHS};
use crate::svg_values::{lengths, ANGLE_UNITS};

// The values of an attribute or a property: read, and what is between two of them, their sum and how far apart they are —
// none where such values have none.
pub(crate) trait Domain {
    type Value: Clone;
    fn parse(&self, text: &str) -> Option<Self::Value>;
    fn mix(&self, from: &Self::Value, to: &Self::Value, at: f64) -> Option<Self::Value>;
    fn sum(&self, a: &Self::Value, b: &Self::Value) -> Option<Self::Value>;
    // …what an animation shows that adds `own` to what is `under` it.
    fn over(&self, under: &Self::Value, own: &Self::Value) -> Option<Self::Value> {
        self.sum(under, own)
    }
    fn times(&self, value: &Self::Value, count: f64) -> Option<Self::Value>;
    fn distance(&self, a: &Self::Value, b: &Self::Value) -> Option<f64>;
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Form {
    Set,
    Values,
    FromTo,
    FromBy,
    By,
    To,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Calc {
    Discrete,
    Linear,
    Paced,
    Spline,
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Function {
    form: Form,
    keys: Vec<String>,
    pub(crate) calc: Calc,
    key_times: Option<Vec<f64>>,
    splines: Vec<[f64; 4]>,
    additive: bool,
    accumulate: bool,
}

// A list of the attribute grammar's, a `;` after its last item left out.
fn items(list: &str) -> Vec<&str> {
    let mut items: Vec<&str> = list.split(';').map(str::trim_ascii).collect();
    if items.len() > 1 && items.last() == Some(&"") {
        items.pop();
    }
    items
}
// The fractions of a `keyTimes` or a `keyPoints`: none for a list with anything else in it.
pub(crate) fn fractions(list: &str) -> Option<Vec<f64>> {
    items(list).into_iter().map(|item| crate::svg_lengths::number(item).filter(|v| (0.0..=1.0).contains(v))).collect()
}
fn splines(list: &str) -> Option<Vec<[f64; 4]>> {
    let spline = |item: &str| <[f64; 4]>::try_from(number_list(item)?).ok().filter(|s| s.iter().all(|v| (0.0..=1.0).contains(v)));
    items(list).into_iter().map(spline).collect()
}

impl Function {
    // None for one that does nothing, whatever it is of: with no value to go to, or with key times or splines that are in error
    // ("the animation has no effect").
    // …`along` a path, whose points are its values.
    pub(crate) fn parse<'a>(tag: &str, along: bool, attr: impl Fn(&str) -> Option<&'a str>) -> Option<Function> {
        let of = |names: &[&str]| names.iter().filter_map(|name| attr(name)).map(|v| v.trim_ascii().to_owned()).collect::<Vec<String>>();
        let (form, keys) = match ["values", "from", "to", "by"].map(|name| attr(name).is_some()) {
            _ if along => (Form::Values, Vec::new()),
            _ if tag == "set" => (Form::Set, of(&["to"])),
            [true, ..] => (Form::Values, items(attr("values")?).into_iter().map(str::to_owned).collect()),
            [_, true, true, _] => (Form::FromTo, of(&["from", "to"])),
            [_, true, _, true] => (Form::FromBy, of(&["from", "by"])),
            [_, _, true, _] => (Form::To, of(&["to"])),
            [_, _, _, true] => (Form::By, of(&["by"])),
            _ => return None,
        };
        if keys.is_empty() && !along {
            return None;
        }
        let calc = match attr("calcMode").map(str::trim_ascii) {
            Some("discrete") => Calc::Discrete,
            Some("linear") => Calc::Linear,
            Some("paced") => Calc::Paced,
            Some("spline") => Calc::Spline,
            _ if tag == "animateMotion" => Calc::Paced,
            _ => Calc::Linear,
        };
        // ("…if calcMode is "paced", then the keyTimes attribute is ignored")
        let key_times = match attr("keyTimes").filter(|_| calc != Calc::Paced && form != Form::Set) {
            Some(list) => Some(fractions(list)?),
            None => None,
        };
        Some(Function {
            form,
            keys,
            calc,
            key_times,
            splines: if calc == Calc::Spline { splines(attr("keySplines")?)? } else { Vec::new() },
            additive: attr("additive").map(str::trim_ascii) == Some("sum"),
            accumulate: attr("accumulate").map(str::trim_ascii) == Some("sum"),
        })
    }
    // Whether its key times and splines are of so many values ("there must be exactly as many values in the keyTimes list as in
    // the values list", the first 0 and — where it is gone to and not jumped to — the last 1; "one fewer sets of control points").
    pub(crate) fn fits(&self, count: usize) -> bool {
        let times = self.key_times.as_ref().is_none_or(|times| {
            times.len() == count && times[0] == 0.0 && times.is_sorted() && (self.calc == Calc::Discrete || count == 1 || times[count - 1] == 1.0)
        });
        times && (self.calc != Calc::Spline || self.splines.len() == count - 1)
    }
    pub(crate) fn has_key_times(&self) -> bool {
        self.key_times.is_some()
    }
    // Which of `count` values is shown at `progress`, where they are jumped between.
    pub(crate) fn step(&self, count: usize, progress: f64) -> usize {
        match &self.key_times {
            Some(times) => times.iter().rposition(|&t| t <= progress).unwrap_or(0),
            None => ((progress * count as f64) as usize).min(count - 1),
        }
    }
    // …and else between which two, and how far from the first to the second; `distances` each value's from the one before it.
    pub(crate) fn between(&self, count: usize, progress: f64, distances: impl FnOnce() -> Option<Vec<f64>>) -> (usize, f64) {
        let last = count - 1;
        if last == 0 {
            return (0, 0.0);
        }
        let paced = (self.calc == Calc::Paced).then(distances).flatten();
        let times = paced.as_ref().map(|distances| {
            let total: f64 = distances.iter().sum();
            let mut so_far = 0.0;
            let ends = distances.iter().map(|d| {
                so_far += d;
                if total > 0.0 { so_far / total } else { 1.0 }
            });
            std::iter::once(0.0).chain(ends).collect::<Vec<f64>>()
        });
        let (at, t) = match times.as_ref().or(self.key_times.as_ref()) {
            Some(times) => {
                let at = times.iter().rposition(|&t| t <= progress).unwrap_or(0).min(last - 1);
                let span = times[at + 1] - times[at];
                (at, if span > 0.0 { ((progress - times[at]) / span).min(1.0) } else { 1.0 })
            }
            None => {
                let at = ((progress * last as f64) as usize).min(last - 1);
                (at, progress * last as f64 - at as f64)
            }
        };
        match self.splines.get(at) {
            Some(&[x1, y1, x2, y2]) => (at, style::bezier::Bezier::calculate_bezier_output(t, 1e-7, x1 as f32, y1 as f32, x2 as f32, y2 as f32)),
            None => (at, t),
        }
    }

    // Whether what it shows stands on what is under it, where such values add up.
    pub(crate) fn adds(&self) -> bool {
        match self.form {
            Form::By => true,
            Form::Set | Form::To => false,
            Form::Values | Form::FromTo | Form::FromBy => self.additive,
        }
    }
    // Its values, over `under`: None where one is none of `domain`.
    pub(crate) fn values<D: Domain>(&self, domain: &D, under: impl FnOnce() -> Option<D::Value>) -> Option<Vec<D::Value>> {
        let mut values: Vec<D::Value> = self.keys.iter().map(|key| domain.parse(key)).collect::<Option<_>>()?;
        match self.form {
            Form::Set | Form::Values | Form::FromTo => {}
            Form::FromBy => values[1] = domain.sum(&values[0], &values[1])?,
            Form::By => values.insert(0, domain.times(&values[0], 0.0)?),
            Form::To => values.insert(0, under().unwrap_or_else(|| values[0].clone())),
        }
        Some(values)
    }
    // How many times over what it has come to at its end is added, `iteration` iterations in.
    pub(crate) fn accumulated(&self, iteration: u64) -> Option<f64> {
        (self.accumulate && iteration > 0 && !matches!(self.form, Form::Set | Form::To)).then_some(iteration as f64)
    }
    // What it shows by itself at `sample`: over `under` where it is a `to` animation, and none where it has no effect.
    pub(crate) fn own<D: Domain>(&self, domain: &D, sample: &Sample, under: impl FnOnce() -> Option<D::Value>) -> Option<D::Value> {
        let values = self.values(domain, under)?;
        if self.form == Form::Set {
            return values.into_iter().next();
        }
        if !self.fits(values.len()) {
            return None;
        }
        let gone_to = || {
            let distances = || values.windows(2).map(|pair| domain.distance(&pair[0], &pair[1])).collect::<Option<Vec<f64>>>();
            let (at, t) = self.between(values.len(), sample.progress, distances);
            if values.len() == 1 { Some(values[0].clone()) } else { domain.mix(&values[at], &values[at + 1], t) }
        };
        let shown = if self.calc == Calc::Discrete { None } else { gone_to() };
        // ("…if the attribute does not support linear interpolation …, the calcMode attribute is ignored and discrete
        // interpolation is used")
        let shown = shown.unwrap_or_else(|| values[self.step(values.len(), sample.progress)].clone());
        let before = self.accumulated(sample.iteration).and_then(|count| domain.times(values.last()?, count));
        Some(before.and_then(|before| domain.sum(&before, &shown)).unwrap_or(shown))
    }
    // …and over `under`.
    pub(crate) fn show<D: Domain>(&self, domain: &D, sample: &Sample, under: Option<&D::Value>) -> Option<D::Value> {
        let own = self.own(domain, sample, || under.cloned())?;
        match under.filter(|_| self.adds()) {
            Some(under) => domain.over(under, &own).or_else(|| (self.form != Form::By).then_some(own)),
            None => Some(own),
        }
    }
}

// The kinds of the attributes that are no CSS property's (SVG 2 §4.2's data types), and what one is with no such attribute.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    Length(Axis),
    Lengths(Axis),
    // A number, so many of them, or any number of them; the integers of one written so.
    Numbers { count: Count, integers: bool },
    // A number, or a percentage of 1.
    Fraction,
    Points,
    Angle,
    Keyword(&'static [&'static str]),
    AspectRatio,
    Text,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Count {
    One,
    // …one written once where the second is the same.
    Pair,
    Four,
    Any,
}
pub(crate) use crate::svg_geometry::Axis;

const PRIMITIVES: [&str; 17] = [
    "feBlend", "feColorMatrix", "feComponentTransfer", "feComposite", "feConvolveMatrix", "feDiffuseLighting", "feDisplacementMap",
    "feDropShadow", "feFlood", "feGaussianBlur", "feImage", "feMerge", "feMorphology", "feOffset", "feSpecularLighting", "feTile",
    "feTurbulence",
];
const BOXES: [&str; 7] = ["rect", "svg", "use", "image", "foreignObject", "pattern", "symbol"];
const TEXTS: [&str; 2] = ["text", "tspan"];
const UNITS: Kind = Kind::Keyword(&["userSpaceOnUse", "objectBoundingBox"]);
const NUMBER: Kind = Kind::Numbers { count: Count::One, integers: false };
const NUMBERS: Kind = Kind::Numbers { count: Count::Any, integers: false };
const PAIR: Kind = Kind::Numbers { count: Count::Pair, integers: false };
const INTEGER: Kind = Kind::Numbers { count: Count::One, integers: true };

// The kind of the attribute `name` of an element `tag`, and its initial value: None for one that is not animated so.
pub(crate) fn kind(tag: &str, name: &str) -> Option<(Kind, &'static str)> {
    use Axis::*;
    let primitive = PRIMITIVES.contains(&tag);
    let region = matches!(tag, "mask" | "filter");
    let light = matches!(tag, "fePointLight" | "feSpotLight");
    let function = matches!(tag, "feFuncR" | "feFuncG" | "feFuncB" | "feFuncA");
    let linear = tag == "linearGradient";
    let round = matches!(tag, "circle" | "ellipse");
    let radial = tag == "radialGradient";
    let gradient = linear || radial;
    let lights = matches!(tag, "feDiffuseLighting" | "feSpecularLighting");
    Some(match name {
        "class" => (Kind::Text, ""),
        "x" | "dx" if TEXTS.contains(&tag) => (Kind::Lengths(Horizontal), ""),
        "y" | "dy" if TEXTS.contains(&tag) => (Kind::Lengths(Vertical), ""),
        "rotate" if TEXTS.contains(&tag) => (NUMBERS, ""),
        "x" if BOXES.contains(&tag) => (Kind::Length(Horizontal), "0"),
        "y" if BOXES.contains(&tag) => (Kind::Length(Vertical), "0"),
        "width" if BOXES.contains(&tag) => (Kind::Length(Horizontal), if tag == "svg" { "100%" } else { "0" }),
        "height" if BOXES.contains(&tag) => (Kind::Length(Vertical), if tag == "svg" { "100%" } else { "0" }),
        "x" if region || primitive => (Kind::Length(Horizontal), if region { "-10%" } else { "0%" }),
        "y" if region || primitive => (Kind::Length(Vertical), if region { "-10%" } else { "0%" }),
        "width" if region || primitive => (Kind::Length(Horizontal), if region { "120%" } else { "100%" }),
        "height" if region || primitive => (Kind::Length(Vertical), if region { "120%" } else { "100%" }),
        "x" | "y" | "z" if light => (NUMBER, "0"),
        "rx" if matches!(tag, "rect" | "ellipse") => (Kind::Length(Horizontal), "0"),
        "ry" if matches!(tag, "rect" | "ellipse") => (Kind::Length(Vertical), "0"),
        "cx" if round || radial => (Kind::Length(Horizontal), if radial { "50%" } else { "0" }),
        "cy" if round || radial => (Kind::Length(Vertical), if radial { "50%" } else { "0" }),
        "r" if tag == "circle" || radial => (Kind::Length(Neither), if radial { "50%" } else { "0" }),
        "fx" if radial => (Kind::Length(Horizontal), "50%"),
        "fy" if radial => (Kind::Length(Vertical), "50%"),
        "fr" if radial => (Kind::Length(Neither), "0%"),
        "x1" if tag == "line" || linear => (Kind::Length(Horizontal), "0"),
        "y1" | "y2" if tag == "line" || linear => (Kind::Length(Vertical), "0"),
        "x2" if tag == "line" || linear => (Kind::Length(Horizontal), if linear { "100%" } else { "0" }),
        "points" if matches!(tag, "polyline" | "polygon") => (Kind::Points, ""),
        "pathLength" if matches!(tag, "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon") => (NUMBER, "0"),
        "textLength" if TEXTS.contains(&tag) || tag == "textPath" => (Kind::Length(Horizontal), "0"),
        "lengthAdjust" if TEXTS.contains(&tag) || tag == "textPath" => (Kind::Keyword(&["spacing", "spacingAndGlyphs"]), "spacing"),
        "startOffset" if tag == "textPath" => (Kind::Length(Horizontal), "0"),
        "method" if tag == "textPath" => (Kind::Keyword(&["align", "stretch"]), "align"),
        "spacing" if tag == "textPath" => (Kind::Keyword(&["auto", "exact"]), "exact"),
        "side" if tag == "textPath" => (Kind::Keyword(&["left", "right"]), "left"),
        "viewBox" if matches!(tag, "svg" | "symbol" | "view" | "pattern" | "marker") => (Kind::Numbers { count: Count::Four, integers: false }, "0 0 0 0"),
        "preserveAspectRatio" if matches!(tag, "svg" | "symbol" | "view" | "pattern" | "marker" | "image" | "feImage") => (Kind::AspectRatio, "xMidYMid meet"),
        "href" | "xlink:href" if gradient || matches!(tag, "use" | "image" | "pattern" | "filter" | "feImage" | "textPath" | "a") => (Kind::Text, ""),
        "target" if tag == "a" => (Kind::Text, ""),
        "gradientUnits" if gradient => (UNITS, "objectBoundingBox"),
        "patternUnits" if tag == "pattern" => (UNITS, "objectBoundingBox"),
        "patternContentUnits" if tag == "pattern" => (UNITS, "userSpaceOnUse"),
        "clipPathUnits" if tag == "clipPath" => (UNITS, "userSpaceOnUse"),
        "maskUnits" if tag == "mask" => (UNITS, "objectBoundingBox"),
        "maskContentUnits" if tag == "mask" => (UNITS, "userSpaceOnUse"),
        "filterUnits" if tag == "filter" => (UNITS, "objectBoundingBox"),
        "primitiveUnits" if tag == "filter" => (UNITS, "userSpaceOnUse"),
        "spreadMethod" if gradient => (Kind::Keyword(&["pad", "reflect", "repeat"]), "pad"),
        "offset" if tag == "stop" => (Kind::Fraction, "0"),
        "refX" | "markerWidth" if tag == "marker" => (Kind::Length(Horizontal), if name == "refX" { "0" } else { "3" }),
        "refY" | "markerHeight" if tag == "marker" => (Kind::Length(Vertical), if name == "refY" { "0" } else { "3" }),
        "markerUnits" if tag == "marker" => (Kind::Keyword(&["userSpaceOnUse", "strokeWidth"]), "strokeWidth"),
        "orient" if tag == "marker" => (Kind::Angle, "0"),
        "in" if primitive || tag == "feMergeNode" => (Kind::Text, ""),
        "in2" if matches!(tag, "feBlend" | "feComposite" | "feDisplacementMap") => (Kind::Text, ""),
        "result" if primitive => (Kind::Text, ""),
        "mode" if tag == "feBlend" => (
            Kind::Keyword(&[
                "normal", "multiply", "screen", "darken", "lighten", "overlay", "color-dodge", "color-burn", "hard-light", "soft-light", "difference",
                "exclusion", "hue", "saturation", "color", "luminosity",
            ]),
            "normal",
        ),
        "type" if tag == "feColorMatrix" => (Kind::Keyword(&["matrix", "saturate", "hueRotate", "luminanceToAlpha"]), "matrix"),
        "type" if function => (Kind::Keyword(&["identity", "table", "discrete", "linear", "gamma"]), "identity"),
        "type" if tag == "feTurbulence" => (Kind::Keyword(&["fractalNoise", "turbulence"]), "turbulence"),
        "values" if tag == "feColorMatrix" => (NUMBERS, ""),
        "tableValues" if function => (NUMBERS, ""),
        "slope" | "amplitude" | "exponent" if function => (NUMBER, "1"),
        "intercept" | "offset" if function => (NUMBER, "0"),
        "operator" if tag == "feComposite" => (Kind::Keyword(&["over", "in", "out", "atop", "xor", "arithmetic", "lighter"]), "over"),
        "operator" if tag == "feMorphology" => (Kind::Keyword(&["erode", "dilate"]), "erode"),
        "k1" | "k2" | "k3" | "k4" if tag == "feComposite" => (NUMBER, "0"),
        "order" if tag == "feConvolveMatrix" => (Kind::Numbers { count: Count::Pair, integers: true }, "3"),
        "kernelMatrix" if tag == "feConvolveMatrix" => (NUMBERS, ""),
        "divisor" if tag == "feConvolveMatrix" => (NUMBER, "1"),
        "bias" if tag == "feConvolveMatrix" => (NUMBER, "0"),
        "targetX" | "targetY" if tag == "feConvolveMatrix" => (INTEGER, "0"),
        "edgeMode" if matches!(tag, "feConvolveMatrix" | "feGaussianBlur") => (Kind::Keyword(&["duplicate", "wrap", "none"]), if tag == "feGaussianBlur" { "none" } else { "duplicate" }),
        "preserveAlpha" if tag == "feConvolveMatrix" => (Kind::Keyword(&["false", "true"]), "false"),
        "kernelUnitLength" if lights || tag == "feConvolveMatrix" => (PAIR, "0"),
        "surfaceScale" if lights => (NUMBER, "1"),
        "diffuseConstant" if tag == "feDiffuseLighting" => (NUMBER, "1"),
        "specularConstant" if tag == "feSpecularLighting" => (NUMBER, "1"),
        "specularExponent" if matches!(tag, "feSpecularLighting" | "feSpotLight") => (NUMBER, "1"),
        "azimuth" | "elevation" if tag == "feDistantLight" => (NUMBER, "0"),
        "pointsAtX" | "pointsAtY" | "pointsAtZ" | "limitingConeAngle" if tag == "feSpotLight" => (NUMBER, "0"),
        "scale" if tag == "feDisplacementMap" => (NUMBER, "0"),
        "xChannelSelector" | "yChannelSelector" if tag == "feDisplacementMap" => (Kind::Keyword(&["R", "G", "B", "A"]), "A"),
        "stdDeviation" if matches!(tag, "feDropShadow" | "feGaussianBlur") => (PAIR, if tag == "feDropShadow" { "2" } else { "0" }),
        "dx" | "dy" if matches!(tag, "feDropShadow" | "feOffset") => (NUMBER, if tag == "feDropShadow" { "2" } else { "0" }),
        "radius" if tag == "feMorphology" => (PAIR, "0"),
        "baseFrequency" if tag == "feTurbulence" => (PAIR, "0"),
        "numOctaves" if tag == "feTurbulence" => (INTEGER, "1"),
        "seed" if tag == "feTurbulence" => (NUMBER, "0"),
        "stitchTiles" if tag == "feTurbulence" => (Kind::Keyword(&["stitch", "noStitch"]), "noStitch"),
        _ => return None,
    })
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Value {
    Numbers(Vec<f64>),
    Lengths(Vec<Length>),
    // Its number and its unit's place in `ANGLE_UNITS`.
    Angle([f64; 2]),
    Word(String),
}
// A length: the sum of so many numbers, each with its unit's place in svg_lengths.rs `UNITS` — of one, but where there is no
// telling yet how far apart two units are, nothing being laid out for a percentage to be of.
pub(crate) type Length = Vec<[f64; 2]>;
// The values of an attribute of the kind `kind`, on an element for which `px` says how many user units so many of a unit are.
pub(crate) struct Attribute<'a> {
    pub(crate) kind: Kind,
    pub(crate) px: &'a dyn Fn(f64, usize) -> Option<f64>,
    // Whether what is of two units stays so, for whoever reads it to say how far apart they are: a list's has no sums.
    pub(crate) apart: bool,
}
const NO_UNIT: usize = 0;
const DEGREES: [f64; 5] = [1.0, 1.0, 180.0 / std::f64::consts::PI, 0.9, 360.0];
fn lerp(from: f64, to: f64, at: f64) -> f64 {
    from + (to - from) * at
}
// Numbers, each with its fellow: none for lists of different lengths.
fn each(a: &[f64], b: &[f64], both: impl Fn(f64, f64) -> f64) -> Option<Vec<f64>> {
    (a.len() == b.len()).then(|| a.iter().zip(b).map(|(&a, &b)| both(a, b)).collect())
}
impl Attribute<'_> {
    pub(crate) fn text(&self, value: &Value) -> String {
        let number = |v: f64| (v as f32).to_string();
        let joined = |items: Vec<String>| items.join(" ");
        match value {
            Value::Numbers(n) if self.kind == Kind::Points => joined(n.chunks(2).map(|p| p.iter().map(|&v| number(v)).collect::<Vec<_>>().join(",")).collect()),
            Value::Numbers(n) if matches!(self.kind, Kind::Numbers { integers: true, .. }) => joined(n.iter().map(|v| v.round().to_string()).collect()),
            Value::Numbers(n) => joined(n.iter().map(|&v| number(v)).collect()),
            Value::Lengths(l) => joined(l.iter().map(|l| match &l[..] {
                &[[v, unit]] => number(v) + UNITS_OF_LENGTHS[unit as usize],
                terms => {
                    let unit = |unit: f64| if unit as usize == NO_UNIT { "px" } else { UNITS_OF_LENGTHS[unit as usize] };
                    format!("calc({})", terms.iter().map(|&[v, of]| number(v) + unit(of)).collect::<Vec<_>>().join(" + "))
                }
            }).collect()),
            Value::Angle([v, unit]) => number(*v) + ANGLE_UNITS[*unit as usize],
            Value::Word(word) => word.clone(),
        }
    }
    fn user_units(&self, length: &Length) -> Option<f64> {
        length.iter().map(|&[v, unit]| (self.px)(v, unit as usize)).sum()
    }
    // So much of one length and so much of another, in the unit `unit` where they are not of one: none for a list's, which has
    // no sums, where that takes one.
    fn added(&self, (a, of_a): (&Length, f64), (b, of_b): (&Length, f64), unit: f64) -> Option<Length> {
        if let (&[[a, unit_a]], &[[b, unit_b]]) = (&a[..], &b[..]) {
            if unit_a == unit_b {
                return Some(vec![[a * of_a + b * of_b, unit_a]]);
            }
        }
        let apart = matches!(self.kind, Kind::Length(_));
        let px = if self.apart && apart { None } else { self.user_units(a).zip(self.user_units(b)).zip((self.px)(1.0, unit as usize)) };
        let terms = || {
            let some = [(a, of_a), (b, of_b)].into_iter().filter(|&(_, of)| of != 0.0);
            some.flat_map(|(length, of)| length.iter().map(move |&[v, unit]| [v * of, unit])).collect()
        };
        match px {
            Some(((a, b), one)) if one == 0.0 => Some(vec![[a * of_a + b * of_b, NO_UNIT as f64]]),
            Some(((a, b), one)) => Some(vec![[(a * of_a + b * of_b) / one, unit]]),
            None => apart.then(terms),
        }
    }
    // A math function's: in user units, and what of it is a percentage apart where that has none yet.
    fn math(&self, text: &str) -> Option<Length> {
        let math = Math::of(text)?;
        let with = |percent: f64| math.px(|v, unit| if UNITS_OF_LENGTHS[unit] == "%" { Some(v * percent) } else { (self.px)(v, unit) });
        let rest = with(0.0)?;
        Some(match math.px(self.px) {
            Some(px) => vec![[px, NO_UNIT as f64]],
            None => vec![[rest, NO_UNIT as f64], [with(1.0)? - rest, UNITS_OF_LENGTHS.iter().position(|unit| *unit == "%")? as f64]],
        })
    }
}
impl Domain for Attribute<'_> {
    type Value = Value;
    fn parse(&self, text: &str) -> Option<Value> {
        let text = text.trim_ascii();
        match self.kind {
            Kind::Length(_) => length(text).map(|l| vec![l]).or_else(|| self.math(text)).map(|l| Value::Lengths(vec![l])),
            Kind::Lengths(_) => lengths(text).map(|flat| Value::Lengths(flat.chunks_exact(2).map(|l| vec![[l[0], l[1]]]).collect())),
            Kind::Numbers { count, .. } => {
                let mut numbers = number_list(text)?;
                let fits = match count {
                    Count::One => numbers.len() == 1,
                    Count::Pair => {
                        if let &[one] = &numbers[..] {
                            numbers.push(one);
                        }
                        numbers.len() == 2
                    }
                    Count::Four => numbers.len() == 4,
                    Count::Any => true,
                };
                fits.then_some(Value::Numbers(numbers))
            }
            Kind::Fraction => crate::svg_lengths::number_or_percentage(text).map(|n| Value::Numbers(vec![n])),
            Kind::Points => number_list(text).filter(|numbers| numbers.len() % 2 == 0).map(Value::Numbers),
            Kind::Angle => match text {
                "auto" | "auto-start-reverse" => Some(Value::Word(text.to_owned())),
                _ => dimension(text, &ANGLE_UNITS).map(Value::Angle),
            },
            Kind::Keyword(words) => words.contains(&text).then(|| Value::Word(text.to_owned())),
            Kind::AspectRatio => crate::svg_values::is_aspect_ratio(text).then(|| Value::Word(text.to_owned())),
            Kind::Text => Some(Value::Word(text.to_owned())),
        }
    }
    fn mix(&self, from: &Value, to: &Value, at: f64) -> Option<Value> {
        match (from, to) {
            (Value::Numbers(a), Value::Numbers(b)) => each(a, b, |a, b| lerp(a, b, at)).map(Value::Numbers),
            // (…in the unit it comes from for the first half of the way, then in the one it goes to)
            (Value::Lengths(a), Value::Lengths(b)) if a.len() == b.len() => {
                let mixed = |(a, b): (&Length, &Length)| self.added((a, 1.0 - at), (b, at), if at <= 0.5 { a[0][1] } else { b[0][1] });
                a.iter().zip(b).map(mixed).collect::<Option<_>>().map(Value::Lengths)
            }
            (&Value::Angle([a, unit_a]), &Value::Angle([b, unit_b])) => {
                let (from, to) = (a * DEGREES[unit_a as usize], b * DEGREES[unit_b as usize]);
                let unit = if at <= 0.5 { unit_a } else { unit_b };
                Some(Value::Angle([lerp(from, to, at) / DEGREES[unit as usize], unit]))
            }
            _ => None,
        }
    }
    fn sum(&self, a: &Value, b: &Value) -> Option<Value> {
        match (a, b) {
            (Value::Numbers(a), Value::Numbers(b)) => each(a, b, |a, b| a + b).map(Value::Numbers),
            // (…in the unit of what is added: Chrome and Firefox — and each of a list with its fellow, one with none as it is:
            // Chrome's, and where the second is the shorter Firefox's)
            (Value::Lengths(a), Value::Lengths(b)) => (0..a.len().max(b.len()))
                .map(|i| match (a.get(i), b.get(i)) {
                    (Some(a), Some(b)) => self.added((a, 1.0), (b, 1.0), b[0][1]),
                    (one, other) => one.or(other).cloned(),
                })
                .collect::<Option<_>>()
                .map(Value::Lengths),
            (&Value::Angle([a, unit_a]), &Value::Angle([b, unit])) => Some(Value::Angle([a * DEGREES[unit_a as usize] / DEGREES[unit as usize] + b, unit])),
            _ => None,
        }
    }
    fn times(&self, value: &Value, count: f64) -> Option<Value> {
        match value {
            Value::Numbers(n) => Some(Value::Numbers(n.iter().map(|v| v * count).collect())),
            Value::Lengths(l) => Some(Value::Lengths(l.iter().map(|l| l.iter().map(|&[v, unit]| [v * count, unit]).collect()).collect())),
            &Value::Angle([v, unit]) => Some(Value::Angle([v * count, unit])),
            Value::Word(_) => None,
        }
    }
    fn distance(&self, a: &Value, b: &Value) -> Option<f64> {
        let between = |pairs: Vec<f64>| pairs.iter().map(|d| d * d).sum::<f64>().sqrt();
        match (a, b) {
            (Value::Numbers(a), Value::Numbers(b)) => each(a, b, |a, b| b - a).map(between),
            (Value::Lengths(a), Value::Lengths(b)) if a.len() == b.len() => {
                // (…a percentage of nobody knows what by its number: Firefox)
                let units = |length: &Length| -> f64 { length.iter().map(|&[v, unit]| (self.px)(v, unit as usize).unwrap_or(v)).sum() };
                let apart = a.iter().zip(b).map(|(a, b)| units(b) - units(a));
                Some(between(apart.collect()))
            }
            (&Value::Angle([a, unit_a]), &Value::Angle([b, unit_b])) => Some((b * DEGREES[unit_b as usize] - a * DEGREES[unit_a as usize]).abs()),
            _ => None,
        }
    }
}

// The functions an `<animateTransform>` animates, each a list of its own numbers with those it leaves out.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum TransformKind {
    Translate,
    Scale,
    Rotate,
    SkewX,
    SkewY,
}
use crate::svg_geometry::TransformFunction;
impl TransformKind {
    // (…`translate` without a `type`; None for one that is no such function's)
    pub(crate) fn of(name: Option<&str>) -> Option<TransformKind> {
        Some(match name {
            None | Some("translate") => TransformKind::Translate,
            Some("scale") => TransformKind::Scale,
            Some("rotate") => TransformKind::Rotate,
            Some("skewX") => TransformKind::SkewX,
            Some("skewY") => TransformKind::SkewY,
            _ => return None,
        })
    }
    pub(crate) fn function(self, n: &[f64]) -> TransformFunction {
        match self {
            TransformKind::Translate => TransformFunction::Translate(n[0], n[1]),
            TransformKind::Scale => TransformFunction::Scale(n[0], n[1]),
            TransformKind::Rotate => TransformFunction::Rotate(n[0], n[1], n[2]),
            TransformKind::SkewX => TransformFunction::SkewX(n[0]),
            TransformKind::SkewY => TransformFunction::SkewY(n[0]),
        }
    }
    // The numbers of `function` where it is one of these, which a `to` animation starts from; else those of nothing.
    pub(crate) fn numbers(self, function: Option<&TransformFunction>) -> Vec<f64> {
        match (self, function) {
            (TransformKind::Translate, Some(&TransformFunction::Translate(x, y))) | (TransformKind::Scale, Some(&TransformFunction::Scale(x, y))) => vec![x, y],
            (TransformKind::Rotate, Some(&TransformFunction::Rotate(angle, cx, cy))) => vec![angle, cx, cy],
            (TransformKind::SkewX, Some(&TransformFunction::SkewX(angle))) | (TransformKind::SkewY, Some(&TransformFunction::SkewY(angle))) => vec![angle],
            (TransformKind::Translate | TransformKind::Scale, _) => vec![0.0; 2],
            (TransformKind::Rotate, _) => vec![0.0; 3],
            (TransformKind::SkewX | TransformKind::SkewY, _) => vec![0.0],
        }
    }
}
impl Domain for TransformKind {
    type Value = Vec<f64>;
    fn parse(&self, text: &str) -> Option<Vec<f64>> {
        let n = number_list(text)?;
        match (self, &n[..]) {
            (TransformKind::Translate, &[x]) => Some(vec![x, 0.0]),
            (TransformKind::Scale, &[s]) => Some(vec![s, s]),
            (TransformKind::Rotate, &[angle]) => Some(vec![angle, 0.0, 0.0]),
            (TransformKind::Translate | TransformKind::Scale, [_, _]) | (TransformKind::Rotate, [_, _, _]) | (TransformKind::SkewX | TransformKind::SkewY, [_]) => Some(n),
            _ => None,
        }
    }
    fn mix(&self, from: &Vec<f64>, to: &Vec<f64>, at: f64) -> Option<Vec<f64>> {
        each(from, to, |a, b| lerp(a, b, at))
    }
    fn sum(&self, a: &Vec<f64>, b: &Vec<f64>) -> Option<Vec<f64>> {
        each(a, b, |a, b| a + b)
    }
    fn times(&self, value: &Vec<f64>, count: f64) -> Option<Vec<f64>> {
        Some(value.iter().map(|v| v * count).collect())
    }
    // (…of a rotation, the angles' alone: "|Va - Vb|")
    fn distance(&self, a: &Vec<f64>, b: &Vec<f64>) -> Option<f64> {
        let apart = each(a, b, |a, b| b - a)?;
        Some(if *self == TransformKind::Rotate { apart[0].abs() } else { apart[0].hypot(apart.get(1).copied().unwrap_or(0.0)) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn function(tag: &str, attrs: &[(&str, &'static str)]) -> Option<Function> {
        Function::parse(tag, false, |name| attrs.iter().find(|(n, _)| *n == name).map(|&(_, v)| v))
    }
    fn at(progress: f64, iteration: u64) -> Sample {
        Sample { begin: crate::smil_timing::Time::ZERO, iteration, progress, runs: true }
    }
    // What `attrs` make of an attribute of the kind `kind` that is `under`, at each of `points`.
    fn shown(kind: Kind, under: &str, attrs: &[(&str, &'static str)], points: &[(f64, u64)]) -> Vec<String> {
        let px = |number: f64, unit: usize| Some(number * [1.0, 2.0, 16.0][unit.min(2)]);
        let domain = Attribute { kind, px: &px, apart: false };
        let base = domain.parse(under);
        let Some(f) = function("animate", attrs) else { return vec!["none".to_owned()] };
        points.iter().map(|&(p, i)| f.show(&domain, &at(p, i), base.as_ref()).map_or("none".to_owned(), |v| domain.text(&v))).collect()
    }
    const LENGTH: Kind = Kind::Length(Axis::Horizontal);
    const HALVES: [(f64, u64); 3] = [(0.0, 0), (0.5, 0), (0.75, 0)];

    #[test]
    fn goes_from_value_to_value() {
        assert_eq!(shown(LENGTH, "10", &[("to", "90")], &HALVES), ["10", "50", "70"]);
        assert_eq!(shown(LENGTH, "10", &[("by", "80")], &HALVES), ["10", "50", "70"]);
        assert_eq!(shown(LENGTH, "10", &[("from", "0"), ("by", "80")], &HALVES), ["0", "40", "60"]);
        assert_eq!(shown(LENGTH, "10", &[("values", "0;80;20;")], &HALVES), ["0", "80", "50"]);
        assert_eq!(shown(LENGTH, "10", &[("values", "0;80;20"), ("calcMode", "discrete")], &HALVES), ["0", "80", "20"]);
        assert_eq!(shown(LENGTH, "10", &[("values", "0;80;20"), ("calcMode", "paced")], &HALVES), ["0", "70", "55"]);
        assert_eq!(shown(LENGTH, "10", &[("values", "0;80;20"), ("keyTimes", "0;.25;1")], &HALVES), ["0", "60", "40"]);
        assert_eq!(shown(LENGTH, "10", &[("from", "5"), ("to", "foo")], &HALVES[..1]), ["none"]);
        assert_eq!(shown(LENGTH, "10", &[("from", "5")], &HALVES[..1]), ["none"]);
    }

    #[test]
    fn key_times_and_splines_in_error_have_no_effect() {
        for times in ["0;.25", "0;.25;.5", ".1;.25;1", "0;1.5;1", "foo", "0;.5;.4"] {
            assert_eq!(shown(LENGTH, "10", &[("values", "0;80;20"), ("keyTimes", times)], &HALVES[..1]), ["none"], "{times}");
        }
        let spline = |splines| shown(LENGTH, "10", &[("values", "0;80;20"), ("calcMode", "spline"), ("keySplines", splines)], &HALVES);
        assert_eq!(spline("0 0 1 1;0 0 1 1"), ["0", "80", "50"]);
        assert_eq!(spline("0 0 1 1"), ["none"; 3]);
        assert_eq!(spline("0 0 2 1;0 0 1 1"), ["none"]);
    }

    #[test]
    fn adds_and_accumulates() {
        let twice = [(0.5, 0), (0.0, 1), (0.5, 1)];
        assert_eq!(shown(LENGTH, "10", &[("from", "0"), ("to", "80"), ("additive", "sum")], &HALVES), ["10", "50", "70"]);
        assert_eq!(shown(LENGTH, "10", &[("by", "80"), ("accumulate", "sum")], &twice), ["50", "90", "130"]);
        assert_eq!(shown(LENGTH, "10", &[("to", "90"), ("accumulate", "sum")], &twice), ["50", "10", "50"]);
    }

    #[test]
    fn a_length_is_in_the_unit_it_comes_from_then_in_the_one_it_goes_to() {
        assert_eq!(shown(LENGTH, "0", &[("from", "0"), ("to", "10em")], &[(0.25, 0), (0.5, 0)]), ["40", "80"]);
        assert_eq!(shown(Kind::Lengths(Axis::Horizontal), "1 2 3", &[("by", "10")], &HALVES), ["1 2 3", "6 2 3", "8.5 2 3"]);
    }

    #[test]
    fn a_length_of_two_units_stays_apart_where_that_is_asked() {
        let domain = Attribute { kind: LENGTH, px: &|number, _| Some(number), apart: true };
        let [ten, twice] = ["10", "2em"].map(|text| domain.parse(text).unwrap());
        assert_eq!(domain.text(&domain.sum(&ten, &twice).unwrap()), "calc(10px + 2em)");
        assert_eq!(domain.text(&domain.mix(&ten, &twice, 0.25).unwrap()), "calc(7.5px + 0.5em)");
    }

    #[test]
    fn jumps_between_what_has_nothing_between() {
        assert_eq!(shown(Kind::Text, "x", &[("from", "a"), ("to", "b")], &HALVES), ["a", "b", "b"]);
        assert_eq!(shown(Kind::Angle, "10", &[("from", "10"), ("to", "auto")], &HALVES), ["10", "auto", "auto"]);
        assert_eq!(shown(NUMBERS, "", &[("from", "0 0 0"), ("to", "4 4")], &HALVES), ["0 0 0", "4 4", "4 4"]);
        assert_eq!(shown(Kind::Text, "x", &[("by", "b")], &HALVES[..1]), ["none"]);
        assert_eq!(shown(INTEGER, "2", &[("from", "1"), ("to", "4")], &HALVES), ["1", "3", "3"]);
    }

    #[test]
    fn transforms_go_by_their_numbers() {
        let rotate = TransformKind::Rotate;
        let f = function("animateTransform", &[("values", "0;80;20"), ("calcMode", "paced")]).unwrap();
        assert_eq!(f.own(&rotate, &at(0.5, 0), || None), Some(vec![70.0, 0.0, 0.0]));
        let to = function("animateTransform", &[("to", "3")]).unwrap();
        assert_eq!(to.own(&TransformKind::Scale, &at(0.25, 0), || Some(TransformKind::Scale.numbers(None))), Some(vec![0.75, 0.75]));
    }
}
