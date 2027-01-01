// HTML's render-blocking mechanism (§3.1.6): the elements a document is not rendered before — its parser's style sheets, a
// script, a sheet or a `<style>` with `blocking=render`, a `<link rel=expect>` — and whether it is rendered now, which the
// rendering update asks (timers.rs, animation_ops.rs): held, no animation frame callback, observation, autofocus, `pagereveal`
// or animation of it comes, while its tasks go on.
//
// An element is in the set for as long as what it was put there for is under way — the style sheet it obtains, the script it
// prepared — which their own lists know (script_lists.rs, link_loads.rs): the set is asked, and told only where an element may
// have another load, which puts it in again or not (`unblock_rendering`).

use crate::dom::{realm, NodeId, RealmArena};
use crate::token_list::{link_types, LINK_ALTERNATE};

// A realm's document's render-blocking element set (`RealmState::render_blocking`).
#[derive(Default)]
pub(crate) struct RenderBlocking {
    // Those put in for a resource, a sheet's owner or a script, and the sheet owners a load may yet put in…
    pending: Vec<Pending>,
    // …and the expect links, each with the fragment it names, as it stands and decoded.
    expects: Vec<(NodeId, Vec<String>)>,
    // The script the parser stopped at last, whose ancestors are the elements it has open (HTML "stack of open elements").
    stopped_at: Option<NodeId>,
    // The script the parser waits on ahead of the body, by the number of what was prepared (script_lists.rs): it holds rendering
    // wherever its element goes meanwhile (Chrome 159 and Firefox 162).
    awaited: Option<u32>,
}

struct Pending {
    el: NodeId,
    // Whether it blocks rendering whatever its `blocking` says (HTML "implicitly potentially render-blocking").
    implied: bool,
    // Whether it is in the set still: what it was put in for is not over, nor was it taken out of the document since…
    blocks: bool,
    // …and whether it was as its request was made: that one's "render-blocking".
    requested: bool,
}

// Whether `el`'s blocking tokens have `render` (HTML §2.5.8).
fn names_render(arena: &RealmArena, el: NodeId) -> bool {
    arena.get(el).and_then(|n| n.plain_attr("blocking")).is_some_and(|v| v.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("render")))
}
fn is_expect(arena: &RealmArena, el: NodeId) -> bool {
    arena.get(el).is_some_and(|n| n.is_html_named("link") && n.plain_attr("rel").is_some_and(|v| v.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("expect"))))
}

// Whether what `el` is in the set for is under way in the realm of state `s`.
fn under_way(s: &crate::dom::RealmState, el: NodeId) -> bool {
    s.script_lists.holds(el) || s.link_loads.holds(el) || s.parser_decided.contains_key(&el)
}
impl RenderBlocking {
    fn unblock(&mut self, which: impl Fn(NodeId) -> bool) {
        for p in self.pending.iter_mut().filter(|p| which(p.el)) {
            p.blocks = false;
        }
    }
}

