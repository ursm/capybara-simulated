// The style engine's sheets, as a document or a shadow root has them: each sheet owner's — a `<style>`'s made of its
// block (HTML "update a style block"), a `<link>`'s or an `<?xml-stylesheet?>`'s of the sheet fetched for its `href`
// (HTML "process the linked resource": sheet_fetch.rs, none before its load task processed it) — ONE per owner
// (`MadeSheet`), its `@import`s fetched in parallel and handed over as its owner's load task lands them (sheet_fetch.rs
// `resolve_imports`); and the list of them a document's or a shadow root's
// style engine is handed — the owners whose sheets take part, in tree order (`sheet_set`), its adopted ones after them
// (dom.rs `set_document_sheets`, `set_shadow_sheets`) — and WHEN: where a change made its cascade stale (`stale_cascade`:
// a `<style>` / `<link>` inserted, removed or rewritten, a CSSOM edit, a parse ended) or moved its rule set, the next
// read of its style has it handed them first (`fresh`), the bindings asking on a mark they read with no call.

use std::rc::Rc;

use crate::dom::{dom, nid_arg, realm, realm_id, register, NodeId, NodeKind, RealmArena, GEN_CASCADE, GEN_CONTAINERS, GEN_SHADOWS_FED, GEN_SHADOWS_TREE, GEN_STYLE_FED, GEN_STYLE_STALE, GEN_TREE};
use crate::font_files::Terminated;
use crate::sheet_owners::MadeSheet;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "ownerSheet", owner_sheet_op);
    register(scope, ns, "fetchedSheet", fetched_sheet_op);
    register(scope, ns, "styleFresh", style_fresh_op);
    register(scope, ns, "styleFlush", style_flush_op);
    register(scope, ns, "parsedSheets", parsed_sheets_op);
    register(scope, ns, "cascadeStale", cascade_stale_op);
}

impl RealmArena {
    // Realm `cid`'s cascade stale — a sheet of its document's added, removed or made again — or (`version`, a shadow
    // tree's, which its document's cascade key does not see) its rule set moved: either handed its engine at its next
    // style read (`fresh`) — and a rendering update's observations asked of it, as a change of its tree asks them: what
    // a new sheet resizes a ResizeObserver hears of, though no node changed.
    pub(crate) fn stale_cascade(&mut self, cid: i32, version: bool) {
        let Some(state) = self.realm_state_mut(cid) else { return };
        if version {
            state.generations.bump(GEN_CASCADE);
        } else {
            state.generations.set(GEN_STYLE_STALE, 1);
        }
        self.observers.note_observations(cid);
    }
    // …where a sheet came or went in the tree `node` is in — the version too on a page with shadow trees, whose sheets are
    // handed to the style engine by it.
    pub(crate) fn stale_cascade_of(&mut self, node: NodeId) {
        let Some(cid) = self.get(node).map(|n| n.realm) else { return };
        let (in_shadow, shadow_hosts) = (self.get(self.root_of(node)).is_some_and(|r| r.host.is_some()), self.shadow_hosts);
        self.stale_cascade(cid, in_shadow);
        if shadow_hosts {
            self.stale_cascade(cid, true);
        }
    }
    // …or its rule set moved by what its engine was handed already — an `@import` landed into a document sheet's tree
    // (sheet_fetch.rs `imports_land`): its generation moves, what reads by it — the layout's gate, the `@font-face`
    // rules (cascade.js `currentFontFaces`) — reads again, and nothing is handed the engine again for it.
    pub(crate) fn rules_handed(&mut self, cid: i32) {
        let Some(state) = self.realm_state_mut(cid) else { return };
        let g = &state.generations;
        let fed = g.get(GEN_STYLE_FED) == g.get(GEN_CASCADE);
        g.bump(GEN_CASCADE);
        if fed {
            g.set(GEN_STYLE_FED, g.get(GEN_CASCADE));
        }
        self.observers.note_observations(cid);
    }
}

