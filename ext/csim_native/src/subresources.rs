// The resources connecting an SVG `<use>` fetches — its external document (sprites.rs), what an instance of that leads to — each
// with its Resource Timing entry and a controlling service worker's `fetch` event. Which ones, by what URL and initiator, is
// decided here; each once for the page (`RealmState::timed_resources`).

use std::collections::HashSet;

use rustc_hash::FxHashMap;
use web_atoms::ns;

use crate::dom::{NodeId, NodeKind, RealmArena};
use crate::sprites::{AskedFor, Wanted};

// The resources `timed_resources` handed out for the page, by initiator and URL — and the images
// and `@import`s whose entries it filed (resource_timing.rs `filed_once`: "img", "css"), as its memory cache serves them
// after. (An SVG `<use>`'s external document is a resource of another type, kept apart: `use`.)
pub(crate) type TimedResources = HashSet<(&'static str, String)>;

// The responses still to land of what the document's `<use>`s, hints and media elements fetched (`Landing`), each by a number
// of its own until its task has run — what each document of a `<use>` came to, by its URL: whether it is one a `<use>` can
// reference a piece of (kept, as the page fetches it once) — and the document each `<use>` waits for, whose `load` or
// `error` it fires then; none for one that has fired, till its `href` changes.
#[derive(Default)]
pub(crate) struct Landings {
    made: u32,
    landing: FxHashMap<u32, Landing>,
    settled: FxHashMap<String, bool>,
    // (…with the number it began to wait at, in whose order they are told)
    waits: FxHashMap<NodeId, (u32, Option<String>)>,
    // …the `<use>`s of one that has settled, whose events the next task fires.
    due: Vec<UseEvent>,
}
// A `<use>`, the document it references, and whether that is one.
pub(crate) type UseEvent = (NodeId, String, bool);
// …one of them: what lands, the load gate of its task where the document's load waits for it, and its Resource Timing entries,
// one as it arrived and one cancelled (none of one that files none, or has filed it).
pub(crate) struct Landing {
    pub(crate) lands: Lands,
    pub(crate) gate: Option<u32>,
    pub(crate) entries: Option<[v8::Global<v8::Value>; 2]>,
}
pub(crate) enum Lands {
    // A document a `<use>` or a property references a piece of, as it was asked for, or an image in one, by its URL: its body
    // where it is of use.
    Document(crate::sprites::Asked, Option<Vec<u8>>),
    Image(String, Option<Vec<u8>>),
    // What a `<link>` prefetches, and whether it loads.
    Link { el: NodeId, ok: bool },
    // The entry alone of what a media element or a track fetched, which its own task takes.
    Entry(NodeId),
    // What a `<link>` preloads: its fetch's number, its key, the host's slot its response is in, when that is in, on the clock,
    // and whether it loads (subresource_obtain.rs `run_preload`).
    Preload { id: u32, key: crate::preload_map::Key, slot: u32, due_at: f64, ok: bool },
}
impl Landings {
    pub(crate) fn begin(&mut self, landing: Landing) -> u32 {
        self.made += 1;
        self.landing.insert(self.made, landing);
        self.made
    }
    pub(crate) fn gated(&mut self, id: u32, gate: Option<u32>) {
        if let Some(landing) = self.landing.get_mut(&id) {
            landing.gate = gate;
        }
    }
    pub(crate) fn take(&mut self, id: u32) -> Option<Landing> {
        self.landing.remove(&id)
    }
    // …all of them, in the order they began.
    pub(crate) fn take_all(&mut self) -> Vec<Landing> {
        let mut all: Vec<_> = self.landing.drain().collect();
        all.sort_unstable_by_key(|(id, _)| *id);
        all.into_iter().map(|(_, landing)| landing).collect()
    }
    // …the preloads' whose responses are in by `clock`, their tasks yet to run, in the order they began: each one's slot, and the
    // entries it has yet to file, taken.
    pub(crate) fn preloads_in(&mut self, clock: f64) -> Vec<(u32, Option<[v8::Global<v8::Value>; 2]>)> {
        let mut all: Vec<_> = self
            .landing
            .iter_mut()
            .filter_map(|(&id, l)| match l.lands {
                Lands::Preload { slot, due_at, .. } if due_at <= clock => Some((id, slot, l.entries.take())),
                _ => None,
            })
            .collect();
        all.sort_unstable_by_key(|&(id, ..)| id);
        all.into_iter().map(|(_, slot, entries)| (slot, entries)).collect()
    }
    // …the one of what the `<link>`, the media element or the track `el` fetched.
    pub(crate) fn take_of(&mut self, el: NodeId) -> Option<Landing> {
        let id = self.landing.iter().find(|(_, l)| matches!(l.lands, Lands::Link { el: of, .. } | Lands::Entry(of) if of == el)).map(|(&id, _)| id);
        id.and_then(|id| self.take(id))
    }
    // …what the `<link>` `from` fetched left to `to`.
    pub(crate) fn link_passed(&mut self, from: NodeId, to: NodeId) {
        for landing in self.landing.values_mut() {
            if let Lands::Link { el, .. } = &mut landing.lands {
                if *el == from {
                    *el = to;
                }
            }
        }
    }
    // The element `el` freed: it waits for nothing.
    pub(crate) fn forget(&mut self, el: NodeId) {
        self.waits.remove(&el);
    }
    // The `<use>` `el` references a piece of the document `url` (none: of none) — `anew` where its `href` changed, else as it
    // is connected, which asks nothing of one that asked before: whether that document has settled, and how, whose event is
    // due then.
    pub(crate) fn wait(&mut self, el: NodeId, url: Option<&str>, anew: bool) -> Option<UseEvent> {
        if !anew && self.waits.contains_key(&el) {
            return None;
        }
        let Some(url) = url else {
            self.waits.remove(&el);
            return None;
        };
        // (…one waiting for it already waits on, in its place)
        if self.waits.get(&el).is_some_and(|(_, of)| of.as_deref() == Some(url)) {
            return None;
        }
        let settled = self.settled.get(url).map(|&ok| (el, url.to_owned(), ok));
        self.made += 1;
        self.waits.insert(el, (self.made, Some(url.to_owned())));
        settled
    }
    // An event due, whether it is the first of its task's; and those of a task, taken.
    pub(crate) fn event_due(&mut self, event: UseEvent) -> bool {
        self.due.push(event);
        self.due.len() == 1
    }
    pub(crate) fn events_due(&mut self) -> Vec<UseEvent> {
        std::mem::take(&mut self.due)
    }
    // …whether `el` waits for `url` still: no more.
    pub(crate) fn waited(&mut self, el: NodeId, url: &str) -> bool {
        self.waits.get_mut(&el).is_some_and(|(_, waits)| waits.take_if(|of| of == url).is_some())
    }
    // The document `url` settled: the `<use>`s that wait for it, in the order they began to.
    pub(crate) fn settle(&mut self, url: &str, ok: bool) -> Vec<NodeId> {
        self.settled.insert(url.to_owned(), ok);
        self.waiting(url)
    }
    pub(crate) fn waiting(&self, url: &str) -> Vec<NodeId> {
        let mut waiting: Vec<(u32, NodeId)> = self.waits.iter().filter(|(_, (_, of))| of.as_deref() == Some(url)).map(|(&el, &(at, _))| (at, el)).collect();
        waiting.sort_unstable_by_key(|&(at, _)| at);
        waiting.into_iter().map(|(_, el)| el).collect()
    }
}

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
// code above, and over it whether its request's destination is `track` — else `image` (an SVG `<use>`'s document).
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

// The resources the SVG `<use>` `id` of the external document `url` (`use_reference`) fetches as it is connected, those the page
// has not fetched yet, each `(initiator, url, code)`, its Resource Timing initiator type and its request's code: that document,
// 'other' (resource-timing/initiator-type/svg), an image (whatwg/fetch#1012) — and what an instance of it leads to (sprites.rs
// `sprite_wants`), its images 'image'. (A video's poster is one of the images: image_requests.rs; its media data its load
// algorithm's: media.rs.)
pub(crate) fn timed_resources(arena: &mut RealmArena, id: NodeId, url: &str) -> Vec<(&'static str, String, u32)> {
    if arena.sprite_leads_nowhere(id, url) {
        return Vec::new();
    }
    let mut out: Vec<_> = arena
        .sprite_wants(id)
        .into_iter()
        .map(|wanted| match wanted {
            Wanted::Document(url) => {
                let code = document_request(arena, &url, AskedFor::Use);
                ("other", url, code)
            }
            Wanted::Image(url, crossorigin) => ("image", url, cors_code(crossorigin.as_deref())),
        })
        .collect();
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

// A same-origin request's code for a URL of `origin`: its document's own, else refused.
fn same_origin(arena: &RealmArena, origin: String) -> u32 {
    if origin == arena.location.origin() { SAME_ORIGIN } else { SAME_ORIGIN_REFUSED }
}
// The code of the request for the SVG document `url` a property names a piece of, `asked` for so (sprites.rs).
pub(crate) fn document_request(arena: &RealmArena, url: &str, asked: AskedFor) -> u32 {
    match asked {
        AskedFor::Cors => CORS,
        AskedFor::Use | AskedFor::SameOrigin => ada_url::Url::parse(url, None).map_or(SAME_ORIGIN_REFUSED, |u| same_origin(arena, u.origin())),
    }
}
// …and the mode and credentials mode a `cors` code (`cors_of`) is.
pub(crate) fn timed_cors_request(code: u32) -> (&'static str, &'static str) {
    match code & !TRACK {
        NO_CORS => ("no-cors", "include"),
        CORS_CREDENTIALS => ("cors", "include"),
        SAME_ORIGIN | SAME_ORIGIN_REFUSED => ("same-origin", "include"),
        _ => ("cors", "same-origin"),
    }
}