impl RealmArena {
    // Whether realm `realm`'s document takes no part in a rendering update now: its rendering suppressed for a view transition,
    // or render-blocked.
    pub(crate) fn rendering_held(&self, realm: i32) -> bool {
        self.rendering_suppressed(realm) || self.render_blocked(realm)
    }
    // Whether realm `realm`'s document is render-blocked: it "allows adding render-blocking elements" as its parser is at work, or
    // it has one. A document rendered once is held no more, nor is one whose parser is over by its having no body — where
    // HTML's text asks for the body alone, Chrome 159 and Firefox 162 go on rendering a page that took its body out
    // (render_blocking_spec.rb). The timeout HTML leaves to the implementation is none: a page's sheet comes in or fails.
    pub(crate) fn render_blocked(&self, realm: i32) -> bool {
        let Some(doc) = self.realm_document(realm) else { return false };
        if self.document_states.lifecycle(doc).revealed {
            return false;
        }
        if self.allows_render_blocking(doc) {
            return true;
        }
        self.realm_state(realm).is_some_and(|s| {
            let blocking = &s.render_blocking;
            if self.document_states.lifecycle(doc).is_parsing() && blocking.awaited.is_some_and(|script| s.script_lists.has_prepared(script)) {
                return true;
            }
            // (…one whose `blocking` asks no more let go of, where HTML has no steps: Chrome 159, as WPT's
            // remove-attr-unblocks-rendering.optional.html asks; Firefox 162 holds on)
            blocking.pending.iter().any(|p| p.blocks && (p.implied || names_render(self, p.el)) && self.is_in(p.el, doc) && under_way(s, p.el))
                || self.document_states.lifecycle(doc).is_parsing() && blocking.expects.iter().any(|(el, fragments)| self.expects(doc, *el, fragments, blocking.stopped_at))
        })
    }
    // Whether `doc`, an HTML document its parser is at work on, has no body yet.
    pub(crate) fn allows_render_blocking(&self, doc: NodeId) -> bool {
        self.document_states.lifecycle(doc).is_parsing() && self.document_mode(Some(doc)).1 && self.body_element(doc).is_none()
    }
    fn is_in(&self, el: NodeId, doc: NodeId) -> bool {
        self.shadow_including_root(el) == doc
    }
    // Whether the expect link `el` still waits for what `fragments` indicate: nothing, or an element the parser has open.
    fn expects(&self, doc: NodeId, el: NodeId, fragments: &[String], stopped_at: Option<NodeId>) -> bool {
        self.is_in(el, doc) && self.indicated_part(doc, fragments).is_none_or(|e| stopped_at.is_some_and(|at| self.is_inclusive_ancestor(e, at)))
    }
    // HTML "block rendering on" `el`, whose style sheet or script is under way — an element of realm `cid`'s document, where that
    // allows it — or `implied`, a sheet or a script its parser put in before the body, of an HTML document alone (Firefox 162
    // holds an XHTML one for its sheets too, Chrome 159 none).
    pub(crate) fn block_rendering(&mut self, cid: i32, el: NodeId, implied: bool) {
        let Some(doc) = self.realm_document(cid).filter(|&doc| self.is_in(el, doc)) else { return };
        if !(if implied { self.document_mode(Some(doc)).1 } else { self.allows_render_blocking(doc) }) {
            return;
        }
        let Some(blocking) = self.realm_state_mut(cid).map(|s| &mut s.render_blocking) else { return };
        match blocking.pending.iter_mut().find(|p| p.el == el) {
            Some(p) => (p.blocks, p.requested) = (true, true),
            None => blocking.pending.push(Pending { el, implied, blocks: true, requested: true }),
        }
    }
    // …on the parser's script `el`, prepared as `script`, which it waits on ahead of the body: its element in the set, and the wait.
    pub(crate) fn block_rendering_by_parser(&mut self, cid: i32, el: NodeId, script: u32) {
        self.block_rendering(cid, el, true);
        if let Some(s) = self.realm_state_mut(cid).filter(|s| s.render_blocking.pending.iter().any(|p| p.el == el && p.blocks)) {
            s.render_blocking.awaited = Some(script);
        }
    }
    // The style sheet owner `el` the parser of realm `cid`'s document put in ahead of its body: in the set where its sheet is under
    // way (`blocks`), and where a load of it before the body is there puts it (`sheet_under_way`).
    pub(crate) fn sheet_owner_parsed(&mut self, cid: i32, el: NodeId, blocks: bool) {
        if blocks {
            self.block_rendering(cid, el, true);
        } else if let Some(state) = self.realm_state_mut(cid) {
            state.render_blocking.pending.push(Pending { el, implied: true, blocks: false, requested: false });
        }
    }
    // HTML "unblock rendering" on `el`: its style sheet in — no later one of it holds a page that has its body.
    pub(crate) fn unblock_rendering(&mut self, cid: i32, el: NodeId) {
        if let Some(state) = self.realm_state_mut(cid) {
            state.render_blocking.unblock(|e| e == el);
        }
    }
    // …on `el`, a load of it beginning, where the one before is over: its request is render-blocking only as `el` is put in the set
    // for it. (…one under way goes on with the request made for it, where its URL is the same)
    pub(crate) fn load_begins(&mut self, cid: i32, el: NodeId) {
        let Some(s) = self.realm_state_mut(cid).filter(|s| !under_way(s, el)) else { return };
        if let Some(p) = s.render_blocking.pending.iter_mut().find(|p| p.el == el) {
            (p.blocks, p.requested) = (false, false);
        }
    }
    // …on each element of the subtree `root`, just taken out of realm `cid`'s document ("whenever a render-blocking element
    // becomes browsing-context disconnected"): one put back is in the set again only where its new load puts it.
    pub(crate) fn unblock_rendering_in(&mut self, cid: i32, root: NodeId) {
        let Some(blocking) = self.realm_state(cid).map(|s| &s.render_blocking).filter(|b| b.pending.iter().any(|p| p.blocks)) else { return };
        let gone: Vec<NodeId> = blocking.pending.iter().map(|p| p.el).filter(|&el| self.shadow_including_inclusive_ancestor(root, el)).collect();
        if let Some(state) = self.realm_state_mut(cid) {
            state.render_blocking.unblock(|el| gone.contains(&el));
        }
    }
    // Whether `el` was put in the set whatever its `blocking` says: a style sheet's owner the parser of realm `cid`'s document made.
    fn implied_to_block(&self, cid: i32, el: NodeId) -> bool {
        self.realm_state(cid).is_some_and(|s| s.render_blocking.pending.iter().any(|p| p.el == el && p.implied))
    }
    // Whether the request made for `el`, or for a module script of `url`, is "render-blocking", which its Resource Timing entry
    // tells: "If el is currently render-blocking, then set request's render-blocking to true" as it is made, whatever becomes of
    // `el` before its response — so not a `blocking=render` past the body's start, nor a preload a blocking sheet takes, both of
    // which Chrome 159 says of (Firefox 162 has no entry blocking at all).
    pub(crate) fn blocks_rendering(&mut self, cid: i32, el: Option<NodeId>, url: &str) -> bool {
        let Some(doc) = self.realm_document(cid) else { return false };
        let pending: Vec<NodeId> = self.realm_state(cid).map(|s| s.render_blocking.pending.iter().filter(|p| p.requested).map(|p| p.el).collect()).unwrap_or_default();
        if el.is_some() {
            return el.is_some_and(|el| pending.contains(&el));
        }
        pending.into_iter().any(|el| {
            let src = self.get(el).and_then(crate::script::script_source).map(str::to_owned);
            src.and_then(|src| self.parse_document_url(doc, &src)).is_some_and(|src| src.href() == url)
        })
    }
    // …where its `blocking` attribute asks for it: a script or a sheet a script inserted, a script that does not block the parser.
    pub(crate) fn block_rendering_if_asked(&mut self, cid: i32, el: NodeId) {
        if names_render(self, el) {
            self.block_rendering(cid, el, false);
        }
    }
    // HTML "process internal resource links": the expect links of realm `cid`'s document whose element is there let go of — asked as
    // the parser stops at a script (`stopped_at`), which may take out what they waited for, and as a script names an element.
    pub(crate) fn settle_expects(&mut self, cid: i32, stopped_at: Option<NodeId>) {
        let Some(blocking) = self.realm_state_mut(cid).map(|s| &mut s.render_blocking) else { return };
        if stopped_at.is_some() {
            blocking.stopped_at = stopped_at;
        }
        if blocking.expects.is_empty() {
            return;
        }
        let stopped_at = blocking.stopped_at;
        let mut expects = std::mem::take(&mut blocking.expects);
        let Some(doc) = self.realm_document(cid) else { return };
        expects.retain(|(el, fragments)| self.expects(doc, *el, fragments, stopped_at));
        if let Some(state) = self.realm_state_mut(cid) {
            state.render_blocking.expects = expects;
        }
    }
    // The fragment the expect link `el` of `doc` names, where its URL is the document's: none for no `href`, or one that names no
    // element (an empty fragment, the top of the document).
    fn expected_fragments(&mut self, doc: NodeId, el: NodeId) -> Option<Vec<String>> {
        let href = self.get(el)?.plain_attr("href").filter(|h| !h.is_empty())?.to_owned();
        let url = self.parse_document_url(doc, &href)?.href().to_owned();
        let (url, fragment) = url.split_once('#')?;
        let page = self.document_url(doc, false);
        if url != page.split('#').next().unwrap_or_default() || fragment.is_empty() {
            return None;
        }
        Some(crate::realm_location::fragment_names(fragment))
    }
}

