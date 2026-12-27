// What an `<object>` or an `<embed>` shows of the resource it names (HTML's object processing model and embed setup
// steps): a child navigable at the document its response makes, an image, or — an `<object>`'s — its fallback content.
// Its resource is fetched by a navigation of the element, as a frame's is (frame_navigation.rs, `RESOURCE_NAV`), whose
// response says which (frame_response.rs): only a document's makes it a child navigable.

use web_atoms::ns;

use crate::dom::{nid_arg, realm, realm_id, NodeData, NodeId, RealmArena};

// What processing one came to, for the bindings to go on by (bridge.entry.js `processPluginElement`, `pluginShows`): its
// resource is to be fetched; its `load`, or its `error`, is to fire; its fallback content is shown now, or no longer.
const PLUGIN_LOADS: u32 = 1;
pub(crate) const PLUGIN_LOADED: u32 = 1 << 1;
pub(crate) const PLUGIN_FAILED: u32 = 1 << 2;
pub(crate) const PLUGIN_FALLBACK_CHANGED: u32 = 1 << 3;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "pluginBegin", plugin_begin);
    crate::dom::register(scope, ns, "pluginsRendered", plugins_rendered);
    crate::dom::register(scope, ns, "pluginDocumentMade", plugin_document_made);
}

// The resource an element is to process: none — it names none, or shows none where it is — or none but the plugin its
// `type` alone asks for; one it could show nothing of; or one to fetch. (…refused for its `type`, the URL no fetch asks for)
enum Resource {
    None,
    Typed,
    Refused(Option<String>),
    Fetched,
}

// The resource the connected `<embed>` or `<object>` `id` (of document `doc`) names: its `src`'s, its `data`'s, parsed
// against `doc`'s base URL. None in a document with no browsing context, or for a descendant of an `<object>` not
// showing its fallback content (rendered.rs `object_shows_fallback`) — it shows its resource instead — or of a media
// element, whose children are no content of its. Refused, where the URL parses to none or is a `javascript:` one, which is
// no resource to fetch (Chrome and Firefox alike); where its `type` is one nothing here shows, which HTML lets a user
// agent not fetch for, as Chrome and Firefox do not; and where two documents among its own and those above it are at the
// URL already: HTML, which has an `<iframe>` nest none (frame_navigation.rs `src_leads_nowhere`), says nothing of these, and
// Chrome and Firefox let a document hold itself once.
fn resource(arena: &mut RealmArena, id: NodeId, doc: NodeId) -> Resource {
    if !arena.document_states.has_browsing_context(doc) || !arena.is_connected(id) {
        return Resource::None;
    }
    let Some(n) = arena.get(id).filter(|n| n.is_plugin()) else { return Resource::None };
    let raw = n.plain_attr(if object(n) { "data" } else { "src" }).map(str::to_owned);
    let typed = n.plain_attr("type").is_some_and(|t| !t.is_empty());
    let within = n.realm;
    let shown = named_type(n).is_none_or(|t| t == OCTET_STREAM || kind_of(&t) != Kind::Unsupported);
    let mut at = n.parent;
    while let Some(p) = at.and_then(|p| arena.get(p)) {
        if (p.is_html_named("object") && !crate::rendered::object_shows_fallback(p)) || p.is_html_named("video") || p.is_html_named("audio") {
            return Resource::None;
        }
        at = p.parent;
    }
    let raw = match raw {
        None if typed => return Resource::Typed,
        None => return Resource::None,
        Some(raw) if raw.is_empty() => return Resource::None,
        Some(raw) => raw,
    };
    let Some(url) = arena.parse_document_url(doc, &raw).filter(|url| url.protocol() != "javascript:") else { return Resource::Refused(None) };
    if !shown {
        return Resource::Refused(Some(url.href().to_owned()));
    }
    if !crate::url_ops::matches_about_blank(&url) && arena.ancestor_documents_at(within, url.href()) > 1 {
        return Resource::Refused(None);
    }
    Resource::Fetched
}
fn object(n: &NodeData) -> bool {
    n.is_html_named("object")
}

