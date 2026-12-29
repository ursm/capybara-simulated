// What a `<link>` obtains, and whether what it fetched is what it asked for (HTML "fetch and process the linked
// resource", by its link types): the engine's plan of a link's load, and its verdict on the response — its load's steps
// link_loads.rs's, its fetch subresource_obtain.rs's.

use crate::dom::{nid_arg, realm, realm_id, NodeId, RealmArena, STATE_LINK_SKIPPED};
use crate::token_list::{link_types, LINK_ALTERNATE, LINK_MODULEPRELOAD, LINK_PREFETCH, LINK_PRELOAD, LINK_STYLESHEET};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "linkSkipped", link_skipped_op);
}

// What a link's load does (`link_plan`): nothing — no fetch, no event; fail at once — its `error`, no fetch; or fetch.
pub(crate) const PLAN_NONE: u32 = 0;
pub(crate) const PLAN_FAIL: u32 = 1;
pub(crate) const PLAN_FETCH: u32 = 2;
// The resources a link obtains, by its link types (`link_plan`'s second answer): a style sheet, a prefetch, a module
// preload, and a preload — one that is none of the others. A manifest none: HTML `rel=manifest` fetches it, for a web
// application not installed, "when the user agent deems it necessary" (as the user installs it), which no test asks for
// — Firefox 162 not on load, Chrome 159 on load, a `link` entry in its Resource Timing; and both preload a
// `rel="manifest preload"` (measured 2026-12-17).
pub(crate) const OBTAINS_STYLESHEET: u32 = 1;
pub(crate) const OBTAINS_PREFETCH: u32 = 1 << 1;
pub(crate) const OBTAINS_MODULEPRELOAD: u32 = 1 << 2;
pub(crate) const OBTAINS_PRELOAD: u32 = 1 << 3;

pub(crate) struct Plan {
    pub(crate) verdict: u32,
    pub(crate) obtains: u32,
    pub(crate) module_destination: Option<&'static str>,
    pub(crate) preload_destination: Option<&'static str>,
}
// A link's request's destination, which its Fetch Metadata reports (HTML "fetch and process the linked resource"): a
// sheet's `style`, a module preload's its `as`'s module type's (a JavaScript module's `script`), a preload's its `as`'s,
// a hint's none — of a link that `obtains` those, of those destinations its `as` names.
pub(crate) fn link_destination(obtains: u32, module: Option<&'static str>, preload: Option<&'static str>) -> &'static str {
    if obtains & OBTAINS_STYLESHEET != 0 {
        "style"
    } else if obtains & OBTAINS_MODULEPRELOAD != 0 {
        module.map_or("", |d| if d == "text" { "script" } else { d })
    } else if obtains & OBTAINS_PRELOAD != 0 {
        preload.unwrap_or("")
    } else {
        ""
    }
}