// Realm `cid`'s style engine handed what it is to style with, where it was not yet: its document's cascade rebuilt
// where it is stale (`cascade_rekey`), its document's sheets handed again where the rule set moved since they were, and
// its shadow roots' where that or the tree did (`feed_shadows`) — none for a realm whose document has no document
// element — `host` the steps its feeds fetch a `<link>`'s sheet and an `@import` through (subresource-host.js).
pub(crate) fn fresh(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>) -> Result<(), Terminated> {
    let arena = realm(scope, cid);
    let Some(shadow_hosts) = arena.realm_state(cid).map(|s| s.shadow_hosts) else { return Ok(()) };
    // (…a document with no document element has no cascade to make: its marks settled, a document element inserted
    // making it stale again — sheet_owners.rs `sheet_owners_moved`)
    let Some(doc) = arena.realm_document(cid).filter(|&d| arena.first_element_child(d).is_some()) else {
        let g = &realm(scope, cid).generations;
        g.set(GEN_STYLE_STALE, 0);
        g.set(GEN_STYLE_FED, g.get(GEN_CASCADE));
        return Ok(());
    };
    let g = &realm(scope, cid).generations;
    if g.get(GEN_STYLE_STALE) != 0 {
        g.set(GEN_STYLE_STALE, 0);
        if let Some(owners) = rekey(scope, cid, doc) {
            feed_document(scope, cid, host, doc, &owners)?;
        }
    }
    let g = &realm(scope, cid).generations;
    if g.get(GEN_STYLE_FED) != g.get(GEN_CASCADE) {
        let owners = realm(scope, cid).sheet_set(doc).taking_part.clone();
        feed_document(scope, cid, host, doc, &owners)?;
    }
    let g = &realm(scope, cid).generations;
    let marks = [g.get(GEN_CASCADE), g.get(GEN_TREE)];
    if shadow_hosts && [g.get(GEN_SHADOWS_FED), g.get(GEN_SHADOWS_TREE)] != marks {
        g.set(GEN_SHADOWS_FED, marks[0]);
        g.set(GEN_SHADOWS_TREE, marks[1]);
        feed_shadows(scope, cid, host, doc)?;
    }
    let arena = realm(scope, cid);
    if arena.sheets.asks_containers {
        arena.generations.set(GEN_CONTAINERS, 1);
    }
    Ok(())
}
// …the document's cascade made of other sheets than the engine was last handed: they, the rule-set generation moved. Its base
// URL is the engine's either way: what is parsed from here on goes by it, and nothing there is styled anew for it.
fn rekey(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: NodeId) -> Option<Vec<NodeId>> {
    let size = crate::viewport::of(scope, cid);
    let d = dom(scope);
    let screen = crate::style::Screen { viewport: (size[0] as f32, size[1] as f32), touch: d.touch_input };
    let arena = d.arena.enter(cid);
    if let Some(engine) = d.styles.get_mut(&cid) {
        engine.parse_at(&arena.document_base_url(doc));
    }
    arena.cascade_rekey(d.styles.get(&cid), screen, doc, cid)
}

