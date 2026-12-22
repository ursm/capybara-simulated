// The resources connecting an element fetches that nothing here consumes — a media element's poster, media data and
// shown tracks, an SVG `<use>`'s external document — which the bindings fetch for what a page observes of them: their
// Resource Timing entries, and a controlling service worker's `fetch` events. Which ones, by what URL and initiator, is
// decided here; each once for the page (`RealmState::timed_resources`).

use std::collections::HashSet;

use web_atoms::ns;

use crate::dom::{NodeId, NodeKind, RealmArena};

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

// The resources connecting element `id` (of document `doc`) fetches for no consumer, those the page has not fetched
// yet, each `(initiator, url, code)` — its Resource Timing initiator type and its request's code (`TRACK` among its
// bits for a track's: its request's destination, what Fetch Metadata's `Sec-Fetch-Dest` reports, else an image's) —
// none in a document with no browsing context, which loads nothing:
//   a `<video>`'s `poster` ('video', an image);
//   each `<track default src>` child of a `<video>` / `<audio>` ('track': Chrome loads a track only when its mode shows,
//     the `default` tracks standing in) — its media data the element's own fetch, its load algorithm's (media.js);
//   an SVG `<use>`'s external document (`use_reference`), 'other' (resource-timing/initiator-type/svg), an image
//     (whatwg/fetch#1012).
pub(crate) fn timed_resources(arena: &mut RealmArena, id: NodeId, doc: NodeId) -> Vec<(&'static str, String, u32)> {
    if !arena.document_states.has_browsing_context(doc) {
        return Vec::new();
    }
    let Some(n) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { return Vec::new() };
    let video = n.is_html_named("video");
    // (…each by the element whose `crossorigin` its request takes, none for one of no CORS settings: a poster's)
    let mut wanted: Vec<(&'static str, u32, Option<NodeId>, String)> = Vec::new();
    if n.ns == ns!(html) {
        let attr = |name: &str| n.plain_attr(name).filter(|v| !v.is_empty()).map(str::to_owned);
        match &*n.local_name {
            tag @ ("video" | "audio") => {
                // (…a poster's a plain request, its credentials included: HTML's poster frame steps)
                if let Some(poster) = attr("poster").filter(|_| tag == "video") {
                    wanted.push(("video", 0, None, poster));
                }
                // (…a track's request by its media element's `crossorigin`: HTML's track processing model, "the state of
                // the parent media element's crossorigin content attribute")
                for &c in &n.children {
                    let Some(track) = arena.get(c).filter(|c| c.is_html_named("track") && c.plain_attr("default").is_some()) else { continue };
                    if let Some(src) = track.plain_attr("src").filter(|v| !v.is_empty()) {
                        wanted.push(("track", TRACK, Some(id), src.to_owned()));
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    let mut poster = None;
    for (initiator, track, el, raw) in wanted {
        let Some(url) = arena.parse_document_url(doc, &raw) else { continue };
        if initiator == "video" {
            poster = Some((raw, url.href().to_owned()));
        }
        let cors = match el.map_or(NO_CORS, |el| cors_of(arena, el)) {
            NO_CORS if track != 0 => same_origin(arena, url.origin()),
            cors => cors,
        };
        out.push((initiator, url.href().to_owned(), cors | track));
    }
    if let Some(url) = use_reference(arena, id, doc) {
        let cors = ada_url::Url::parse(&url, None).map_or(SAME_ORIGIN_REFUSED, |u| same_origin(arena, u.origin()));
        out.push(("other", url, cors));
    }
    // (…and the poster frame the video's `poster` names — whichever video's connecting fetched it: media.rs `Posters`)
    if video {
        arena.posters.name(id, poster);
    }
    let seen = &mut arena.timed_resources;
    out.retain(|(initiator, url, _)| seen.insert((initiator, url.clone())));
    out
}

// What element `id`'s `crossorigin` asks of its resource's request (fetch_rules.rs `cors_request`).
fn cors_of(arena: &RealmArena, id: NodeId) -> u32 {
    match crate::fetch_rules::cors_request(arena.get(id).and_then(|n| n.plain_attr("crossorigin")), false) {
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