// A link's plan, `media_matches` asked of its `media` where that decides it: a disabled one obtains nothing; a style
// sheet whose `type` names no styling language no sheet (HTML `rel=stylesheet`: "If the type attribute is present ...
// the user agent must not fetch", Chrome and Firefox no event at all — rv-r13-probe `s4_badtype`); a
// modulepreload or a preload whose `media` does not match obtains nothing — a preload until a change of it matches (the
// element's `STATE_LINK_SKIPPED`, which `linkSkipped` reads: HTML `rel=preload`'s "previously not obtained
// due to the media attribute not matching the environment, is changed or removed"), and so one whose `type` names none of its
// destination's (`matches_destination`) — a modulepreload not then either,
// whose appropriate times name no `media` change (Firefox 162 alike; Chrome 158 fetches a lone one, and neither a style
// sheet's — measured 2026-12-11); a preload whose `as` names no preload destination nothing; one with no `href` nothing — but an image's preload with an
// `imagesrcset`;
// a modulepreload whose `as` names a destination no module is fails without a fetch; anything else fetches.
pub(crate) fn link_plan(arena: &mut RealmArena, id: NodeId, media_matches: impl FnOnce(&str) -> bool) -> Plan {
    let none = Plan { verdict: PLAN_NONE, obtains: 0, module_destination: None, preload_destination: None };
    let Some(n) = arena.get(id) else { return none };
    if n.plain_attr("disabled").is_some() {
        return none;
    }
    let rel = link_types(n.plain_attr("rel").unwrap_or(""));
    let stylesheet = rel & LINK_STYLESHEET != 0 && crate::sheet_owners::style_is_css(n);
    let preload = rel & LINK_PRELOAD != 0 && rel & (LINK_STYLESHEET | LINK_MODULEPRELOAD | LINK_PREFETCH) == 0;
    let media_matched = (rel & LINK_MODULEPRELOAD != 0 || preload) && n.plain_attr("media").is_none_or(media_matches);
    // (…a style sheet's modulepreload obtained where its media matches, the sheet whatever it is — headless Chrome one
    // `load` of a `rel="stylesheet modulepreload" media="not all"`, the sheet's)
    let module = rel & LINK_MODULEPRELOAD != 0 && (!stylesheet || media_matched);
    let obtains = u32::from(stylesheet) * OBTAINS_STYLESHEET
        | u32::from(!stylesheet && rel & LINK_PREFETCH != 0) * OBTAINS_PREFETCH
        | u32::from(module) * OBTAINS_MODULEPRELOAD
        | u32::from(preload) * OBTAINS_PRELOAD;
    let as_value = n.plain_attr("as").unwrap_or("");
    let module_destination = if module { crate::script::modulepreload_destination(as_value) } else { None };
    let preload_destination = if preload { crate::script::preload_destination(as_value) } else { None };
    let named = |attr: &str| n.plain_attr(attr).is_some_and(|value| !value.is_empty());
    let href = named("href") || (preload_destination == Some("image") && named("imagesrcset"));
    let typed = preload_destination.is_none_or(|d| matches_destination(n.plain_attr("type").unwrap_or(""), d));
    let skipped = (module || preload) && !stylesheet && !(media_matched && typed);
    let owed = preload && skipped;
    if let Some(n) = arena.get_mut_quietly(id) {
        n.state = if owed { n.state | STATE_LINK_SKIPPED } else { n.state & !STATE_LINK_SKIPPED };
    }
    let verdict = if skipped || (preload && preload_destination.is_none()) || obtains == 0 || !href {
        PLAN_NONE
    } else if module && !stylesheet && module_destination.is_none() {
        PLAN_FAIL
    } else {
        PLAN_FETCH
    };
    Plan { verdict, obtains, module_destination, preload_destination }
}

// Whether a preload's `type` matches its `destination` (HTML "matches", §4.6.7 `preload`): none, one of a `fetch`'s, or a MIME
// type of that destination's the engine reads.
fn matches_destination(ty: &str, destination: &str) -> bool {
    if ty.is_empty() || destination.is_empty() {
        return true;
    }
    let Some(essence) = crate::mime::parse(ty).map(|m| m.essence) else { return false };
    match destination {
        "font" => FONT_TYPES.contains(&essence.as_str()),
        "image" => crate::image_source::decodable_image_type(&essence),
        "script" => crate::script::is_javascript_mime(&essence),
        "style" => essence == "text/css",
        _ => essence == "text/vtt",
    }
}
// …the font MIME types (MIME Sniffing) of the formats font_files.rs reads.
const FONT_TYPES: [&str; 16] = [
    "application/font-cff", "application/font-off", "application/font-sfnt", "application/font-ttf", "application/font-woff", "application/vnd.ms-opentype",
    "application/x-font-opentype", "application/x-font-otf", "application/x-font-truetype", "application/x-font-ttf", "font/collection", "font/otf", "font/sfnt",
    "font/ttf", "font/woff", "font/woff2",
];