// __dom.pluginBegin(el, doc) -> what the `<embed>` or `<object>` `el` (of document `doc`) goes on to as it connects, or as
// its `src` / `data` / `type` change (`PLUGIN_*`): its resource's fetch, or — with none to fetch — nothing, or its
// fallback content.
fn plugin_begin(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(el), Some(doc)) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else { return rv.set_uint32(0) };
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    if !arena.waiting_plugins.is_empty() {
        arena.waiting_plugins.retain(|&waiting| waiting != el);
        arena.note_observers();
    }
    let done = match resource(arena, el, doc) {
        Resource::Fetched => PLUGIN_LOADS,
        Resource::Refused(unasked) => {
            // (…a violation of the document's policy all the same: Chrome, WPT object-in-svg-foreignobject)
            if let Some(url) = unasked {
                crate::csp::frame_blocked(scope, cid, &url, el);
            }
            shows(scope, cid, el, Shown::Failed)
        }
        Resource::Typed => {
            crate::csp::plugin_without_url(scope, cid);
            shows(scope, cid, el, Shown::Nothing)
        }
        Resource::None => shows(scope, cid, el, Shown::Nothing),
    };
    rv.set_uint32(done);
}

// Whether the plugin `el` of realm `cid` is to wait, its resource not fetched, for it to be rendered, which none that is
// not loads anything before: HTML shows an `<object>`'s fallback content then, and has an `<embed>` not potentially active
// — and processes neither again, which Chrome does once it is rendered. Asked at each rendering update a change owes
// (observations.rs `PLUGINS`).
pub(crate) fn waits(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId) -> bool {
    if crate::rendered::rendered_in(scope, cid, el, true, false) != Some(false) {
        return false;
    }
    let arena = realm(scope, cid);
    if !arena.waiting_plugins.contains(&el) {
        arena.waiting_plugins.push(el);
        arena.note_observers();
    }
    true
}
// __dom.pluginsRendered() -> the calling realm's plugins that waited and are rendered now, to be processed again
// (`processPluginElement`).
fn plugins_rendered(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let (mut rendered, mut waiting) = (Vec::new(), Vec::new());
    for el in std::mem::take(&mut realm(scope, cid).waiting_plugins) {
        if !realm(scope, cid).is_connected(el) {
            continue;
        }
        let shown = crate::rendered::rendered_in(scope, cid, el, true, false) == Some(true);
        if shown { &mut rendered } else { &mut waiting }.push(el);
    }
    let arena = realm(scope, cid);
    arena.waiting_plugins = waiting;
    arena.note_observers();
    crate::observations::ran(arena, crate::observations::PLUGINS);
    rv.set(crate::dom::nodes_value(scope, cid, &rendered));
}

// What an element shows of a response: the document it makes; an image, one that failed to decode none; nothing, its
// resource of no type shown here; nothing, its resource none.
pub(crate) enum Shown {
    Document,
    Image(crate::image_decode::Bitmap),
    Failed,
    Nothing,
    // …no response at all, a network error: an `<embed>`'s `load`, an `<object>`'s `error`
    Unreachable,
}

const OCTET_STREAM: &str = "application/octet-stream";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Document,
    Image,
    Unsupported,
}
// What shows a resource of MIME type `essence`: a child navigable — a document of it, a PDF viewer's — or, an `image/`
// type but an XML one's, the element itself.
fn kind_of(essence: &str) -> Kind {
    if essence.starts_with("image/") && !crate::mime::is_xml(essence) {
        Kind::Image
    } else if crate::mime::load(Some(essence), b"") == crate::mime::Load::Download {
        Kind::Unsupported
    } else {
        Kind::Document
    }
}
// The MIME type its `type` names, none for none.
fn named_type(n: &NodeData) -> Option<String> {
    n.plain_attr("type").and_then(crate::mime::parse).map(|t| t.essence)
}

