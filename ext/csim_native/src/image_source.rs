// Which image an `<img>` fetches (HTML §4.8.4.3, "update the image data" / "select an image source"): the `<source>`
// of a `<picture>` it takes its candidates from, an image candidate string parsed (`srcset`), and the candidate chosen
// — what the page loads, and (hints.rs) the source whose dimensions a picture's box reserves.

use crate::dom::{NodeId, RealmArena};
use cssparser::{Delimiter, ParseError, Parser, ParserInput};

// The `<source>` of the `<picture>` around `img` that it selects: the picture's children UP TO the img (a source written
// after it is never a candidate — Chrome), a source whose `media` does not match or whose `type` names nothing
// decodable skipped, the first with a candidate in its `srcset` taken; None where it is in no picture or none is.
pub(crate) fn picture_source(arena: &RealmArena, img: NodeId, media_matches: &dyn Fn(&str) -> bool) -> Option<NodeId> {
    let picture = arena.parent_of(img).and_then(|p| arena.get(p)).filter(|p| p.is_html_named("picture"))?;
    for &c in &picture.children {
        if c == img {
            return None;
        }
        let Some(source) = arena.get(c).filter(|n| n.is_html_named("source")) else { continue };
        if source.plain_attr("media").is_some_and(|m| !media_matches(m)) {
            continue;
        }
        // (…an empty `type` names no format to refuse: the source is taken, as Chrome and Firefox take it)
        if source.plain_attr("type").map(str::trim).is_some_and(|t| !t.is_empty() && !decodable_image_type(t)) {
            continue;
        }
        if !parse_srcset(source.plain_attr("srcset").unwrap_or("")).is_empty() {
            return Some(c);
        }
    }
    None
}
// A `type` naming an image format the decoder reads (image_decode.rs: as Chrome, no TIFF or HEIF), told apart from the
// `image/bogus` a page uses to force the fallback.
pub(crate) fn decodable_image_type(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    matches!(
        t.strip_prefix("image/").unwrap_or(""),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "svg+xml" | "bmp" | "x-icon" | "vnd.microsoft.icon"
    )
}

// An image candidate: its URL, its density (`Nx`, 1 by default) and its width (`Nw`), if it has one.
#[derive(Debug, PartialEq)]
pub(crate) struct Candidate<'a> {
    pub(crate) url: &'a str,
    density: f64,
    width: Option<i32>,
}

// "Parse a srcset attribute" (§4.8.4.3.10): candidates separated by commas BETWEEN them, a URL being a run of
// non-whitespace (a `data:` URL keeps its own commas, a trailing one ends it), each followed by its descriptors up to
// the next comma that is in no parentheses; one whose descriptors are none HTML has is no candidate.
pub(crate) fn parse_srcset(s: &str) -> Vec<Candidate<'_>> {
    let b = s.as_bytes();
    let (n, mut i) = (b.len(), 0);
    let mut out = Vec::new();
    while i < n {
        while i < n && (b[i].is_ascii_whitespace() || b[i] == b',') {
            i += 1;
        }
        let start = i;
        while i < n && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        let url = &s[start..i];
        if url.is_empty() {
            break;
        }
        if url.ends_with(',') {
            out.push(Candidate { url: url.trim_end_matches(','), density: 1.0, width: None });
            continue;
        }
        let (mut descriptors, mut from, mut in_parens) = (Vec::new(), i, false);
        while i < n && (in_parens || b[i] != b',') {
            if !in_parens && b[i].is_ascii_whitespace() {
                descriptors.push(&s[from..i]);
                from = i + 1;
            }
            in_parens = if in_parens { b[i] != b')' } else { b[i] == b'(' };
            i += 1;
        }
        descriptors.push(&s[from..i]);
        descriptors.retain(|d| !d.is_empty());
        if let Some((density, width)) = parse_descriptors(&descriptors) {
            out.push(Candidate { url, density, width });
        }
    }
    out
}
// …a candidate's density (1 for none) and width, by its descriptors: one `Nx`, or one `Nw` with an `Nh` or none — None for
// any other, and for an integer past 2³¹ (Chrome 159 and Firefox 162).
fn parse_descriptors(descriptors: &[&str]) -> Option<(f64, Option<i32>)> {
    let integer = |n: &str| n.bytes().all(|c| c.is_ascii_digit()).then(|| n.parse::<i32>().ok()).flatten().filter(|&n| n > 0);
    let (mut density, mut width, mut height) = (None, None, None);
    for d in descriptors {
        if let Some(w) = d.strip_suffix('w') {
            if width.is_some() || density.is_some() {
                return None;
            }
            width = Some(integer(w)?);
        } else if let Some(x) = d.strip_suffix('x').filter(|x| crate::element_state::is_valid_floating_point(x)) {
            if width.is_some() || density.is_some() || height.is_some() {
                return None;
            }
            density = Some(x.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0)?);
        } else {
            if height.is_some() || density.is_some() {
                return None;
            }
            height = Some(integer(d.strip_suffix('h')?)?);
        }
    }
    (height.is_none() || width.is_some()).then(|| (density.unwrap_or(1.0), width))
}

