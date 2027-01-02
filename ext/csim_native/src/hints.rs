// HTML's presentational hints (§15 Rendering): the declarations an element's own attributes contribute to the
// cascade, at the origin just below the author's — `<td bgcolor>`, `<img width>`, `<font color>`, `<br clear>`. Each
// is written here as CSS text in the attribute's own terms (the HTML microsyntaxes below parse it), which the style
// engine parses into the element's hint block. The mappings a selector can state alone (`ol[type=a s]`, `[dir]`,
// `table[rules]`) are rules of the user-agent sheet instead.

use std::fmt::Write;

use web_atoms::ns;

use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};

// One declaration a hint makes: the property and its value as CSS text. The engine parses each ALONE, so a value
// that is no value of its property — or text that would be more than one declaration — is dropped whole.
pub(crate) type Hint = (&'static str, String);

// The hints an element's own attributes give it, appended to `out` — and a body's, those of the frame it sits in, where
// it declares none (`container`: the frame's `marginwidth` / `marginheight`). An SVG element's are its presentation
// attributes, a MathML one's MathML Core's.
pub(crate) fn own_hints(arena: &RealmArena, node: &NodeData, container: &[Option<String>; 2], out: &mut Vec<Hint>) {
    if node.ns == ns!(svg) {
        return svg_presentation_attributes(arena, node, out);
    }
    if node.ns == ns!(mathml) {
        return mathml_presentation_attributes(node, out);
    }
    if !node.is_html() {
        return;
    }
    let attr = |name: &str| node.plain_attr(name);
    let tag: &str = &node.local_name;
    let input_image = tag == "input" && attr("type").is_some_and(|t| t.eq_ignore_ascii_case("image"));
    let mut decl = |prop: &'static str, value: &str| out.push((prop, value.to_owned()));

    // §15.3.2 The page: `<body>`'s margins, colours and background.
    if tag == "body" {
        for (props, attrs, framed) in [
            (["margin-top", "margin-bottom"], ["marginheight", "topmargin"], &container[1]),
            (["margin-left", "margin-right"], ["marginwidth", "leftmargin"], &container[0]),
        ] {
            if let Some(px) = attrs.iter().find_map(|a| attr(a)).or(framed.as_deref()).and_then(pixel_length) {
                for p in props {
                    decl(p, &px);
                }
            }
        }
        if let Some(c) = attr("text").and_then(legacy_color) {
            decl("color", &c);
        }
    }

    // `bgcolor` and `background`, on the page and the table family.
    if matches!(tag, "body" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "marquee") {
        if let Some(c) = attr("bgcolor").and_then(legacy_color) {
            decl("background-color", &c);
        }
    }
    if matches!(tag, "body" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th") {
        if let Some(url) = attr("background").filter(|u| !u.trim().is_empty()) {
            decl("background-image", &format!("url({})", css_string(url.trim())));
        }
    }

    // §15.3.3 Flow content, §15.3.8 Tables: `align` on a block is its text alignment, and its descendants' too — but a
    // heading's its text's alone (Chrome; Firefox makes it theirs).
    if matches!(tag, "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "td" | "th" | "tr" | "thead" | "tbody" | "tfoot") {
        let of_descendants = if tag.starts_with('h') { "" } else { "-moz-" };
        match attr("align").map(str::to_ascii_lowercase).as_deref() {
            Some(side @ ("left" | "right" | "center")) => decl("text-align", &format!("{of_descendants}{side}")),
            Some("middle") => decl("text-align", &format!("{of_descendants}center")),
            Some("justify") => decl("text-align", "justify"),
            _ => {}
        }
    }
    if tag == "caption" {
        if let Some(side @ ("top" | "bottom")) = attr("align").map(str::to_ascii_lowercase).as_deref() {
            decl("caption-side", side);
        }
    }

    // `<br clear>` — an attribute selector's whole value, ASCII case-folded.
    if tag == "br" {
        if let Some(c) = attr("clear") {
            match c.to_ascii_lowercase().as_str() {
                "left" => decl("clear", "left"),
                "right" => decl("clear", "right"),
                "all" | "both" => decl("clear", "both"),
                "none" => decl("clear", "none"),
                _ => {}
            }
        }
    }

    // `<font>`.
    if tag == "font" {
        if let Some(c) = attr("color").and_then(legacy_color) {
            decl("color", &c);
        }
        // …a family list, parsed as `font-family` is: `face="x; display: none"` is no family list, and sets nothing.
        if let Some(face) = attr("face") {
            decl("font-family", face);
        }
        if let Some(size) = attr("size").and_then(legacy_font_size) {
            decl("font-size", size);
        }
    }

    // §15.3.8 Tables.
    if tag == "table" {
        if let Some(px) = attr("cellspacing").and_then(pixel_length) {
            decl("border-spacing", &px);
        }
        // `border` is the frame's width — zero included, and 1px for a value that is no number. (Its `outset` style is
        // the UA sheet's, below the `frame` rules: `:-servo-nonzero-border`.) A `frame` with no `border` draws 1px, in
        // Chrome and Firefox alike, where the spec leaves the width at its initial `medium`.
        if let Some(px) = table_border(node) {
            decl("border-width", &px);
        } else if attr("frame").is_some() {
            decl("border-width", "1px");
        }
        if let Some(c) = attr("bordercolor").and_then(legacy_color) {
            decl("border-color", &c);
        }
        match attr("align").map(str::to_ascii_lowercase).as_deref() {
            Some("left") => decl("float", "left"),
            Some("right") => decl("float", "right"),
            Some("center") => {
                decl("margin-inline-start", "auto");
                decl("margin-inline-end", "auto");
            }
            _ => {}
        }
    }
    if matches!(tag, "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" | "col" | "colgroup") {
        if let Some(v) = attr("valign") {
            match v.to_ascii_lowercase().as_str() {
                "top" => decl("vertical-align", "top"),
                "middle" | "center" => decl("vertical-align", "middle"),
                "bottom" => decl("vertical-align", "bottom"),
                "baseline" => decl("vertical-align", "baseline"),
                _ => {}
            }
        }
    }
    if matches!(tag, "td" | "th") && attr("nowrap").is_some() {
        decl("white-space", "nowrap");
    }
    // HTML §15.5.18: a `<textarea>`'s `wrap=off`.
    if tag == "textarea" && attr("wrap").is_some_and(|w| w.eq_ignore_ascii_case("off")) {
        decl("white-space", "pre");
    }

    // §15.4 and the table family: the "maps to the dimension property" attributes. `(width, height)` says which of
    // the two an element maps and whether a parsed zero counts ("ignoring zero": it does not).
    let dims: Option<(Option<bool>, Option<bool>)> = match tag {
        "iframe" | "video" | "img" | "object" | "embed" | "marquee" => Some((Some(true), Some(true))),
        "input" if input_image => Some((Some(true), Some(true))),
        "td" | "th" => Some((Some(false), Some(false))),
        "table" => Some((Some(false), Some(true))),
        "col" => Some((Some(true), Some(true))),
        "colgroup" | "hr" => Some((Some(true), None)),
        "tr" | "thead" | "tbody" | "tfoot" => Some((None, Some(true))),
        _ => None,
    };
    if let Some((w, h)) = dims {
        for (prop, zero_ok) in [("width", w), ("height", h)] {
            if let Some(zero_ok) = zero_ok {
                if let Some(v) = attr(prop).and_then(|v| dimension(v, zero_ok)) {
                    decl(prop, &v);
                }
            }
        }
    }
    if matches!(tag, "img" | "object" | "embed" | "marquee") || input_image {
        if let Some(v) = attr("hspace").and_then(|v| dimension(v, true)) {
            decl("margin-left", &v);
            decl("margin-right", &v);
        }
        if let Some(v) = attr("vspace").and_then(|v| dimension(v, true)) {
            decl("margin-top", &v);
            decl("margin-bottom", &v);
        }
    }
    // `border` on an image draws a solid border of that many pixels — a value that is no length draws a 0px one.
    if matches!(tag, "img" | "object") || input_image {
        if let Some(b) = attr("border") {
            decl("border-width", &pixel_length(b).unwrap_or_else(|| "0px".into()));
            decl("border-style", "solid");
        }
    }
    // `align` on embedded content: `left` / `right` float it, the rest are its vertical alignment.
    if matches!(tag, "embed" | "iframe" | "img" | "object") || input_image {
        if let Some(a) = attr("align") {
            match a.to_ascii_lowercase().as_str() {
                "left" => decl("float", "left"),
                "right" => decl("float", "right"),
                "top" => decl("vertical-align", "top"),
                "middle" | "center" => decl("vertical-align", "-moz-middle-with-baseline"),
                "baseline" | "bottom" => decl("vertical-align", "baseline"),
                "texttop" => decl("vertical-align", "text-top"),
                "absmiddle" | "abscenter" => decl("vertical-align", "middle"),
                "absbottom" => decl("vertical-align", "bottom"),
                _ => {}
            }
        }
    }
    // …and the width / height pair is its natural aspect ratio (§15.4.3 "maps to the aspect-ratio property") — a canvas's the
    // integers its bitmap is sized by.
    if matches!(tag, "img" | "video" | "canvas") || input_image {
        let side = |name| {
            let value = attr(name)?;
            if tag == "canvas" { crate::validity::parse_non_negative(value).map(|n| n.to_string()) } else { number_dimension(value) }
        };
        let pair = (side("width"), side("height"));
        if let (Some(w), Some(h)) = pair {
            decl("aspect-ratio", &format!("auto {w} / {h}"));
        }
    }
    // `<iframe frameborder>` that parses as zero, or does not parse as an integer at all (`no`), takes the border's
    // width away — its style stays the UA's inset (HTML §15.4.3).
    if tag == "iframe" && attr("frameborder").is_some_and(|f| integer(f).is_none_or(|n| n == 0)) {
        for side in ["border-top-width", "border-right-width", "border-bottom-width", "border-left-width"] {
            decl(side, "0");
        }
    }

    // `<hr>`: `align` places it, `color` / `noshade` make it a solid block, `size` is its thickness.
    if tag == "hr" {
        match attr("align").map(str::to_ascii_lowercase).as_deref() {
            Some("left") => {
                decl("margin-left", "0");
                decl("margin-right", "auto");
            }
            Some("right") => {
                decl("margin-left", "auto");
                decl("margin-right", "0");
            }
            Some("center") => {
                decl("margin-left", "auto");
                decl("margin-right", "auto");
            }
            _ => {}
        }
        // HTML § 15.3.11: a solid `<hr>` (`color` / `noshade`) is a block of `size` split into four half-borders;
        // an etched one keeps its 1px borders and `size` is the height between them — none left at 1, the bottom
        // border dropped with it.
        let size = attr("size").and_then(integer);
        let color = attr("color").and_then(legacy_color);
        if attr("color").is_some() || attr("noshade").is_some() {
            decl("border-style", "solid");
            if let Some(c) = &color {
                decl("border-color", c);
                decl("background-color", c);
            }
            if let Some(s) = size.filter(|&s| s >= 0) {
                decl("border-width", &format!("{}px", s as f64 / 2.0));
            }
        } else if let Some(s) = size.filter(|&s| s > 0) {
            if s == 1 {
                decl("border-bottom-width", "0");
            } else {
                decl("height", &format!("{}px", s - 2));
            }
        }
    }

    // Lists: an `<li value>` sets its number, an `<ol start>` the first one.
    if tag == "li" {
        if let Some(n) = attr("value").and_then(integer) {
            decl("counter-set", &format!("list-item {n}"));
        }
    }
    // …and an `<ol reversed>` counts down, from `start` or else from its item count, which the counter finds itself.
    if tag == "ol" {
        let start = attr("start").and_then(integer);
        match (attr("reversed").is_some(), start) {
            (true, Some(n)) => decl("counter-reset", &format!("reversed(list-item) {}", n.saturating_add(1))),
            (true, None) => decl("counter-reset", "reversed(list-item)"),
            (false, Some(n)) => decl("counter-reset", &format!("list-item {}", n.saturating_sub(1))),
            (false, None) => {}
        }
    }
}

// A `<table>`'s `border` as the frame width it maps to — zero included, 1px for a value that is no number — or None
// for none. What `:-servo-nonzero-border` asks too: the UA frames the cells of a table whose border is not zero.
pub(crate) fn table_border(node: &NodeData) -> Option<String> {
    node.plain_attr("border").map(|b| pixel_length(b).unwrap_or_else(|| "1px".into()))
}

// A customizable combobox's FILTERED option: the UA sheet's `option:filtered { display: none }` (the tentative open-ui
// combobox), whose `:filtered` stylo's selectors do not know — given as the declaration that rule would give, at the
// presentational-hint level just above the UA's, where an author's `display` still wins as it does over a UA rule.
pub(crate) fn filtered_option_hints(arena: &RealmArena, id: NodeId, out: &mut Vec<Hint>) {
    if arena.is_filtered(id) && arena.get(id).is_some_and(|n| n.is_html_named("option")) {
        out.push(("display", "none".to_owned()));
    }
}

// The margins HTML §15.3.9's "margin collapsing quirks" take from `id`, a child of a body or a cell, in a document in quirks mode: its
// `margin-block-start` and its `margin-block-end`, by what comes before and after it there and by what it holds itself.
pub(crate) fn quirky_margins(arena: &RealmArena, id: NodeId) -> [bool; 2] {
    const WITH_MARGINS: &[&str] = &["blockquote", "dir", "dl", "h1", "h2", "h3", "h4", "h5", "h6", "listing", "menu", "ol", "p", "plaintext", "pre", "ul", "xmp"];
    let Some(node) = arena.get(id).filter(|n| n.ns == ns!(html) && WITH_MARGINS.contains(&&*n.local_name)) else { return [false; 2] };
    let Some(parent) = arena.parent_of(id).and_then(|p| arena.get(p)) else { return [false; 2] };
    let cell = parent.is_html_named("td") || parent.is_html_named("th");
    if !cell && !parent.is_html_named("body") {
        return [false; 2];
    }
    let substantial = |&&c: &&NodeId| {
        arena.get(c).is_some_and(|n| match n.kind {
            NodeKind::Element => true,
            NodeKind::Text => !n.data.iter().all(|&u| crate::validity::is_ascii_ws_unit(u)),
            _ => false,
        })
    };
    let first = parent.children.iter().find(substantial) == Some(&id);
    let last = cell && parent.children.iter().rfind(substantial) == Some(&id);
    let blank = (first || last) && !node.children.iter().any(|c| substantial(&c));
    [first || last && blank, first && blank || last && node.is_html_named("p")]
}
pub(crate) fn quirky_margin_hints(arena: &RealmArena, id: NodeId, out: &mut Vec<Hint>) {
    for (property, _) in ["margin-block-start", "margin-block-end"].into_iter().zip(quirky_margins(arena, id)).filter(|&(_, none)| none) {
        out.push((property, "0".to_owned()));
    }
}

// The colour a link takes from its document's body (HTML §15.3.2): its `link` — no link is `:visited` here — and, pressed, its
// `alink`.
pub(crate) fn link_hints(arena: &RealmArena, id: NodeId, out: &mut Vec<Hint>) {
    if !arena.get(id).is_some_and(NodeData::is_hyperlink) {
        return;
    }
    let Some(body) = arena.body_element(arena.shadow_including_root(id)).and_then(|b| arena.get(b)) else { return };
    let color = |attr: &str| body.plain_attr(attr).and_then(legacy_color);
    if let Some(color) = arena.is_active(id).then(|| color("alink")).flatten().or_else(|| color("link")) {
        out.push(("color", color));
    }
}

// The hints a table cell takes from its TABLE: `cellpadding` pads every cell of it, and `bordercolor` colours the border one
// with a `border` or `rules` gives them (Chrome and Firefox).
pub(crate) fn cell_hints(arena: &RealmArena, id: NodeId, out: &mut Vec<Hint>) {
    let Some(node) = arena.get(id) else { return };
    if !(node.is_html_named("td") || node.is_html_named("th")) {
        return;
    }
    let mut cur = arena.parent_of(id);
    while let Some(p) = cur {
        let Some(n) = arena.get(p) else { return };
        if n.ns != ns!(html) {
            return;
        }
        if &*n.local_name == "table" {
            if let Some(px) = n.plain_attr("cellpadding").and_then(pixel_length) {
                out.push(("padding", px));
            }
            let framed = || n.plain_attr("rules").is_some() || arena.has_nonzero_border(p);
            if n.plain_attr("bordercolor").is_some() && framed() {
                out.push(("border-color", "inherit".to_owned()));
            }
            return;
        }
        if !matches!(&*n.local_name, "tr" | "thead" | "tbody" | "tfoot") {
            return;
        }
        cur = arena.parent_of(p);
    }
}

// …and an `<img>` in a `<picture>` maps the DIMENSION attributes of the `<source>` it selected
// (`image_source::picture_source`) — how a responsive picture reserves the right box before its image decodes. All or nothing per ELEMENT, not per axis (Chrome-measured): a source naming either
// takes over both, so an axis it does not name is `auto`, where one it names INVALIDLY falls back to the img's own.
// After `own_hints`, so what it maps is what counts; `media_matches` evaluates a `media` against the document's device.
pub(crate) fn picture_hints(arena: &RealmArena, id: NodeId, media_matches: &dyn Fn(&str) -> bool, out: &mut Vec<Hint>) {
    if !arena.get(id).is_some_and(|n| n.is_html_named("img")) {
        return;
    }
    let Some(source) = crate::image_source::picture_source(arena, id, media_matches).and_then(|s| arena.get(s)) else { return };
    let (width, height) = (source.plain_attr("width"), source.plain_attr("height"));
    if width.is_none() && height.is_none() {
        return;
    }
    for (prop, value) in [("width", width), ("height", height)] {
        match value {
            None => out.push((prop, "auto".to_owned())),
            Some(v) => {
                if let Some(d) = dimension(v, true) {
                    out.push((prop, d));
                }
            }
        }
    }
    // (…and the aspect ratio is the source's as well, the img's own pair set aside: its width and height where it has
    // both, none where it has one — over the img's own `aspect-ratio` hint, which this block follows)
    let ratio = match (width.and_then(number_dimension), height.and_then(number_dimension)) {
        (Some(w), Some(h)) => format!("auto {w} / {h}"),
        _ => "auto".to_owned(),
    };
    out.push(("aspect-ratio", ratio));
}
// A MathML element's (MathML Core §2.1): its colours and size as CSS has them, the `displaystyle` and the `scriptlevel` it
// sets — an integer, or one with a sign a step from the level it is in.
fn mathml_presentation_attributes(node: &NodeData, out: &mut Vec<Hint>) {
    for (name, prop) in [("mathcolor", "color"), ("mathbackground", "background-color"), ("mathsize", "font-size")] {
        // (…a length or a percentage alone a size, none of `font-size`'s keywords)
        if let Some(v) = node.plain_attr(name).filter(|v| prop != "font-size" || v.contains(|c: char| c.is_ascii_digit())) {
            out.push((prop, v.to_owned()));
        }
    }
    match node.plain_attr("displaystyle") {
        Some(v) if v.eq_ignore_ascii_case("true") => out.push(("math-style", "normal".to_owned())),
        Some(v) if v.eq_ignore_ascii_case("false") => out.push(("math-style", "compact".to_owned())),
        _ => {}
    }
    if let Some(level) = node.plain_attr("scriptlevel") {
        let digits = level.strip_prefix(['+', '-']).unwrap_or(level);
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            out.push(("math-depth", if digits.len() < level.len() { format!("add({level})") } else { level.to_owned() }));
        }
    }
}
const SVG_PROPERTIES: &[&str] = &[
    "alignment-baseline", "baseline-shift", "clip-path", "clip-rule", "color", "color-interpolation",
    "color-interpolation-filters", "cursor", "direction", "display", "dominant-baseline", "fill", "fill-opacity",
    "fill-rule", "filter", "flood-color", "flood-opacity", "font-family", "font-size", "font-size-adjust",
    "font-stretch", "font-style", "font-variant", "font-weight", "image-rendering", "letter-spacing",
    "lighting-color", "marker-end", "marker-mid", "marker-start", "mask", "mask-type", "opacity", "overflow",
    "paint-order", "pointer-events", "shape-rendering", "stop-color", "stop-opacity", "stroke", "stroke-dasharray",
    "stroke-dashoffset", "stroke-linecap", "stroke-linejoin", "stroke-miterlimit", "stroke-opacity",
    "stroke-width", "text-anchor", "text-decoration", "text-overflow", "text-rendering", "transform-origin",
    "unicode-bidi", "vector-effect", "visibility", "white-space", "word-spacing", "writing-mode",
];
// The attributes of a shape or a viewport that are its geometry properties' — but the size of an inner `<svg>` or a `<use>`, whose
// properties stay `auto` (Chrome and Firefox).
fn geometry_attributes(arena: &RealmArena, node: &NodeData) -> &'static [&'static str] {
    match &*node.local_name {
        "circle" => &["cx", "cy", "r"],
        "ellipse" => &["cx", "cy", "rx", "ry"],
        "rect" => &["x", "y", "width", "height", "rx", "ry"],
        "use" => &["x", "y"],
        "svg" if !crate::svg_geometry::is_outermost(arena, node) => &["x", "y"],
        "image" | "foreignObject" | "svg" | "symbol" => &["x", "y", "width", "height"],
        "path" => &["d"],
        _ => &[],
    }
}
// The property the geometry attribute `name` of an element is.
pub(crate) fn geometry_property(arena: &RealmArena, node: &NodeData, name: &str) -> Option<&'static str> {
    geometry_attributes(arena, node).iter().find(|p| **p == name).copied()
}
// The property a presentation attribute is, where an animation element may animate it (SVG Animations §4.2; SVG 2's property index,
// where the first three are "Animatable: no" — and the others Chrome and Firefox animate none of, whatever their own specs say).
pub(crate) fn animated_property(arena: &RealmArena, node: &NodeData, name: &str) -> Option<&'static str> {
    const STILL: [&str; 6] = ["direction", "unicode-bidi", "writing-mode", "text-overflow", "transform-origin", "white-space"];
    SVG_PROPERTIES.iter().find(|p| **p == name && !STILL.contains(p)).copied().or_else(|| geometry_property(arena, node, name))
}
fn svg_presentation_attributes(arena: &RealmArena, node: &NodeData, out: &mut Vec<Hint>) {
    let tag: &str = &node.local_name;
    // (…`transform`, by the name the element has it under, its grammar the attribute's own and not the property's)
    if let Some(functions) = crate::svg_geometry::transform_attribute(tag).and_then(|name| node.plain_attr(name)).and_then(crate::svg_geometry::transform_functions) {
        if !functions.is_empty() {
            out.push(("transform", functions.iter().map(|f| f.css()).collect::<Vec<_>>().join(" ")));
        }
    }
    for (key, value) in &node.attributes {
        if node.attr_ns.iter().any(|(k, _, _)| k == key) {
            continue;
        }
        let name = SVG_PROPERTIES.iter().chain(geometry_attributes(arena, node)).find(|p| **p == key.as_str());
        if name == Some(&"d") {
            // (…which is for what the attribute has, read where it is drawn and not once more as a style: `svg_geometry::own_data`)
            out.push(("d", String::new()));
        } else if let Some(name) = name {
            out.push((name, value.clone()));
        }
    }
}