// What the element `n` shows of a response of status `status` (none a local URL's), its Content-Type `content_type` as it
// came and its body `body`: HTML's object processing model, "determine the resource type" and "handler" — an `<embed>`'s
// alike, but for the status, which the embed setup steps ignore on purpose. A resource of a type nothing here shows fails,
// with an `error` where HTML only shows the fallback content: Chrome and Firefox fire it, and an image that failed to
// decode shows it with none, as HTML and Firefox have it.
pub(crate) fn shown(n: &NodeData, status: Option<u32>, content_type: Option<&str>, body: &[u8]) -> Shown {
    if object(n) && status.is_some_and(|s| !(200..=299).contains(&s)) {
        return Shown::Failed;
    }
    let named = named_type(n).filter(|t| t != OCTET_STREAM);
    let essence = match crate::mime::supplied(content_type) {
        Some(t) if t == OCTET_STREAM || (t == "text/plain" && crate::mime::is_binary(body)) => {
            named.filter(|t| kind_of(t) == Kind::Image).unwrap_or_else(|| OCTET_STREAM.to_owned())
        }
        Some(t) => t,
        None => named.unwrap_or_else(|| crate::mime::computed(None, body)),
    };
    match kind_of(&essence) {
        Kind::Image => decoded(body).map_or(Shown::Nothing, Shown::Image),
        Kind::Document => Shown::Document,
        Kind::Unsupported => Shown::Failed,
    }
}
// (…a decoder's panic on a malformed file no crash of the page's)
fn decoded(body: &[u8]) -> Option<crate::image_decode::Bitmap> {
    match std::panic::catch_unwind(|| crate::image_decode::decode(body, None)) {
        Ok(crate::image_decode::Decoded::Bitmap(b)) => Some(b),
        _ => None,
    }
}

// The element `el` of realm `cid` shows `what`: its natural size set — which the layout sizes it from as an `<img>`'s
// (walk.rs) — the image it draws, and an `<object>`'s
// fallback content shown where it shows nothing else (`STATE_OBJECT_FALLBACK`) — and what the bindings do of it (`PLUGIN_*`):
// the events a document's own load does not fire, an `<embed>`'s nothing no event.
pub(crate) fn shows(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId, what: Shown) -> u32 {
    let Some((object, state, sized)) = realm(scope, cid).get(el).map(|n| (object(n), n.state, n.natural_size.is_some())) else { return 0 };
    let fallback = object && !matches!(what, Shown::Document | Shown::Image(_));
    let (natural, image, event) = match what {
        Shown::Document => (None, None, 0),
        Shown::Image(image) => (Some(image.natural), Some(image), PLUGIN_LOADED),
        Shown::Unreachable if !object => (None, None, PLUGIN_LOADED),
        Shown::Failed | Shown::Unreachable => (None, None, if object { PLUGIN_FAILED } else { 0 }),
        Shown::Nothing => (None, None, 0),
    };
    crate::image_requests::show_plugin_image(scope, el, image);
    let arena = realm(scope, cid);
    arena.set_natural_size(el, natural);
    let switched = (state & crate::dom::STATE_OBJECT_FALLBACK != 0) != fallback;
    if switched {
        arena.set_state(el, state ^ crate::dom::STATE_OBJECT_FALLBACK);
    }
    // (…its box laid out again before an event a listener reads its size in)
    if switched || sized || natural.is_some() {
        arena.note_shown_changed(1);
    }
    event | if switched { PLUGIN_FALLBACK_CHANGED } else { 0 }
}

// __dom.pluginDocumentMade(el) — the content navigable of the `<object>` or `<embed>` `el` is at a new document, its
// resource's or one it went on to since: the element's natural size that one's, an SVG document's by its root's attributes
// as an image's is, any other's none.
fn plugin_document_made(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(el) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let root = arena.frame_realm(el).and_then(|r| arena.realm_document(r)).and_then(|doc| crate::scroll_boxes::document_element(arena, doc));
    let natural = root.and_then(|root| arena.get(root)).filter(|n| n.ns == ns!(svg) && &*n.local_name == "svg").map(|n| crate::image_decode::svg_natural_size(|name| n.plain_attr(name), &Default::default()));
    if natural.is_some() || arena.get(el).is_some_and(|n| n.natural_size.is_some()) {
        arena.set_natural_size(el, natural);
        arena.note_shown_changed(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_shows_a_type() {
        for document in ["text/html", "application/xhtml+xml", "text/xml", "image/svg+xml", "text/plain", "application/json", "application/pdf"] {
            assert!(kind_of(document) == Kind::Document, "{document}");
        }
        for image in ["image/png", "image/foo"] {
            assert!(kind_of(image) == Kind::Image, "{image}");
        }
        for none in ["application/zip", "application/x-shockwave-flash", OCTET_STREAM] {
            assert!(kind_of(none) == Kind::Unsupported, "{none}");
        }
    }
}