// The style engine's sheet of `owner`, made of `css` — the text its fetch gave, none for a `<style>`'s block (the data of
// its child Text nodes) — at `base` under `media` in a document of mode `quirks`: made again of other text, of the same
// text once the owner obtained another sheet (its count of them, sheet_owners.rs — HTML's "update a style block", which
// any change to a block's text is), a fetched one at another base, or any in another mode — in place where no CSSStyleSheet shows it, else
// anew under another id (`MadeSheet::shown`), `rev` moving either way — and given another media list in place, its rules
// kept. Its sheet while the owner's count holds (`owner_sheets`). As `(id, rev, what its `@import`s wait for)`, none
// for an owner freed.
fn make(scope: &mut v8::PinScope<'_, '_>, cid: i32, owner: NodeId, css: Option<Rc<str>>, base: &str, media: &str, quirks: bool) -> Option<(u32, u32, Vec<(String, Option<String>)>)> {
    let arena = realm(scope, cid);
    let count = arena.get(owner)?.sheet_gen;
    // (…another realm's record — the owner adopted from it — is its own realm's to let go of: this one makes its own)
    let made = match arena.made_sheets.get(&owner).cloned() {
        Some(m) if m.realm != cid => {
            arena.forget_made_sheet(owner);
            None
        }
        made => made,
    };
    // (…a sheet handed its text a fetched one — a `<link>`'s, an `<?xml-stylesheet?>`'s — of a location of its own)
    let located = css.is_some();
    // (…its text the same — the same text at once — or none, a `<style>`'s block, whose every change is a new count)
    let same_text = |m: &MadeSheet| match (&m.text, &css) {
        (None, None) => true,
        (Some(had), Some(css)) => Rc::ptr_eq(had, css) || had == css,
        _ => false,
    };
    // (…a block at the base it was made at, wherever its document's has gone since: Chrome and Firefox)
    let same = made.as_ref().filter(|m| (m.base == base || !located) && m.quirks == quirks && m.count == count && same_text(m)).cloned();
    let media_moved = same.as_ref().is_some_and(|m| m.media != media);
    let (id, rev, shown, waiting) = match (&same, made.as_ref()) {
        (Some(m), _) => (m.id, m.rev, m.shown, Vec::new()),
        (None, old) => {
            let text = match &css {
                Some(css) => css.to_string(),
                None => String::from_utf16_lossy(&arena.child_text(owner)),
            };
            let source = crate::sheets::SheetSource { css: text, base: base.to_owned(), media: media.to_owned(), constructed: false, located };
            let lock = arena.style_lock.0.clone();
            match old {
                Some(m) if !m.shown => (m.id, m.rev + 1, false, arena.sheets.replace(&lock, m.id, &source, quirks)),
                _ => {
                    let (id, waiting) = arena.sheets.make(&lock, &source, quirks);
                    (id, old.map_or(0, |m| m.rev + 1), false, waiting)
                }
            }
        }
    };
    let record = MadeSheet { realm: cid, id, rev, shown, text: css, base: base.to_owned(), media: media.to_owned(), quirks, count };
    arena.made_sheets.insert(owner, record);
    if same.is_none() {
        // (…a new sheet, made in place or anew, the owner's: its flags its own, as "add a CSS style sheet" begins them)
        if let Some(stored) = arena.sheets.stored_mut(id) {
            stored.owner = Some(owner);
            stored.located = located;
            stored.disabled = false;
            stored.enabled = false;
            stored.set_excluded = false;
        }
        arena.owner_sheets.insert(owner, (id, count));
        arena.sheet_epoch += 1;
    }
    if media_moved {
        crate::dom::own_sheet_in(scope, cid, id);
        let arena = realm(scope, cid);
        let lock = arena.style_lock.0.clone();
        arena.sheets.set_media(&lock, id, media, quirks);
        crate::dom::rules_moved_in(scope, cid, Some(id));
    }
    Some((id, rev, waiting))
}

// The document a connected owner is in — its node document: the root of its shadow-including tree.
fn document_of(arena: &RealmArena, owner: NodeId) -> Option<NodeId> {
    let root = arena.shadow_including_root(owner);
    arena.is_document(root).then_some(root)
}

// A `<style>`'s sheet (`make`), of its block at its document's base URL under its `media`, its `@import`s handed over.
fn style_sheet(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, style: NodeId) -> Result<Option<(u32, u32)>, Terminated> {
    let arena = realm(scope, cid);
    let Some((media, count)) = arena.get(style).map(|n| (n.plain_attr("media").unwrap_or("").to_owned(), n.sheet_gen)) else { return Ok(None) };
    // (…none of a block its document's policy refuses — asked as the sheet is made: one it has is no policy's to take)
    if arena.made_sheets.get(&style).is_none_or(|m| m.count != count) && crate::sheet_fetch::sheet_refused(scope, cid, style, None) {
        return Ok(None);
    }
    let arena = realm(scope, cid);
    let doc = document_of(arena, style);
    let base = doc.map(|d| arena.document_base_url(d)).unwrap_or_default();
    let quirks = arena.document_mode(doc).0;
    let (made, anew) = made_anew(scope, cid, style, |scope| make(scope, cid, style, None, &base, &media, quirks));
    let Some((id, rev, waiting)) = made else { return Ok(None) };
    if anew {
        crate::sheet_fetch::resolve_imports(scope, cid, host, waiting, doc, None, Some((style, (id, rev))))?;
    }
    Ok(Some((id, rev)))
}