// HTML "rules for parsing integers": leading ASCII whitespace, an optional sign, digits; the rest is ignored.
fn integer(text: &str) -> Option<i32> {
    let t = text.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let n: i64 = t[..digits].parse().ok().filter(|&n: &i64| n <= i32::MAX as i64)?;
    Some(if neg { -n as i32 } else { n as i32 })
}

// "Maps to the pixel length property": a non-negative integer, in px (a `-0` is zero).
fn pixel_length(text: &str) -> Option<String> {
    let n = integer(text)?;
    (n >= 0 || text.trim_start().starts_with("-0")).then(|| format!("{}px", n.max(0)))
}

// "Rules for parsing dimension values": digits, an optional fraction, an optional `%`; the rest is ignored. With
// `zero_ok` false, a parsed zero is no value at all ("non-zero dimension values").
fn dimension(text: &str, zero_ok: bool) -> Option<String> {
    let (num, pct) = dimension_parts(text)?;
    if !zero_ok && num.parse::<f64>().ok()? == 0.0 {
        return None;
    }
    Some(format!("{num}{}", if pct { "%" } else { "px" }))
}

// A dimension value that is a number of pixels (not a percentage) — what an aspect ratio is made of.
fn number_dimension(text: &str) -> Option<String> {
    let (num, pct) = dimension_parts(text)?;
    (!pct).then_some(num)
}