// Whether `img` "allows auto-sizes" (HTML): it loads lazily, and its own `sizes` begins with `auto`. A `<source>`'s `auto`
// is the image's width then too, wherever in the list it is, and so is a `<source>` of no `sizes`.
pub(crate) fn allows_auto_sizes(arena: &RealmArena, img: NodeId) -> bool {
    arena.get(img).is_some_and(|n| {
        n.plain_attr("loading").is_some_and(|l| l.eq_ignore_ascii_case("lazy"))
            && n.plain_attr("sizes").and_then(|s| s.split(',').next()).is_some_and(|first| first.eq_ignore_ascii_case("auto"))
    })
}
// …the list `sizes` with that width, `width`, for each item that is `auto` and nothing else (HTML: "a single
// <ident-token>").
fn with_auto(sizes: &str, width: f64) -> String {
    let mut input = ParserInput::new(sizes);
    let mut parser = Parser::new(&mut input);
    let (mut out, mut from) = (String::new(), parser.position());
    loop {
        parser.skip_whitespace();
        let at = parser.position();
        let item: Result<(), ParseError<'_, ()>> = parser.parse_until_before(Delimiter::Comma, |p| Ok(p.expect_ident_matching("auto")?));
        if item.is_ok() {
            out.push_str(parser.slice(from..at));
            out.push_str(&format!("{width}px"));
            from = parser.position();
        }
        if parser.next().is_err() {
            break;
        }
    }
    out.push_str(parser.slice_from(from));
    out
}