// Whether a link's fetched response is what it obtains (HTML "process the linked resource", by its link types),
// whoever answered it, the network or a service worker: a style sheet's — `sheet_owners.rs` `sheet_response_accepted`;
// a module preload's — a module of its destination's kind (`script.rs` `module_content`); a preload's — none `nosniff`
// refuses its destination (`fetch_rules.rs` `blocked_by_nosniff`). The fetch's own failure — a network error, a non-ok
// status — is the caller's.
pub(crate) fn link_response_accepted(
    obtains: u32,
    module_destination: &str,
    preload_destination: &str,
    content_type: &str,
    nosniff: &str,
    quirks: bool,
    same_origin: impl FnOnce() -> bool,
) -> bool {
    let stylesheet = obtains & OBTAINS_STYLESHEET != 0;
    if stylesheet && !crate::sheet_owners::sheet_response_accepted(content_type, nosniff, quirks, same_origin) {
        return false;
    }
    if obtains & OBTAINS_MODULEPRELOAD != 0 && !stylesheet && !crate::script::module_content(content_type, module_destination) {
        return false;
    }
    !(obtains & OBTAINS_PRELOAD != 0 && crate::fetch_rules::blocked_by_nosniff(preload_destination, content_type, nosniff))
}

// …realm `cid`'s link `id`'s, its media matched on the realm's viewport (its request's destination its request plan's:
// subresource_plan.rs `destination_of`).
pub(crate) fn link_plan_here(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Plan {
    let matched = media_matches(scope, cid, id);
    link_plan(crate::dom::dom(scope).arena.enter(cid), id, |_| matched)
}

// Whether the link, as the parser creates it, contributes a script-blocking style sheet (HTML): one whose plan fetches a
// style sheet — none disabled, of another `type`, with no `href` — enabled as it is created, so no alternative one (its
// sheet disabled until it is chosen), and whose `media` matches the environment now. Chrome and Firefox wait for none of
// the others (rv-r13-probe `s4_media`, `s4_alt`, `s4_badtype`, `s4_disabled`).
pub(crate) fn link_blocks_scripts(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> bool {
    let alternate = realm(scope, cid).get(id).is_none_or(|n| link_types(n.plain_attr("rel").unwrap_or("")) & LINK_ALTERNATE != 0);
    if alternate {
        return false;
    }
    let plan = link_plan(crate::dom::dom(scope).arena.enter(cid), id, |_| true);
    plan.verdict == PLAN_FETCH && plan.obtains & OBTAINS_STYLESHEET != 0 && media_matches(scope, cid, id)
}
// Whether the element's `media` attribute, where it has one, matches the environment now.
pub(crate) fn media_matches(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> bool {
    let Some(media) = realm(scope, cid).get(id).and_then(|n| n.plain_attr("media").map(str::to_owned)) else { return true };
    let [w, h] = crate::viewport::of(scope, cid);
    crate::media_query_lists::matches(scope, cid, &media, (w as f32, h as f32))
}

// __dom.linkSkipped(nid) -> whether the link's last plan obtained nothing for its `media` or its `type` (a change of
// that is what plans it again).
fn link_skipped_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let cid = realm_id(scope);
    rv.set_bool(realm(scope, cid).get(id).is_some_and(|n| n.state & STATE_LINK_SKIPPED != 0));
}

#[cfg(test)]
mod tests {
    use super::*;

    // A style sheet by its type, a module preload by its module's kind, a preload by `nosniff` against its destination;
    // a link of several types by each.
    #[test]
    fn a_links_response_is_judged_by_what_it_obtains() {
        let ok = |obtains, module, preload, ct, nosniff| link_response_accepted(obtains, module, preload, ct, nosniff, false, || false);
        assert!(ok(OBTAINS_STYLESHEET, "", "", "text/css", "") && !ok(OBTAINS_STYLESHEET, "", "", "text/plain", ""));
        assert!(ok(OBTAINS_MODULEPRELOAD, "script", "", "text/javascript", "") && !ok(OBTAINS_MODULEPRELOAD, "style", "", "text/javascript", ""));
        assert!(!ok(OBTAINS_PRELOAD, "", "style", "text/plain", "nosniff") && ok(OBTAINS_PRELOAD, "", "font", "text/plain", "nosniff"));
        assert!(ok(OBTAINS_STYLESHEET | OBTAINS_MODULEPRELOAD, "script", "", "text/css", ""));
        assert!(ok(OBTAINS_PREFETCH, "", "", "text/html", "nosniff"));
    }
}
