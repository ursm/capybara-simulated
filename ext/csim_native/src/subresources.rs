// The resources connecting an element fetches with no element's load to report to — a video's poster (media.rs `Posters`), an
// SVG `<use>`'s external document (sprites.rs) — each with its Resource Timing entry and a controlling service worker's `fetch`
// event. Which ones, by what URL and initiator, is decided here; each once for the page (`RealmState::timed_resources`).

use std::collections::HashSet;

use web_atoms::ns;

use crate::dom::{NodeId, NodeKind, RealmArena};
use crate::sprites::Wanted;

// The resources `timed_resources` handed out for the page, by initiator and URL — and the images
// and `@import`s whose entries it filed (resource_timing.rs `filed_once`: "img", "css"), as its memory cache serves them
// after. (An SVG `<use>`'s external document is a resource of another type, kept apart: `use`.)
pub(crate) type TimedResources = HashSet<(&'static str, String)>;

// What a resource's request carries of its element's `crossorigin`: none (a no-cors request), `anonymous` (cors, the
// same-origin credentials mode), `use-credentials` (cors, credentials included).
const NO_CORS: u32 = 0;
const CORS: u32 = 1;
const CORS_CREDENTIALS: u32 = 2;
// …or none of another origin's (a same-origin request): a track's of a media element of no `crossorigin` (HTML's track
// processing model, its potential-CORS request's "same-origin fallback flag"), an SVG `<use>`'s external document.
const SAME_ORIGIN: u32 = 3;
// …and such a request of another origin's URL than its document's: a network error before any worker could answer it
// (Fetch "main fetch": a same-origin request's to another origin), no request made.
pub(crate) const SAME_ORIGIN_REFUSED: u32 = 4;
// A timed resource's code, which its consumer's kind carries (J_TIMED's high bits, subresource_plan.rs): its `crossorigin`
// code above, and over it whether its request's destination is `track` — else `image` (a poster, an SVG `<use>`'s
// document).
pub(crate) const TRACK: u32 = 1 << 4;
pub(crate) fn timed_destination(code: u32) -> &'static str {
    if code & TRACK != 0 { "track" } else { "image" }
}

// The URL an SVG `<use>` element `id` references in another document — its `href`, else its XLink one, trimmed and
// parsed against `doc`'s base URL, the fragment (which names the piece, not the resource) dropped — or None for a
// same-document reference (`#id`), none, or no URL, and in a document with no browsing context, which loads nothing.
pub(crate) fn use_reference(arena: &mut RealmArena, id: NodeId, doc: NodeId) -> Option<String> {
    if !arena.document_states.has_browsing_context(doc) {
        return None;
    }
    let n = arena.get(id).filter(|n| n.kind == NodeKind::Element && n.ns == ns!(svg) && &*n.local_name == "use")?;
    let raw = n.svg_href()?;
    let s = raw.trim().to_owned();
    if s.is_empty() || s.starts_with('#') {
        return None;
    }
    let mut url = arena.parse_document_url(doc, &s)?;
    url.set_hash(None);
    Some(url.href().to_owned())
}

// The resources connecting element `id` (of document `doc`) fetches, those the page has not fetched
// yet, each `(initiator, url, code)` — its Resource Timing initiator type and its request's code — none in a document with no browsing context, which loads nothing:
//   a `<video>`'s `poster` ('video', an image) —
//     its media data the element's own fetch, its load algorithm's (media.rs), and its tracks' theirs (text_tracks.rs);
//   an SVG `<use>`'s external document (`use_reference`), 'other' (resource-timing/initiator-type/svg), an image
//     (whatwg/fetch#1012) — and what an instance of that leads to (sprites.rs `sprite_wants`), its images 'image'.
pub(crate) fn timed_resources(arena: &mut RealmArena, id: NodeId, doc: NodeId) -> Vec<(&'static str, String, u32)> {
    if !arena.document_states.has_browsing_context(doc) {
        return Vec::new();
    }
    let Some(n) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { return Vec::new() };
    let video = n.is_html_named("video");
    let poster = n.plain_attr("poster").filter(|poster| video && !poster.is_empty()).map(str::to_owned);
    let poster = poster.and_then(|raw| arena.parse_document_url(doc, &raw).map(|url| (raw, url.href().to_owned())));
    // (…a poster's a plain request, its credentials included: HTML's poster frame steps)
    let mut out: Vec<_> = poster.iter().map(|(_, url)| ("video", url.clone(), NO_CORS)).collect();
    if use_reference(arena, id, doc).is_some() {
        out.extend(arena.sprite_wants(id).into_iter().map(|wanted| match wanted {
            Wanted::Document(url) => {
                let cors = ada_url::Url::parse(&url, None).map_or(SAME_ORIGIN_REFUSED, |u| same_origin(arena, u.origin()));
                ("other", url, cors)
            }
            Wanted::Image(url, crossorigin) => ("image", url, cors_code(crossorigin.as_deref())),
        }));
    }
    // (…and the poster frame the video's `poster` names — whichever video's connecting fetched it: media.rs `Posters`)
    if video {
        arena.posters.name(id, poster);
    }
    let seen = &mut arena.timed_resources;
    out.retain(|(initiator, url, _)| seen.insert((initiator, url.clone())));
    out
}

// The code of the request for the `<track>` file `url` of the media element `media` (HTML's track processing model): by
// the media element's `crossorigin`, and where it has none a same-origin one, which a `data:` URL is to any document.
pub(crate) fn track_request(arena: &RealmArena, media: NodeId, url: &str) -> u32 {
    TRACK | match cors_of(arena, media) {
        NO_CORS if url.starts_with("data:") => SAME_ORIGIN,
        NO_CORS => ada_url::Url::parse(url, None).map_or(SAME_ORIGIN_REFUSED, |u| same_origin(arena, u.origin())),
        cors => cors,
    }
}

// What element `id`'s `crossorigin` asks of its resource's request (fetch_rules.rs `cors_request`).
fn cors_of(arena: &RealmArena, id: NodeId) -> u32 {
    cors_code(arena.get(id).and_then(|n| n.plain_attr("crossorigin")))
}
fn cors_code(crossorigin: Option<&str>) -> u32 {
    match crate::fetch_rules::cors_request(crossorigin, false) {
        ("no-cors", _) => NO_CORS,
        (_, "include") => CORS_CREDENTIALS,
        _ => CORS,
    }
}

// …and the mode and credentials mode a `cors` code (`cors_of`) is.
// A same-origin request's code for a URL of `origin`: its document's own, else refused.
fn same_origin(arena: &RealmArena, origin: String) -> u32 {
    if origin == arena.location.origin() { SAME_ORIGIN } else { SAME_ORIGIN_REFUSED }
}
pub(crate) fn timed_cors_request(code: u32) -> (&'static str, &'static str) {
    match code & !TRACK {
        NO_CORS => ("no-cors", "include"),
        CORS_CREDENTIALS => ("cors", "include"),
        SAME_ORIGIN | SAME_ORIGIN_REFUSED => ("same-origin", "include"),
        _ => ("cors", "same-origin"),
    }
}