// HTML "process internal resource link" of `el`, a `<link>` of realm `cid`'s inserted, or whose `rel`, `href`, `media` or `blocking`
// changed: waiting where it is an expect link that names an element of its document, matches the environment and asks to block
// rendering — taken in while the document has no body, or as its parser put it in before that (`parsed`).
pub(crate) fn process_expect(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId, parsed: bool) {
    let arena = realm(scope, cid);
    let held = arena.realm_state(cid).is_some_and(|s| s.render_blocking.expects.iter().any(|(e, _)| *e == el));
    let expect = is_expect(arena, el);
    if !held && !expect {
        return;
    }
    let Some(doc) = arena.realm_document(cid).filter(|&doc| arena.is_in(el, doc)) else { return };
    let allowed = held || parsed || arena.allows_render_blocking(doc);
    let fragments = if expect && allowed && names_render(arena, el) && crate::link_resource::media_matches(scope, cid, el) {
        realm(scope, cid).expected_fragments(doc, el)
    } else {
        None
    };
    let Some(blocking) = realm(scope, cid).realm_state_mut(cid).map(|s| &mut s.render_blocking) else { return };
    blocking.expects.retain(|(e, _)| *e != el);
    if let Some(fragments) = fragments {
        blocking.expects.push((el, fragments));
    }
}

// What the fetch of the style sheet of `el` begun blocks rendering with, the document allowing it: one a script inserted that
// asks to, and one its parser made, fetched anew before the body is there (HTML; Firefox 162 too, Chrome 159 not) — of a sheet
// that styles the page now, no alternative one, nor one whose `media` does not match (Chrome 159, Firefox 162).
pub(crate) fn sheet_under_way(scope: &mut v8::PinScope<'_, '_>, cid: i32, el: NodeId) {
    let arena = realm(scope, cid);
    let alternate = arena.get(el).is_none_or(|n| link_types(n.plain_attr("rel").unwrap_or("")) & LINK_ALTERNATE != 0);
    if (names_render(arena, el) || arena.implied_to_block(cid, el)) && !alternate && crate::link_resource::media_matches(scope, cid, el) {
        realm(scope, cid).block_rendering(cid, el, false);
    }
}