// A `<link>`'s or an `<?xml-stylesheet?>`'s sheet (`make`), of the sheet fetched for its `href` (sheet_fetch.rs `fetch`:
// an `<?xml-stylesheet?>`'s as no element's, with no `charset` of its own) under its `media` — fetched once for the
// sheet it obtains (its count, `NodeData::sheet_gen`), whose text makes it again in another mode or under another media
// list — at the URL its response came from, origin-clean where that was CORS-same-origin, its `@import`s decoded in the
// encoding it decoded in. One with no response to use — a network error, a status not ok, a type not text/css, a fetch its
// document's abort cancelled — is an EMPTY sheet at the URL asked for, its owner's `.sheet` and in the style sheet list,
// as Chrome and Firefox make it (whose rules the page may add to where it is origin-clean), where HTML's "process the
// linked resource" creates a CSS style sheet only of a success. None where the browsers part or have none — its `href`
// empty, no URL or of a scheme no fetch knows (Chrome a sheet, Firefox none), its integrity refused (Firefox one, Chrome
// none), its document's policy refusing it (Chrome one, Firefox none) — not asked again until it obtains another (its
// request's `made_none`, sheet_fetch.rs). A `<link>`'s none until its load task has processed its fetch (its
// request's `processed`): HTML "process the linked resource" is what makes the sheet, and nothing sees it before —
// `.sheet` null, `document.styleSheets` and the cascade without it (Chrome and Firefox, rv-sh-probe `q01_gcs_ins`,
// `q02_gcs_parser`, `q30_link_gcs_early_load`).
fn fetched_sheet(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, owner: NodeId) -> Result<Option<(u32, u32)>, Terminated> {
    let arena = realm(scope, cid);
    let Some(n) = arena.get(owner) else { return Ok(None) };
    let pi = n.kind == NodeKind::ProcessingInstruction;
    let (href, media) = if pi {
        let attrs = crate::sheet_owners::pi_attributes(n).unwrap_or_default();
        let get = |name: &str| attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        (get("href"), get("media"))
    } else {
        (n.plain_attr("href").map(str::to_owned), n.plain_attr("media").map(str::to_owned))
    };
    let Some(href) = href.filter(|h| !h.is_empty()) else { return Ok(None) };
    let media = media.unwrap_or_default();
    let count = n.sheet_gen;
    let doc = document_of(arena, owner);
    let quirks = arena.document_mode(doc).0;
    // (…its origin-clean flag the kept sheet's, which a sheet made anew of its text takes too)
    let kept = arena.made_sheets.get(&owner).filter(|m| m.realm == cid && m.count == count).and_then(|m| Some((m.text.clone()?, m.base.clone(), m.id)));
    let url = doc.and_then(|d| arena.parse_document_url(d, &href)).map(|u| u.href().to_owned());
    if kept.is_none() {
        // (…but one of a scheme's — a `data:` URL's, a `blob:` URL's — read at once, as Chrome makes it as its link is
        // inserted: WPT dom/nodes/insertion-removing-steps/Node-appendChild-script-and-style.html, an earlier-inserted
        // script reading it)
        let network = url.as_deref().is_some_and(|u| crate::fetch_rules::fetch_route(u, 0, "") == crate::fetch_rules::ROUTE_NETWORK);
        let request = crate::sheet_fetch::request_of(arena, owner);
        if request.made_none {
            return Ok(None);
        }
        if !pi && network && !request.processed {
            request.read_unprocessed = true;
            return Ok(None);
        }
    }
    let (text, location, clean) = match kept {
        Some((text, location, id)) => {
            let clean = arena.sheets.stored_mut(id).is_some_and(|s| !s.origin_dirty);
            (text, location, clean)
        }
        None => {
            let sheet = match &url {
                Some(url) if !crate::sheet_fetch::makes_sheet(url) || crate::sheet_fetch::sheet_refused(scope, cid, owner, Some(url)) => None,
                Some(url) => Some(crate::sheet_fetch::fetch(scope, cid, host, (!pi).then_some(crate::sheet_fetch::Owner { id: owner, doc }), url, None, None)?),
                None => None,
            };
            let request = crate::sheet_fetch::request_of(realm(scope, cid), owner);
            request.made_none |= sheet.is_none();
            match sheet {
                Some(sheet) if !request.made_none => (Rc::from(sheet.text.unwrap_or_default()), sheet.location, sheet.clean),
                _ => return Ok(None),
            }
        }
    };
    let (made, anew) = made_anew(scope, cid, owner, |scope| make(scope, cid, owner, Some(text), &location, &media, quirks));
    let Some((id, rev, waiting)) = made else { return Ok(None) };
    let arena = realm(scope, cid);
    if let Some(stored) = arena.sheets.stored_mut(id) {
        stored.origin_dirty = !clean;
    }
    if anew {
        let environment = crate::sheet_fetch::encoding_of(arena, cid, &location).map(str::to_owned);
        crate::sheet_fetch::resolve_imports(scope, cid, host, waiting, doc, environment, Some((owner, (id, rev))))?;
    }
    Ok(Some((id, rev)))
}
// …`make`'s, and whether it made the sheet anew (its `@import`s, none of a sheet kept, asked for again) — as it did where the
// owner's was another realm's, whatever its id, which is of that realm's store.
type Made = Option<(u32, u32, Vec<(String, Option<String>)>)>;
fn made_anew(scope: &mut v8::PinScope<'_, '_>, cid: i32, owner: NodeId, make: impl FnOnce(&mut v8::PinScope<'_, '_>) -> Made) -> (Made, bool) {
    let had = realm(scope, cid).made_sheets.get(&owner).filter(|m| m.realm == cid).map(|m| (m.id, m.rev));
    let made = make(scope);
    let anew = made.as_ref().is_some_and(|(id, rev, _)| had != Some((*id, *rev)));
    (made, anew)
}

