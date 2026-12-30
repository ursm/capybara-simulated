// The view of an SVG image that the fragment of its URL asks for (SVG 2 §16.3.2, "SVG fragment identifiers"): a `<view>`'s or an
// `svgView(…)`'s, whose viewBox and preserveAspectRatio are in place of the root's, a piece of the drawing (`xywh=…`: Firefox,
// Chrome having no such view) — and the element the fragment names, which `:target` matches.

use crate::dom::NaturalSize;
use crate::svg_geometry::{fit_valid, then, transform_functions, view_box_valid, Affine, IDENTITY};

#[derive(Clone, Default, PartialEq)]
pub(crate) struct View {
    pub(crate) view_box: Option<String>,
    pub(crate) fit: Option<String>,
    // …the transform its user space is drawn under, inside its viewBox's (Chrome; Firefox's is of the whole image, a box's).
    pub(crate) transform: Option<Affine>,
    pub(crate) target: Option<String>,
}
impl View {
    // …of the document whose root is `root`, of the size `natural`, at a URL with the fragment `fragment`, percent-encoded.
    pub(crate) fn of(root: roxmltree::Node<'_, '_>, natural: NaturalSize, fragment: &str) -> View {
        let decoded = percent_encoding::percent_decode_str(fragment).decode_utf8_lossy();
        // (…"possibly combined using the & sign" with a time, which says nothing to an image, always at its animations' start:
        // Firefox — Chrome takes the whole for an id, as both do what is combined with anything else)
        let time = |part: &&str| part.starts_with("t=");
        let parts: Vec<&str> = decoded.split('&').collect();
        let name = match &parts[..] {
            [first, rest @ ..] if !time(first) && rest.iter().all(|part| time(part)) => first,
            [first, space] if time(first) && space.starts_with("xywh=") => space,
            _ => &*decoded,
        };
        if let Some(space) = name.strip_prefix("xywh=") {
            return View { view_box: segment(space, natural), ..View::default() };
        }
        if let Some(spec) = name.strip_prefix("svgView(").and_then(|rest| rest.strip_suffix(')')) {
            return View::specified(spec).unwrap_or_default();
        }
        let Some(target) = root.descendants().find(|n| n.is_element() && n.attribute("id") == Some(name)) else { return View::default() };
        let shown = target.has_tag_name(("http://www.w3.org/2000/svg", "view"));
        let own = |name: &str| target.attribute(name).filter(|_| shown).map(str::to_owned);
        View { view_box: own("viewBox").filter(|value| view_box_valid(value)), fit: own("preserveAspectRatio").filter(|value| fit_valid(value)), transform: None, target: Some(name.to_owned()) }
    }
    // …an `svgView()`'s attributes, `name(value)` with a `;` between two and perhaps after the last, each once at the most and its
    // value a valid one: none for what is no such list.
    fn specified(spec: &str) -> Option<View> {
        let mut view = View::default();
        for attribute in spec.split_terminator(';') {
            let (name, value) = attribute.strip_suffix(')')?.split_once('(')?;
            let taken = match name {
                "viewBox" => view.view_box.replace(Some(value).filter(|value| view_box_valid(value))?.to_owned()).is_some(),
                "preserveAspectRatio" => view.fit.replace(Some(value).filter(|value| fit_valid(value))?.to_owned()).is_some(),
                "transform" => view.transform.replace(transform_functions(value)?.iter().fold(IDENTITY, |m, f| then(&m, &f.matrix()))).is_some(),
                // (…of SVG 1.1's, which does nothing any more: Chrome and Firefox)
                "zoomAndPan" => !matches!(value, "magnify" | "disable"),
                _ => true,
            };
            if taken {
                return None;
            }
        }
        Some(view)
    }
    pub(crate) fn is_whole(&self) -> bool {
        *self == View::default()
    }
}
// The viewBox of the piece `x,y,w,h` of an image of the size `natural` (Media Fragments §4.2.2: digits alone, no sign or point), in
// px or `percent:`, as much of it as the image has: none for one of no area.
fn segment(space: &str, natural: NaturalSize) -> Option<String> {
    let (width, height) = natural.concrete();
    let (numbers, scale) = match space.strip_prefix("percent:") {
        Some(numbers) => (numbers, [width / 100.0, height / 100.0]),
        None => (space.strip_prefix("pixel:").unwrap_or(space), [1.0; 2]),
    };
    let read = |n: &str| n.bytes().all(|b| b.is_ascii_digit()).then(|| n.parse::<f64>().ok()).flatten();
    let [x, y, w, h] = numbers.split(',').map(read).collect::<Option<Vec<_>>>()?.try_into().ok()?;
    let [x, y, w, h] = [x * scale[0], y * scale[1], w * scale[0], h * scale[1]];
    let (w, h) = (w.min(width - x), h.min(height - y));
    (w > 0.0 && h > 0.0).then(|| format!("{x} {y} {w} {h}"))
}