fn dimension_parts(text: &str) -> Option<(String, bool)> {
    let t = text.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let int = t.bytes().take_while(u8::is_ascii_digit).count();
    if int == 0 {
        return None;
    }
    let mut end = int;
    if t.as_bytes().get(end) == Some(&b'.') {
        end += 1 + t[end + 1..].bytes().take_while(u8::is_ascii_digit).count();
    }
    // As CSSOM serializes a number: no leading zeros, no trailing fraction zeros, no bare point.
    let raw = &t[..end];
    let mut num = raw.trim_start_matches('0').to_owned();
    if num.is_empty() || num.starts_with('.') {
        num.insert(0, '0');
    }
    if num.contains('.') {
        num = num.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    Some((num, t.as_bytes().get(end) == Some(&b'%')))
}

// "Rules for parsing a legacy colour value", as CSS.
fn legacy_color(text: &str) -> Option<String> {
    let c = style::servo::attr::parse_legacy_color(text).ok()?;
    Some(style_traits::ToCss::to_css_string(&c))
}

// "Rules for parsing a legacy font size": `size` 1-7, or relative to 3 with a sign.
fn legacy_font_size(text: &str) -> Option<&'static str> {
    let t = text.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let (mode, t) = match t.as_bytes().first() {
        Some(b'+') => (1, &t[1..]),
        Some(b'-') => (-1, &t[1..]),
        _ => (0, t),
    };
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let n: i64 = t[..digits].parse().unwrap_or(i64::MAX / 2);
    let value = match mode {
        1 => 3 + n,
        -1 => 3 - n,
        _ => n,
    };
    Some(match value.clamp(1, 7) {
        1 => "x-small",
        2 => "small",
        3 => "medium",
        4 => "large",
        5 => "x-large",
        6 => "xx-large",
        _ => "xxx-large",
    })
}

// `text` as a CSS string.
fn css_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' | '\r' | '\x0c' => {
                let _ = write!(out, "\\{:x} ", c as u32);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microsyntaxes() {
        assert_eq!(integer("  +12abc"), Some(12));
        assert_eq!(integer("-3"), Some(-3));
        assert_eq!(integer("x1"), None);
        assert_eq!(integer("99999999999"), None);
        assert_eq!(pixel_length("200.7"), Some("200px".into()));
        assert_eq!(pixel_length("-5"), None);
        assert_eq!(pixel_length("-0"), Some("0px".into()));
        assert_eq!(dimension("00523.50%", true), Some("523.5%".into()));
        assert_eq!(dimension("200.", true), Some("200px".into()));
        assert_eq!(dimension("0", false), None);
        assert_eq!(dimension("0.0", true), Some("0px".into()));
        assert_eq!(dimension(".5", true), None);
        assert_eq!(legacy_font_size("+2"), Some("x-large"));
        assert_eq!(legacy_font_size("-9"), Some("x-small"));
        assert_eq!(legacy_font_size("9"), Some("xxx-large"));
    }
}