// The sheets of `owners` — a document's or a shadow root's that take part, in order (`sheet_set`) — each one's id: none
// for one that has none (`fetched_sheet`).
fn owner_sheet_ids(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, owners: &[NodeId]) -> Result<Vec<u32>, Terminated> {
    let mut ids = Vec::with_capacity(owners.len());
    for &owner in owners {
        ids.extend(owner_sheet(scope, cid, host, owner)?.map(|(id, _)| id));
    }
    Ok(ids)
}
// …one owner's: a `<style>`'s (`style_sheet`), else a fetched one (`fetched_sheet`).
pub(crate) fn owner_sheet(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, owner: NodeId) -> Result<Option<(u32, u32)>, Terminated> {
    let style = realm(scope, cid).get(owner).is_some_and(|n| n.kind == NodeKind::Element && &*n.local_name == "style");
    if style { style_sheet(scope, cid, host, owner) } else { fetched_sheet(scope, cid, host, owner) }
}

// The realm document `doc`'s sheets — those of `owners` — handed to its style engine, at its base URL: as of the rule-set
// generation now (`GEN_STYLE_FED`).
fn feed_document(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, doc: NodeId, owners: &[NodeId]) -> Result<(), Terminated> {
    let ids = owner_sheet_ids(scope, cid, host, owners)?;
    let arena = realm(scope, cid);
    let base = arena.document_base_url(doc);
    arena.generations.set(GEN_STYLE_FED, arena.generations.get(GEN_CASCADE));
    crate::dom::style_op(scope, cid, |scope| crate::dom::set_document_sheets(scope, cid, doc, &base, ids));
    Ok(())
}

// Each shadow root's own sheets in `doc` handed to the style engine — a root's again where the realm's rule-set
// generation moved since it was last (a shadow tree's sheets move it without the document's key seeing it) — the
// hosts the document's shadow-including tree has now (`shadow_including_elements`), which is how a host connected since
// is found.
fn feed_shadows(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, doc: NodeId) -> Result<(), Terminated> {
    let arena = realm(scope, cid);
    let version = arena.generations.get(crate::dom::GEN_CASCADE);
    let hosts = arena.shadow_including_elements(doc, |n| n.shadow_root.is_some());
    let roots: Vec<NodeId> = hosts.iter().filter_map(|&h| arena.get(h).and_then(|n| n.shadow_root)).collect();
    // (…a root no longer in it forgotten)
    let present: rustc_hash::FxHashSet<NodeId> = roots.iter().copied().collect();
    arena.shadow_sheets_fed.retain(|root, _| present.contains(root));
    for root in roots {
        if realm(scope, cid).shadow_sheets_fed.insert(root, version) == Some(version) {
            continue;
        }
        let owners = realm(scope, cid).sheet_set(root).taking_part.clone();
        let ids = owner_sheet_ids(scope, cid, host, &owners)?;
        crate::dom::style_op(scope, cid, |scope| crate::dom::set_shadow_sheets(scope, cid, root, ids));
    }
    Ok(())
}

