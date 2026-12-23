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
fn decodable_image_type(t: &str) -> bool {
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
    width: Option<u64>,
}

// "Parse a srcset attribute" (§4.8.4.3.10): candidates separated by commas BETWEEN them, a URL being a run of
// non-whitespace (a `data:` URL keeps its own commas, a trailing one ends it), each followed by its descriptors up to
// the next comma.
pub(crate) fn parse_srcset(s: &str) -> Vec<Candidate<'_>> {
    let is_ws = |c: u8| matches!(c, b' ' | b'\t' | b'\n' | b'\x0C' | b'\r');
    let b = s.as_bytes();
    let (n, mut i) = (b.len(), 0);
    let mut out = Vec::new();
    while i < n {
        while i < n && (is_ws(b[i]) || b[i] == b',') {
            i += 1;
        }
        if i >= n {
            break;
        }
        let start = i;
        while i < n && !is_ws(b[i]) {
            i += 1;
        }
        let mut url = &s[start..i];
        let mut descriptors = "";
        if url.ends_with(',') {
            url = url.trim_end_matches(',');
        } else {
            while i < n && is_ws(b[i]) {
                i += 1;
            }
            let from = i;
            while i < n && b[i] != b',' {
                i += 1;
            }
            descriptors = s[from..i].trim_matches(|c: char| c.is_ascii() && is_ws(c as u8));
            if i < n {
                i += 1;
            }
        }
        if url.is_empty() {
            continue;
        }
        let (mut density, mut width) = (1.0, None);
        for token in descriptors.split(|c: char| c.is_ascii() && is_ws(c as u8)).filter(|t| !t.is_empty()) {
            if let Some(x) = token.strip_suffix('x').filter(|x| !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit() || c == b'.')) {
                density = leading_float(x);
            } else if let Some(w) = token.strip_suffix('w').filter(|w| !w.is_empty() && w.bytes().all(|c| c.is_ascii_digit())) {
                width = w.parse().ok();
            }
        }
        out.push(Candidate { url, density, width });
    }
    out
}
// Script's parseFloat of digits and dots: the longest leading run that is a number (`1.5.2` is 1.5), NaN for none, or for
// one past what a number holds.
fn leading_float(s: &str) -> f64 {
    let mut end = s.len();
    while end > 0 {
        if let Ok(v) = s[..end].parse::<f64>() {
            return if v.is_finite() { v } else { f64::NAN };
        }
        end -= 1;
    }
    f64::NAN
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
// (`srcset="big 99x"` still fetches `src` at a device pixel ratio of 1). Width-described candidates (`Nw`) take their
// density from the source size its `sizes` gives (`source_size`), a density-described one in the same set dropped (HTML
// "parse a srcset attribute": a set with a width descriptor is one of widths). The candidate chosen is the smallest
// density at or above 1 (the display's ratio), else the largest — with its density. None where it names nothing.
pub(crate) fn select(arena: &RealmArena, img: NodeId, media_matches: &dyn Fn(&str) -> bool, source_size: &dyn Fn(&str) -> f64) -> Option<(String, f64)> {
    let node = arena.get(img)?;
    let picked = picture_source(arena, img, media_matches);
    let (srcset, sizes) = match picked.and_then(|s| arena.get(s)) {
        Some(s) => (s.plain_attr("srcset"), s.plain_attr("sizes")),
        None => (node.plain_attr("srcset"), node.plain_attr("sizes")),
    };
    let src = node.plain_attr("src");
    let mut candidates = parse_srcset(srcset.unwrap_or(""));
    if candidates.is_empty() {
        return src.map(|s| (s.to_owned(), 1.0));
    }
    if candidates.iter().any(|c| c.width.is_some()) {
        // (…`auto` the image's laid-out width where it has a box — HTML: "the concrete object size's width" — which only a
        // resumed lazy load is chosen after: image_requests.rs `resume`)
        let auto = allows_auto_sizes(arena, img);
        let laid = auto.then(|| crate::geometry::rendered_box(arena, img)).flatten().map(|b| b[2]).filter(|w| *w > 0.0);
        let sizes = sizes.unwrap_or(if auto { "auto" } else { "" });
        let size = laid.map_or_else(|| source_size(sizes), |width| source_size(&with_auto(sizes, width)));
        candidates.retain(|c| c.width.is_some());
        for c in &mut candidates {
            c.density = c.width.unwrap_or(0) as f64 / size;
        }
    } else if picked.is_none() && !candidates.iter().any(|c| c.density == 1.0) {
        if let Some(src) = src.filter(|s| !s.is_empty()) {
            candidates.push(Candidate { url: src, density: 1.0, width: None });
        }
    }
    // (…of a source size of 0, every one infinitely dense: the first, of no natural size)
    candidates.retain(|c| c.density > 0.0);
    candidates.sort_by(|a, b| a.density.total_cmp(&b.density));
    let chosen = candidates.iter().find(|c| c.density >= 1.0).or(candidates.last())?;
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
        let got: Vec<(&str, f64, Option<u64>)> = c.iter().map(|c| (c.url, c.density, c.width)).collect();
        assert_eq!(got, vec![("a.png", 2.0, None), ("data:image/png;base64,AA==", 1.5, None), ("b.png", 1.0, Some(100)), ("c.png", 1.0, None), ("d.png", 1.0, None)]);
        assert!(parse_srcset(" , ").is_empty());
    }
}