// The URL `img` fetches ("select an image source", in brief): its picture's selected source's candidates, else its
// own `srcset`'s, over its `src`. Where its own srcset has only densities and no `1x`, `src` joins it as `1x`
// (`srcset="big 99x"` still fetches `src` on a display of one pixel a CSS pixel). Width-described candidates (`Nw`) take their
// density from the source size its `sizes` gives (`source_size`), one of a density beside them keeping it (HTML "normalize
// the source densities"). The candidate chosen is the smallest density at or above `ratio` (the document's: viewport.rs `pixel_ratio`), else the
// largest — with its density. None where it names nothing.
pub(crate) fn select(arena: &RealmArena, img: NodeId, ratio: f64, media_matches: &dyn Fn(&str) -> bool, source_size: &dyn Fn(&str) -> f64) -> Option<(String, f64)> {
    let node = arena.get(img)?;
    // (…a preload's `<link>`: its `imagesrcset`'s and `imagesizes`', over its `href` — HTML "create link options from element")
    if node.is_html_named("link") {
        return choose(node.plain_attr("href"), node.plain_attr("imagesrcset"), true, ratio, &|| source_size(node.plain_attr("imagesizes").unwrap_or("")));
    }
    let picked = picture_source(arena, img, media_matches);
    let (srcset, sizes) = match picked.and_then(|s| arena.get(s)) {
        Some(s) => (s.plain_attr("srcset"), s.plain_attr("sizes")),
        None => (node.plain_attr("srcset"), node.plain_attr("sizes")),
    };
    // (…`auto` the image's laid-out width where it has had a box — HTML: "the concrete object size's width" — which only a
    // resumed lazy load is chosen after: image_requests.rs `resume`)
    choose(node.plain_attr("src"), srcset, picked.is_none(), ratio, &|| {
        let auto = allows_auto_sizes(arena, img);
        let laid = auto.then(|| arena.auto_width(img)).flatten().filter(|w| *w > 0.0);
        let sizes = sizes.unwrap_or(if auto { "auto" } else { "" });
        laid.map_or_else(|| source_size(sizes), |width| source_size(&with_auto(sizes, width)))
    })
}
// …of the candidates of `srcset`, `size` their source size, and `src`, which joins those of its own element's (`joins`).
fn choose(src: Option<&str>, srcset: Option<&str>, joins: bool, ratio: f64, size: &dyn Fn() -> f64) -> Option<(String, f64)> {
    let mut candidates = parse_srcset(srcset.unwrap_or(""));
    if candidates.is_empty() {
        return src.map(|s| (s.to_owned(), 1.0));
    }
    if candidates.iter().any(|c| c.width.is_some()) {
        let size = size();
        for c in &mut candidates {
            c.density = c.width.map_or(c.density, |width| f64::from(width) / size);
        }
    } else if joins && !candidates.iter().any(|c| c.density == 1.0) {
        if let Some(src) = src.filter(|s| !s.is_empty()) {
            candidates.push(Candidate { url: src, density: 1.0, width: None });
        }
    }
    // (…of those of one density the first, as of a source size of 0, which makes every width infinitely dense)
    candidates.sort_by(|a, b| a.density.total_cmp(&b.density));
    candidates.dedup_by(|b, a| a.density == b.density);
    let chosen = candidates.iter().find(|c| c.density >= ratio).or(candidates.last())?;
    Some((chosen.url.to_owned(), chosen.density))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_images_width_for_auto() {
        assert_eq!(with_auto("(width > 1px) 9px, /**/ AUTO , calc(auto)", 20.5), "(width > 1px) 9px, /**/ 20.5px, calc(auto)");
        assert_eq!(with_auto("(width > 1px) auto, auto 2px,, auto", 20.5), "(width > 1px) auto, auto 2px,, 20.5px");
        assert_eq!(with_auto("autos, 1px", 2.0), "autos, 1px");
    }

    #[test]
    fn parses_candidates() {
        let c = parse_srcset(" a.png 2x , data:image/png;base64,AA== 1.5x,b.png 100w,c.png,, d.png");
        let got: Vec<(&str, f64, Option<i32>)> = c.iter().map(|c| (c.url, c.density, c.width)).collect();
        assert_eq!(got, vec![("a.png", 2.0, None), ("data:image/png;base64,AA==", 1.5, None), ("b.png", 1.0, Some(100)), ("c.png", 1.0, None), ("d.png", 1.0, None)]);
        assert!(parse_srcset(" , ").is_empty());
        // (…each as Chrome 159 and Firefox 162 have it)
        for good in ["", "1e1x", ".5x", "100w 5h", "5h 100w", "0x", "-0x", "2147483647w"] {
            assert_eq!(parse_srcset(&format!("a.png {good}, b.png")).len(), 2, "{good}");
        }
        for bad in ["1q", "1x 2x", "1w 1x", "-1x", "0w", "1.5w", "x", "w", "1h", "5h 1x", "+1x", "1X", "(1x, 2x)", "1x(", "1.x", "NaNx", "Infinityx", "1e999x", "2147483648w"] {
            assert_eq!(parse_srcset(&format!("b.png, a.png {bad}")).len(), 1, "{bad}");
        }
    }
}