fn host_arg<'s>(args: &v8::FunctionCallbackArguments<'s>, i: i32) -> Option<v8::Local<'s, v8::Function>> {
    v8::Local::<v8::Function>::try_from(args.get(i)).ok()
}
fn sheet_value(scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>, sheet: Option<(u32, u32)>) {
    let Some((id, rev)) = sheet else { return };
    let items = [v8::Integer::new_from_unsigned(scope, id).into(), v8::Integer::new_from_unsigned(scope, rev).into()];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.ownerSheet(styleNid, host) -> [sheetId, rev] of a connected `<style>`'s sheet (`style_sheet`), undefined for none.
fn owner_sheet_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(style), Some(host)) = (nid_arg(scope, &args, 0), host_arg(&args, 1)) else { return };
    let cid = realm_id(scope);
    if let Ok(sheet) = style_sheet(scope, cid, host, style) {
        sheet_value(scope, &mut rv, sheet);
    }
}

// __dom.fetchedSheet(ownerNid, host) -> [sheetId, rev] of a connected `<link>`'s or `<?xml-stylesheet?>`'s sheet —
// undefined for one with no `href`, or whose fetch failed (`fetched_sheet`).
fn fetched_sheet_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(owner), Some(host)) = (nid_arg(scope, &args, 0), host_arg(&args, 1)) else { return };
    let cid = realm_id(scope);
    if let Ok(sheet) = fetched_sheet(scope, cid, host, owner) {
        sheet_value(scope, &mut rv, sheet);
    }
}

// How many ms after now the `@import` tree of the sheet of a connected `<style>` or `<link>` comes in — its load task's,
// its critical subresources' — its sheet made now where it was not (`style_sheet`, `fetched_sheet`): the parse that makes
// it asks for its `@import`s, each fetched in parallel from then (sheet_fetch.rs `resolve_imports`). None for a sheet that
// imports nothing, or none.
pub(crate) fn imports_due(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, owner: NodeId) -> Result<Option<f64>, Terminated> {
    let Some(made) = owner_sheet(scope, cid, host, owner)? else { return Ok(None) };
    Ok(Some(crate::sheet_fetch::imports_due(realm(scope, cid), cid, owner, made)).filter(|&due| due >= 0.0))
}
// Whether `owner`, as the parser creates it, contributes a script-blocking style sheet (HTML): a `<link>`'s
// (link_resource.rs `link_blocks_scripts`), or a CSS `<style>`'s — HTML or SVG — whose `media` matches the environment
// now, and whose sheet — made now, as the parser's "update a style block" makes it (`style_sheet`) — has critical
// subresources: `@import`s, whose fetches its parse began (`imports_due`). What the sheet's parse takes for one is one
// — an escaped `@\69mport` (Chrome and Firefox import it, rv-r13-probe `s8_escaped`) — and nothing else is: one in a
// comment or a string, one after a style rule (CSS Cascade §2), a refused one (`s5_impcomment`, `s5_impstring`).
pub(crate) fn blocks_scripts(scope: &mut v8::PinScope<'_, '_>, cid: i32, host: v8::Local<'_, v8::Function>, owner: NodeId) -> Result<bool, Terminated> {
    let Some(n) = realm(scope, cid).get(owner) else { return Ok(false) };
    if n.is_html_named("link") {
        return Ok(crate::link_resource::link_blocks_scripts(scope, cid, owner));
    }
    if !crate::sheet_owners::is_sheet_owner(n) || !crate::sheet_owners::style_is_css(n) || !crate::link_resource::media_matches(scope, cid, owner) {
        return Ok(false);
    }
    let Some(made) = style_sheet(scope, cid, host, owner)? else { return Ok(false) };
    Ok(crate::sheet_fetch::imports_due(realm(scope, cid), cid, owner, made) >= 0.0)
}
// __dom.styleFresh(): the realm's style engine handed what it is to style with, where it was not yet (`brought_up`) —
// asked by the bindings before a read where a mark says so.
fn style_fresh_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let _ = brought_up(scope, cid);
}
// __dom.parsedSheets(beforeScript): the cascade made fresh for the style sheets whose elements the parser inserted since it
// last asked (`ScriptLists::sheets_parsed`) — before a script, now; before a custom element's connection or a frame's,
// marked stale for the first read that asks (a page of `<style>`s between custom elements rebuilt it once per element). One
// marked stale so blocks the next script all the same (HTML "has no style sheet that is blocking scripts"), though no
// fetch of it was made: the script's timers come after it.
fn parsed_sheets_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let before_script = args.get(0).is_true();
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let Some(lists) = arena.realm_state_mut(cid).map(|s| &mut s.script_lists) else { return };
    let parsed = std::mem::take(&mut lists.sheets_parsed);
    let stale = lists.sheets_stale;
    lists.sheets_stale = !before_script && (parsed || stale);
    if !parsed && !(before_script && stale) {
        return;
    }
    arena.stale_cascade(cid, false);
    if before_script {
        let _ = brought_up(scope, cid);
    }
}
// …of realm `cid`, the current one: its sheets fetched through its bindings' steps (`fresh`), none where it has none, and
// then its containers settled (container_queries.rs `settle`).
fn brought_up(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), Terminated> {
    if feed_due(realm(scope, cid), cid) {
        let Some(host) = crate::dom::host_step(scope, "subresourceHost") else { return Ok(()) };
        fresh(scope, cid, host)?;
    }
    crate::container_queries::settle(scope, cid);
    Ok(())
}
// Whether `fresh` has anything to do: what generations.js `styleFeedDue` reads off the same words with no call, but for
// whether a style may ask a container its size, which is `settle`'s to ask.
fn feed_due(arena: &RealmArena, cid: i32) -> bool {
    let g = &arena.generations;
    let cascade = g.get(GEN_CASCADE);
    g.get(GEN_STYLE_STALE) != 0
        || g.get(GEN_STYLE_FED) != cascade
        || (arena.realm_state(cid).is_some_and(|s| s.shadow_hosts) && [g.get(GEN_SHADOWS_FED), g.get(GEN_SHADOWS_TREE)] != [cascade, g.get(GEN_TREE)])
}
// __dom.styleFlush(): the realm's document styled as it stands (`styled`), as a forced `getComputedStyle` has it — not the
// next page's, for one that is gone (`realm_succeeded`).
fn style_flush_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if crate::dom::realm_succeeded(scope) {
        return;
    }
    let cid = realm_id(scope);
    let _ = styled(scope, cid);
}
// Realm `cid`'s document — the current realm's — styled as it stands: a frame's against its container's box as it is now
// (viewport.rs `take`), its engine handed what changed since it was last, and a style flush (`flush_style`), which is
// what starts the transitions a change since the last flush owes — the event loop woken for the frames one it started
// needs from now on (timers.rs `wake_for_rendering`).
pub(crate) fn styled(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), Terminated> {
    fed(scope, cid)?;
    crate::dom::flush_style(scope, cid)?;
    crate::timers::wake_for_rendering(scope, cid);
    Ok(())
}
// …and all of that but the flush: what a question of the engine's own that styles what it asks about needs.
pub(crate) fn fed(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), Terminated> {
    crate::viewport::take(scope, cid)?;
    brought_up(scope, cid)
}
// …realm `cid`'s, whichever realm's code reads it: the current one's here, another's by its own bindings, whose steps fetch
// its sheets and take its frame viewport (native-query-shadow.js `styleFlushOf`).
pub(crate) fn styled_realm(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), Terminated> {
    if crate::dom::current_realm(scope) == Some(cid) {
        return styled(scope, cid);
    }
    let Some(doc) = realm(scope, cid).realm_document(cid) else { return Ok(()) };
    let doc = crate::dom::node_value(scope, Some(doc));
    crate::dom::call_host_step(scope, "styleFlushOf", &[doc]).map(|_| ()).ok_or(Terminated)
}

// __dom.cascadeStale(what): the realm's cascade stale (`STALE`) and its rule set moved (`VERSION`) — either or both — where
// a binding changed what it is made of: a CSSOM edit (both: a shadow root's sheet as much as the document's), a face
// loaded, a parse ended (`stale_cascade`).
const STALE: u32 = 1;
const VERSION: u32 = 2;
fn cascade_stale_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let what = args.get(0).uint32_value(scope).unwrap_or(STALE);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    if what & STALE != 0 {
        arena.stale_cascade(cid, false);
    }
    if what & VERSION != 0 {
        arena.stale_cascade(cid, true);
    }
}
