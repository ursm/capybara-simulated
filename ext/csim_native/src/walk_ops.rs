// The layout of a realm's document: the pass the Rust walk builds from the style engine's values, made where a read of
// its geometry finds it due, the faces it asks for resolved on the way (font_resolve.rs).

use crate::content_visibility::Contents;
use crate::deep_stack::on_deep_stack;
use crate::dom::{dom, realm, realm_id, register, NodeId, RealmArena, GEN_CASCADE, GEN_DIRTY, GEN_SCROLL, GEN_SETTLE};
use crate::font_files::Terminated;
use crate::skipped_scrollers::Waiting;
use crate::walk::{self, Basis, Face, Outcome};
use crate::walk_reuse;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "ensureLayout", ensure_layout);
    register(scope, ns, "layoutStats", layout_stats);
    register(scope, ns, "verifyLayoutReuse", verify_layout_reuse);
    register(scope, ns, "forgetLayout", forget_layout);
    register(scope, ns, "noteScrolled", note_scrolled_op);
}

// What a pass reads: the settle generation (a mutation), the rule set's, and the layout dirty sequence — the marks a
// restyle made, which move neither of the two.
pub(crate) fn layout_state(realm: &crate::dom::RealmState) -> [u32; 3] {
    [GEN_SETTLE, GEN_CASCADE, GEN_DIRTY].map(|w| realm.generations.get(w))
}
// Whether the last layout is of the realm's document as it is.
pub(crate) fn laid_out(arena: &RealmArena) -> bool {
    arena.laid_out_at == Some(layout_state(arena))
}
// __dom.forgetLayout(): the next layout read lays the document out whatever the generations say — a viewport moved
// (the window's, or the frame's container), which moves none of them, or a pass recording what it lays out.
fn forget_layout(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    realm(scope, cid).laid_out_at = None;
}
// The generation realm `cid`'s geometry is valid for, its document styled as it stands: two reads of one value cannot see
// different boxes, so a repeated observer pass over unchanged geometry returns at once — the settle, rule set, scroll and
// layout dirty generations' sum, which moves whenever one does (each only counts up). Styled first, as a restyle moves the dirty sequence alone: a flip nobody read geometry after would
// otherwise sit undetected behind that early return. A scroll moves every rendered box without touching the others, so it
// has a generation of its own.
pub(crate) fn geometry_generation(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<u32, Terminated> {
    crate::sheet_feed::styled(scope, cid)?;
    let g = &realm(scope, cid).generations;
    Ok([GEN_SETTLE, GEN_CASCADE, GEN_SCROLL, GEN_DIRTY].iter().fold(0, |sum, &w| u32::wrapping_add(sum, g.get(w))))
}
// __dom.noteScrolled(): a scroll into view was asked for (`note_scrolled`), whether or not it moved anything: a pagination
// sentinel in view already gates on the intersection recheck it asks for.
fn note_scrolled_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    note_scrolled(scope, cid);
}
// Realm `cid`'s scroll generation moved, and the rendering update asked for that answers it, as in a browser: the
// intersection observations it owes, and those of the realms that observe through it (observations.rs `scrolled`) — and
// the loop woken for one that resumes a lazy image or frame the scroll brought near, a frame's among them.
pub(crate) fn note_scrolled(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let arena = realm(scope, cid);
    arena.generations.bump(GEN_SCROLL);
    if arena.lazy_pending(None) {
        crate::timers::wake(scope);
    }
    crate::observations::scrolled(scope, cid);
}

// What a layout is asked for with (`ensureLayout`): every box of the page, contents it skips among them; those node `nid` is in,
// for a measure of that, or of how far it scrolls; the pieces a painter draws; nothing the page skips; or those `nid` is in, for
// what is no measure of it.
enum LayOut {
    All = 0,
    Read = 1,
    ReadScroller = 2,
    Paint = 3,
    Shown = 4,
    Around = 5,
}
// __dom.ensureLayout(what, nid): the realm's document styled and laid out as it stands — what a read of its geometry is in
// a browser (`pass`), its text geometry with it (text_geometry.rs) — with `what` (`LayOut`) of what it skips.
fn ensure_layout(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let what = args.get(0).integer_value(scope).unwrap_or(LayOut::All as i64);
    let is = |of: LayOut| what == of as i64;
    let nid = crate::dom::nid_arg(scope, &args, 1);
    let _ = match nid {
        _ if is(LayOut::Paint) => record_paint(scope, cid),
        _ if is(LayOut::Shown) => lay_out_shown(scope, cid),
        Some(id) if is(LayOut::Read) => lay_out_for(scope, cid, id),
        Some(id) if is(LayOut::ReadScroller) => lay_out_scroller(scope, cid, id),
        Some(id) if is(LayOut::Around) => lay_out_around(scope, cid, id),
        _ => lay_out_realm(scope, cid),
    };
}
// …realm `cid`'s, whichever realm's code reads it: the current one's here, another's by its own bindings, whose steps
// fetch its sheets and settle its faces — but for the contents the page skips, of which it has those something asked for
// (content_visibility.rs): for what looks at what the page shows alone.
pub(crate) fn lay_out_shown(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), Terminated> {
    pass_in(scope, cid, false)
}
// …with all of them: for a read that may be of any box.
pub(crate) fn lay_out_realm(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), Terminated> {
    lay_out_with(scope, cid, Contents::All)
}
// …with those node `id` is in: for a read of where it is.
pub(crate) fn lay_out_around(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Result<(), Terminated> {
    lay_out_with(scope, cid, Contents::Around(&[id]))
}
pub(crate) fn lay_out_with(scope: &mut v8::PinScope<'_, '_>, cid: i32, contents: Contents<'_>) -> Result<(), Terminated> {
    // (…in one pass where one is due and the styles tell what to open for it)
    let arena = realm(scope, cid);
    if arena.content_visibility.may_skip() && !laid_out(arena) {
        crate::sheet_feed::styled_realm(scope, cid)?;
        realm(scope, cid).open_around(contents);
    }
    lay_out_shown(scope, cid)?;
    while realm(scope, cid).ask_for_contents(contents) {
        lay_out_shown(scope, cid)?;
    }
    Ok(())
}
// …for a script's or the driver's measure of node `id`, or a scroll of it (`measured`).
pub(crate) fn lay_out_for(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Result<(), Terminated> {
    lay_out_around(scope, cid, id)?;
    measured(scope, cid, id);
    Ok(())
}
// …or of how far it scrolls, which what it holds says where it scrolls to that.
pub(crate) fn lay_out_scroller(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> Result<(), Terminated> {
    lay_out_with(scope, cid, Contents::Scrollers(&[id]))?;
    measured(scope, cid, id);
    Ok(())
}
// Node `read` is measured, on the layout there is: what that lays out of the contents nobody sees that it is in.
pub(crate) fn measured(scope: &mut v8::PinScope<'_, '_>, cid: i32, read: NodeId) {
    settle_waiting(scope, cid, Some(read));
    realm(scope, cid).measure_skipped(read);
}
// …and the scrollers in such contents settled that waited for it: with `read`, or, asked of no node, those shown by now
// (skipped_scrollers.rs).
pub(crate) fn settle_waiting(scope: &mut v8::PinScope<'_, '_>, cid: i32, read: Option<NodeId>) {
    let arena = realm(scope, cid);
    if arena.waiting_scrollers.is_empty() {
        return;
    }
    let mut waiting = std::mem::take(&mut arena.waiting_scrollers);
    let ready = match read {
        Some(read) => waiting.read(arena, read),
        None => waiting.shown(arena),
    };
    arena.waiting_scrollers = waiting;
    if ready.is_empty() {
        return;
    }
    clamp_scrolls(scope, cid, &ready);
    for (scroller, to) in adjusted(scope, cid, |arena, prior| crate::scroll_anchoring::adjust_waiting(arena, prior, &ready)) {
        crate::scroll_boxes::layout_move(scope, cid, scroller, to);
    }
    for (container, to) in crate::scroll_snap::snap_waiting(realm(scope, cid), &ready) {
        crate::scroll_boxes::scroll_move(scope, cid, container, to.map(Some));
    }
}
// …and laid out again for what a painter draws of it (`Painted`).
pub(crate) fn record_paint(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), Terminated> {
    pass_in(scope, cid, true)
}
fn pass_in(scope: &mut v8::PinScope<'_, '_>, cid: i32, paints: bool) -> Result<(), Terminated> {
    if crate::dom::current_realm(scope) == Some(cid) {
        return pass(scope, cid, paints);
    }
    let Some(doc) = realm(scope, cid).realm_document(cid) else { return Ok(()) };
    let doc = crate::dom::node_value(scope, Some(doc));
    let what = v8::Integer::new(scope, if paints { LayOut::Paint } else { LayOut::Shown } as i32).into();
    crate::dom::call_host_step(scope, "ensureLayoutOf", &[doc, what]).map(|_| ()).ok_or(Terminated)
}
// Realm `cid`'s document — where it has a document element — styled as it stands (`styled`) and laid out where what a pass
// reads moved since the last (`laid_out`): by the Rust walk from its root element, its boxes kept in the arena for the
// geometry (geometry.rs `store_layout`). What the walk lays nothing out for — the root of an XML document that is neither
// an HTML element nor an `<svg>`, or a page it declined, counted by reason (`LayoutCounts`) — has the root's box
// alone. Every pass records where its text landed (text_geometry.rs), which a query of the text reads off: one of its
// own was one pass in sixteen of an Avo run's, each laid out nearly whole, as the measures a pass kept without the
// text pieces held none. Or laid out whether anything moved or not, recording what a painter draws as well (`paints`), which
// no other pass does. (Styled first all the same: its container queries' settling lays it out too, for no painter.)
fn pass(scope: &mut v8::PinScope<'_, '_>, cid: i32, paints: bool) -> Result<(), Terminated> {
    let laid = settle_layout(scope, cid, paints);
    // (…once, whatever passes it took: what one of them made of a box on its way elsewhere is no layout a scroller saw)
    let rested = realm(scope, cid).scroll_rests.take();
    laid?;
    if let Some(rested) = rested {
        settle_scrolls(scope, cid, &rested);
    }
    let arena = realm(scope, cid);
    arena.scrolls_settled = arena.stirs.seen();
    arena.turned = Default::default();
    arena.keep_measured();
    crate::scroll_into_view::reveal_selected(scope, cid);
    crate::scroll_into_view::reveal_carets(scope, cid);
    Ok(())
}
// The scrollers of realm `cid` in the layout it settled on: each offset clamped to its range, moved by as much as the
// layout moved the scroller's anchor (scroll_anchoring.rs), and each snap container where it rests now, `rested` being where
// it did before — but those nobody sees, which wait (skipped_scrollers.rs).
fn settle_scrolls(scope: &mut v8::PinScope<'_, '_>, cid: i32, rested: &[crate::scroll_snap::Rest]) {
    let arena = realm(scope, cid);
    let waiting = Waiting::of(arena);
    let waited = std::mem::replace(&mut arena.waiting_scrollers, waiting);
    let seen: Vec<_> = arena.scrolled_nodes.iter().copied().filter(|&id| !arena.waiting_scrollers.holds(id)).collect();
    clamp_scrolls(scope, cid, &seen);
    for (scroller, to) in adjusted(scope, cid, crate::scroll_anchoring::adjust) {
        crate::scroll_boxes::layout_move(scope, cid, scroller, to);
    }
    if realm(scope, cid).scroll_snaps.any() {
        for (container, to) in crate::scroll_snap::resnap(realm(scope, cid), rested, &waited) {
            crate::scroll_boxes::scroll_move(scope, cid, container, to.map(Some));
        }
    }
}
// The moves `adjust` has of realm `cid`'s scrollers, by the layout's boxes and its runs.
fn adjusted(scope: &mut v8::PinScope<'_, '_>, cid: i32, adjust: impl FnOnce(&mut RealmArena, Option<&walk::Prior>) -> Vec<(NodeId, [f64; 2])>) -> Vec<(NodeId, [f64; 2])> {
    let d = dom(scope);
    let prior = d.walk_reuse.get(&cid).and_then(|r| r.last());
    d.arena.enter_known(cid).map_or_else(Vec::new, |arena| adjust(arena, prior))
}
// …in a rendering update: laid out where something since the last layout may move one (scroll_stirs.rs); where boxes were turned
// alone, each clamped to the range it has with them so.
pub(crate) fn update_scrolls(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), Terminated> {
    crate::sheet_feed::styled(scope, cid)?;
    let generation = crate::font_resolve::generation(scope, cid);
    let stands = dom(scope).walk_reuse.get(&cid).is_some_and(|reuse| reuse.stands(generation, 0));
    let arena = realm(scope, cid);
    let turned = !arena.turned.moved.borrow().is_empty();
    if !stands || arena.laid_out_at.is_none() || arena.stirs.since(arena.scrolls_settled) || turned && (arena.snap_styled.get() || crate::scroll_stirs::turned_out(arena)) {
        return lay_out_shown(scope, cid);
    }
    // (…what suppresses the adjustment of this update, which has none to make)
    arena.scroll_anchors.forget_triggers();
    let scrollers = if turned { crate::scroll_stirs::scrollers_turned(arena) } else { Vec::new() };
    clamp_scrolls(scope, cid, &scrollers);
    Ok(())
}
fn clamp_scrolls(scope: &mut v8::PinScope<'_, '_>, cid: i32, scrollers: &[NodeId]) {
    for (scroller, to) in crate::geometry::clamped_scrolls(realm(scope, cid), scrollers) {
        crate::scroll_boxes::layout_move(scope, cid, scroller, to);
    }
}
fn settle_layout(scope: &mut v8::PinScope<'_, '_>, cid: i32, paints: bool) -> Result<(), Terminated> {
    while !settles(scope, cid, paints)? {}
    // (…an SVG animation's sum of two units put right by it)
    let arena = realm(scope, cid);
    if arena.smil.look(arena) {
        while !settles(scope, cid, paints)? {}
    }
    Ok(())
}
// …one pass of it, where it takes one: whether what it left stands.
fn settles(scope: &mut v8::PinScope<'_, '_>, cid: i32, paints: bool) -> Result<bool, Terminated> {
    let root = |scope: &mut v8::PinScope<'_, '_>| {
        let arena = realm(scope, cid);
        arena.realm_document(cid).and_then(|doc| arena.first_element_child(doc))
    };
    if root(scope).is_none() {
        return Ok(true);
    }
    crate::sheet_feed::styled(scope, cid)?;
    // (…and what the streaming parser inserted since the last pass marked; a `dir=auto` scope a mutation turned around is
    // the style engine's restyle, its `direction` changed)
    crate::mutation_observers::mark_parsed(scope, cid);
    let Some(root) = root(scope) else { return Ok(true) };
    let arena = realm(scope, cid);
    // (…a box placed by an anchor going elsewhere with nothing else to lay out: what is in the top layer, a rendering update;
    // and laid out again for skipped contents asked for, though nothing moved)
    let asked_for = arena.content_visibility.take_asked_for();
    if !paints && !asked_for && laid_out(arena) {
        if !crate::anchors::settle_laid(scope, cid) {
            return Ok(true);
        }
        crate::sheet_feed::styled(scope, cid)?;
    }
    let arena = realm(scope, cid);
    // (…nor where what moved is nothing a walk reads: a class no rule names, an attribute of the page's own)
    let held = arena.laid_out_at.is_some() && arena.layout_root == Some(root);
    let stamp = stamp_of(arena, root);
    let moved = !laid_out(arena);
    arena.laid_out_at = Some(layout_state(arena));
    if !paints && held && !arena.verify_layout_reuse {
        let generation = crate::font_resolve::generation(scope, cid);
        if dom(scope).walk_reuse.get(&cid).is_some_and(|reuse| reuse.stands(generation, stamp)) {
            return Ok(!crate::anchors::settle_laid(scope, cid));
        }
    }
    let arena = realm(scope, cid);
    arena.layout_counts.passes += 1;
    arena.anchors.laid_out(moved);
    // (…a root of `display: none` has no box, and nothing below it one, nor has anything in a frame that is not rendered: no
    // page the walk declines, but an empty one)
    let unboxed = crate::style::primary_style(arena, root).is_some_and(|s| s.get_box().clone_display().is_none());
    if unboxed && arena.get(root).is_some_and(|n| n.scroll != [0.0; 2]) {
        // (…and a page without one is scrolled over nothing: back to its start, which it is told of and stays at once the root
        // has a box again: Chrome 159; Firefox 162 has it at 0 meanwhile, untold, and then where it was)
        crate::scroll_boxes::layout_move(scope, cid, root, [0.0; 2]);
    }
    let arena = realm(scope, cid);
    if unboxed || arena.window_viewport.unrendered() {
        crate::geometry::lay_out_nothing(scope, cid, root);
        return Ok(true);
    }
    if arena.get(root).is_some_and(|n| n.is_html() || crate::svg_geometry::is_viewport(n)) {
        let declined = walk_pass(scope, cid, root, paints)?;
        let counts = &mut realm(scope, cid).layout_counts;
        match declined {
            None => {
                counts.walked += 1;
                // (…laid out again where a style the walk itself computed, a control's placeholder's, asked a container
                // nothing had laid out to answer it)
                // (…or a box placed by an anchor goes elsewhere, now that both have a box: anchors.rs)
                let again = crate::container_queries::settle_read(scope, cid) || crate::anchors::settle_laid(scope, cid);
                return Ok(!again);
            }
            Some(why) => *counts.declined.entry(why).or_default() += 1,
        }
    }
    crate::geometry::lay_out_root_alone(scope, cid, root);
    Ok(true)
}
// When anything in `root`'s flat subtree last changed in a way a walk reads (`NodeData::stamp`).
fn stamp_of(arena: &RealmArena, root: NodeId) -> u64 {
    arena.get(root).map_or(u64::MAX, |n| n.stamp.get())
}
// The whole pass the Rust walk builds from the arena and the style engine — its records, runs and tables — laid out
// against the realm's viewport (viewport.rs, the root placed natively): why it declined, or None for one built. The faces
// it needs are told on the way (`build_pass`), the document styled with them before it is built again: a fourth time is
// one too many — counted again from the pass laid out once more for the `unicode-range` faces its text asked for, where
// one's file was there at once (font_resolve.rs `faces_wanted`), which is done once. A measure put back that laid out
// differently, under the reuse check (`verifyLayoutReuse`), is thrown: a decline would hide it.
fn walk_pass(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, paints: bool) -> Result<Option<String>, Terminated> {
    let [w, h] = crate::viewport::of(scope, cid);
    let check = realm(scope, cid).verify_layout_reuse;
    let (mut wanted, mut told) = (false, 0);
    loop {
        match build_pass(scope, cid, root, Basis { w, h }, paints, check)? {
            Pass::Built if !wanted && crate::font_resolve::faces_wanted(scope, cid) => (wanted, told) = (true, 0),
            Pass::Built => return Ok(None),
            Pass::Told => {
                if told == FACE_ROUNDS {
                    return Ok(Some("faces unresolved".to_owned()));
                }
                told += 1;
                // (…a face a font metric was computed without restyles the realm: `walk_face`)
                crate::sheet_feed::styled(scope, cid)?;
            }
            Pass::Declined(why) => return Ok(Some(why)),
            Pass::Mismatch(why) => {
                let words = v8::String::new(scope, &format!("reuse mismatch: {why}")).ok_or(Terminated)?;
                let error = v8::Exception::error(scope, words);
                scope.throw_exception(error);
                return Err(Terminated);
            }
            Pass::Gone => return Ok(Some("no realm".to_owned())),
        }
    }
}
const FACE_ROUNDS: u32 = 3;
// …and how often it is laid out again with the SVG images its floats' shapes are drawn (float_shapes.rs), each of which may leave a
// float of another size for the next.
const SHAPE_ROUNDS: u32 = 4;

// The layouts of a realm's document since its page began: how many passes, how many of them the Rust walk built, and its
// declines by reason.
#[derive(Default)]
pub(crate) struct LayoutCounts {
    pub(crate) passes: u32,
    walked: u32,
    declined: std::collections::BTreeMap<String, u32>,
}
// __dom.layoutStats() -> `{passes, rust, rustFellBack}`: the realm's `LayoutCounts` — the host's to read after each spec
// session (spec/support/session_teardown.rb), and the perf gate's count of the passes (spec/support/perf_gate.rb).
fn layout_stats(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let counted = &realm(scope, cid).layout_counts;
    let (passes, walked) = (counted.passes, counted.walked);
    let mut declined: Vec<_> = counted.declined.iter().map(|(why, &n)| (why.clone(), n)).collect();
    // (…and what no page may ask: a scroll, in the measure of a scrollable overflow)
    let misasked = crate::geometry::scrolls_misasked(realm(scope, cid));
    if misasked > 0 {
        declined.push(("a scroll read in measuring a scrollable overflow".to_owned(), misasked));
    }
    let counts = |scope: &mut v8::PinScope<'_, '_>, object: v8::Local<'_, v8::Object>, entries: &[(&str, u32)]| {
        for &(name, n) in entries {
            let Some(key) = v8::String::new(scope, name) else { continue };
            let n = v8::Integer::new_from_unsigned(scope, n).into();
            object.set(scope, key.into(), n);
        }
    };
    let stats = v8::Object::new(scope);
    counts(scope, stats, &[("passes", passes), ("rust", walked)]);
    let reasons = v8::Object::new(scope);
    counts(scope, reasons, &declined.iter().map(|(why, n)| (why.as_str(), *n)).collect::<Vec<_>>());
    if let Some(key) = v8::String::new(scope, "rustFellBack") {
        stats.set(scope, key.into(), reasons.into());
    }
    rv.set(stats.into());
}
// __dom.verifyLayoutReuse(on): the reuse check (`CSIM_NL_REUSE_VERIFY`) — every pass walked and laid out again with no
// reuse, every record built and no block put back, and what that answered held against the reusing pass's, box by box and
// fragment by fragment. It checks what a kept block does end to end, its placing included; a difference in an input that
// moves no box is not one it can see, and needs none. The kept MEASURES are checked besides, against laying the subtree
// out again on the spot, which sees what a measure writes that no box shows (a record, a count).
fn verify_layout_reuse(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    realm(scope, cid).verify_layout_reuse = args.get(0).is_true();
}
// What a build came to: built and kept, the faces it needed told for it to be built again, its decline, what reusing the
// last pass got wrong — or nothing, the realm gone.
enum Pass {
    Built,
    Told,
    Declined(String),
    Mismatch(String),
    Gone,
}
fn build_pass(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, basis: Basis, paints: bool, check: bool) -> Result<Pass, Terminated> {
    let generation = crate::font_resolve::generation(scope, cid);
    let d = dom(scope);
    let Some(arena) = d.arena.enter_known(cid) else { return Ok(Pass::Gone) };
    // (…a pass that paints keeps the pieces it placed, or none where it lays nothing out)
    if paints {
        arena.painted.replace(None);
    }
    // (…each scroller's anchor and what it is snapped to held on the boxes of the last settled layout: `settle_scrolls`)
    if arena.scroll_rests.is_none() {
        arena.scroll_rests = Some(crate::scroll_snap::rests(arena));
        crate::scroll_anchoring::hold(arena, d.walk_reuse.get(&cid).and_then(|r| r.last()));
    }
    arena.renew_opened();
    // (…and its style engine, for a style the traversal leaves to whoever asks: a `::placeholder`'s)
    let engine = d.styles.get(&cid);
    // (…the frame of the initial containing block the root is laid out in, the principal writing mode's, and whether its
    // inline axis runs from that frame's right: `walk::principal_wm`, `walk::principal_rtl`)
    let (icb_wm, root_rtl) = (walk::principal_wm(arena, root), walk::principal_rtl(arena, root));
    // (…splicing back from the last kept pass what did not change since it: `Walk::splice`; under the check, the pass is
    // walked whole as well, and the two held against each other)
    let reuse = d.walk_reuse.entry(cid).or_default();
    // (…and, under the check, whether the last pass would have been left standing: `pass`)
    let stands = check && arena.layout_root == Some(root) && arena.viewport == [basis.w, basis.h] && reuse.stands(generation, stamp_of(arena, root));
    let (maths, prior) = reuse.for_walk(generation);
    let (built, whole) = loop {
        arena.faces.with(|faces| faces.at_generation(generation));
        let built = on_deep_stack(|| walk::build(arena, engine, root, basis, &arena.faces, maths, prior));
        let whole = (check && prior.is_some()).then(|| on_deep_stack(|| walk::build(arena, engine, root, basis, &arena.faces, maths, None)));
        // (…the generated boxes it met that render with no slot to name them by: made, and the pass walked again)
        let Outcome::NeedsBoxes(boxes) = &built else { break (built, whole) };
        for &(el, which, images) in boxes {
            let at = arena.link_generated(el, which);
            arena.link_images(at, images);
        }
    };
    // (…a whole walk that could not build what the spliced one built — it asked for a face, a box, or declined — is a
    // difference as much as a record that differs: the spliced one got past what the whole walk met)
    let mismatch = match (&built, &whole) {
        (Outcome::Built(spliced), Some(Outcome::Built(whole))) => walk_reuse::reuse_mismatch(spliced, whole, "spliced")
            .or_else(|| walk_reuse::reuse_mismatch(prior.filter(|_| stands)?, whole, "left standing")),
        (Outcome::Built(_), Some(_)) => Some("the whole walk built no pass".to_owned()),
        _ => None,
    };
    if let Some(why) = mismatch {
        return Ok(Pass::Mismatch(why));
    }
    // (…the faces the walk named told (font_resolve.rs `teach`): to be walked again with them — or, where it went on with
    // a guess of each (`Faces::guessed`), to stand where every one was told as it was guessed and nothing it was walked
    // from moved as they were told)
    if matches!(built, Outcome::NeedsFaces) || arena.faces.with(|faces| faces.guessed()) {
        let named = arena.faces.with(|faces| faces.missing.clone());
        let walked_from = layout_state(arena);
        crate::font_resolve::teach(scope, cid, &named, true)?;
        if dom(scope).arena.enter_known(cid).is_none() {
            return Ok(Pass::Gone);
        }
        let told_at = crate::font_resolve::generation(scope, cid);
        let arena = realm(scope, cid);
        let stands = !matches!(built, Outcome::NeedsFaces)
            && told_at == generation
            && layout_state(arena) == walked_from
            && arena.faces.with(|faces| faces.told_as_guessed());
        if !stands {
            return Ok(Pass::Told);
        }
    }
    let built = match built {
        Outcome::Built(built) => built,
        Outcome::Declined(why) => return Ok(Pass::Declined(why.to_owned())),
        Outcome::NeedsBoxes(_) => unreachable!("the loop above made every generated box the walk asked for"),
        Outcome::NeedsFaces => unreachable!("a walk that needs faces is told them and walked again"),
    };
    let walk::Built { mut inputs, runs, run_texts, inlines, grids, inline_nids, extents, spliced, walked, paint, counted } = built;
    // The layout of every subtree built as the last pass built it is the measure cache's to put back (`walk_reuse`), its
    // text pieces with it (`layout::Measured::texts`).
    let reuse = dom(scope).walk_reuse.entry(cid).or_default();
    let streams = walk_reuse::Streams { inputs: &inputs, runs: &runs, run_texts: &run_texts, grids: &grids, inlines: &inlines, extents: &extents, spliced: &spliced };
    let walk_reuse::Pass { roots, ends, ids } = reuse.chunks(&streams);
    let built_inputs = inputs.clone();
    let mut measure = std::mem::take(&mut reuse.measure);
    let maths = std::mem::take(&mut reuse.maths);
    let cache = Some((&mut measure, roots, check));
    let mut out = on_deep_stack(|| crate::layout::layout_block_in_place(&mut inputs, &runs, &run_texts, &grids, &inlines, &maths.values, f64::NAN, f64::NAN, basis.w, basis.h, icb_wm, root_rtl, cache, true));
    // (…again where a float has the shape of an SVG image, which is drawn as large as the float is laid out: with no measure kept,
    // which was made without it)
    for _ in 0..SHAPE_ROUNDS {
        if !crate::float_shapes::draw_wanted(scope) {
            break;
        }
        measure = Default::default();
        inputs.clone_from(&built_inputs);
        out = on_deep_stack(|| crate::layout::layout_block_in_place(&mut inputs, &runs, &run_texts, &grids, &inlines, &maths.values, f64::NAN, f64::NAN, basis.w, basis.h, icb_wm, root_rtl, None, true));
    }
    let tall = match &out {
        crate::layout::Outcome::LaidOut(laid) => tall_glyphs(&laid.texts, &paint, &inputs),
        _ => Vec::new(),
    };
    // (…and, under the check, the pass laid out again with nothing kept, from one pass to the next or within one)
    let afresh = check.then(|| {
        let inputs = &built_inputs;
        on_deep_stack(|| crate::layout::layout_block(inputs, &runs, &run_texts, &grids, &inlines, &maths.values, f64::NAN, f64::NAN, basis.w, basis.h, icb_wm, root_rtl))
    });
    let mismatch = measure.mismatch.take().or_else(|| out.differs_from(&afresh?));
    let traits: Vec<walk::Traits> = extents.iter().map(|e| e.traits).collect();
    let reuse = dom(scope).walk_reuse.entry(cid).or_default();
    reuse.measure = measure;
    reuse.maths = maths;
    let kept = walk_reuse::KeptPass {
        inputs: built_inputs,
        runs,
        run_texts,
        grids,
        inlines,
        extents,
        inline_nids: inline_nids.clone(),
        walked,
        paint,
        counted,
    };
    reuse.keep(kept, ends, ids);
    if let Some(why) = mismatch {
        return Ok(Pass::Mismatch(why));
    }
    let crate::layout::Outcome::LaidOut(mut laid) = out else { return Ok(Pass::Declined("native declined".to_owned())) };
    mark_traits(&mut laid, &traits);
    if let Some(arena) = dom(scope).arena.enter_known(cid) {
        let mut snaps = arena.scroll_snaps.renewed();
        for b in laid.boxes.iter().filter(|b| b.traits & crate::layout::TRAIT_SNAPS != 0) {
            let Some(id) = NodeId::from_i64(b.nid as i64) else { continue };
            if let Some(style) = crate::geometry::box_style(arena, id) {
                snaps.note(id, &style, id == root || b.clip & crate::layout::CLIP_SCROLLS != 0);
            }
        }
        // (…an inline box an area as any other, asked of only where something snaps)
        if snaps.any() {
            for id in inline_nids.iter().filter_map(|&nid| NodeId::from_i64(nid as i64)) {
                if let Some(style) = crate::geometry::box_style(arena, id) {
                    snaps.note(id, &style, false);
                }
            }
        }
        arena.scroll_snaps = snaps;
        store(arena, root, basis, &mut laid, &inputs, &inline_nids, &tall, walked);
    }
    // (…answered `true` — the boxes are the arena's now — a pass that paints keeping its text pieces for the painter)
    if paints {
        let painted = crate::text_geometry::with_text(scope, cid, |arena, g| crate::paint::Painted::of(arena, g, &laid, &inputs, &inline_nids));
        if let Some(arena) = dom(scope).arena.enter_known(cid) {
            arena.painted.replace(painted);
        }
    }
    Ok(Pass::Built)
}

// What the walk read of each box's style, put on it for the geometry.
fn mark_traits(laid: &mut crate::layout::Laid, traits: &[walk::Traits]) {
    for (b, traits) in laid.boxes.iter_mut().zip(traits) {
        (b.position, b.traits) = (traits.position, traits.flags);
    }
}
// The boxes of a pass made the arena's, and where its text is, with the runs the walk kept (text_geometry.rs).
#[allow(clippy::too_many_arguments)]
fn store(arena: &mut RealmArena, root: NodeId, basis: Basis, laid: &mut crate::layout::Laid, inputs: &[crate::layout::Input], inline_nids: &[f64], tall: &[(usize, [f64; 4])], walked: u64) {
    arena.begin_layout(root, [basis.w, basis.h]);
    let left_out = laid.boxes.iter().filter(|b| b.traits & crate::layout::TRAIT_LEFT_OUT != 0);
    arena.content_visibility.keep_left_out(left_out.filter_map(|b| NodeId::from_i64(b.nid as i64)));
    crate::geometry::store_layout(arena, laid, inputs, inline_nids, tall);
    *arena.text_geometry.borrow_mut() = Some(crate::text_geometry::TextGeometry::new(arena.layout_pass, walked, std::mem::take(&mut laid.texts), std::mem::take(&mut laid.whites)));
}

// A document no realm holds — an SVG image's (svg_image.rs) — laid out from its root `root` in a viewport `w` × `h`, its styles
// flushed: what a painter draws of its text; None where it has no box, or the walk declined it. Or the faces it is to be told
// first, its styles then flushed again. (…with no box placed by an anchor in it settled, which are a page's.)
pub(crate) fn lay_out_apart(arena: &mut RealmArena, engine: &crate::style::StyleEngine, root: NodeId, [w, h]: [f64; 2]) -> Result<Option<crate::paint::Painted>, Vec<walk::FaceKey>> {
    if crate::style::primary_style(arena, root).is_none_or(|s| s.get_box().clone_display().is_none()) {
        return Ok(None);
    }
    let basis = Basis { w, h };
    let (icb_wm, root_rtl) = (walk::principal_wm(arena, root), walk::principal_rtl(arena, root));
    let mut reuse = walk_reuse::WalkReuse::default();
    let built = loop {
        match on_deep_stack(|| walk::build(arena, Some(engine), root, basis, &arena.faces, reuse.for_walk(0).0, None)) {
            Outcome::NeedsBoxes(boxes) => {
                for (el, which, images) in boxes {
                    let at = arena.link_generated(el, which);
                    arena.link_images(at, images);
                }
            }
            Outcome::Built(built) if !arena.faces.with(|faces| faces.guessed()) => break built,
            Outcome::Built(_) | Outcome::NeedsFaces => return Err(arena.faces.with(|faces| faces.missing.clone())),
            Outcome::Declined(_) => return Ok(None),
        }
    };
    let walk::Built { mut inputs, runs, run_texts, inlines, grids, inline_nids, extents, spliced, walked, paint, counted } = built;
    let streams = walk_reuse::Streams { inputs: &inputs, runs: &runs, run_texts: &run_texts, grids: &grids, inlines: &inlines, extents: &extents, spliced: &spliced };
    let walk_reuse::Pass { ends, ids, .. } = reuse.chunks(&streams);
    let built_inputs = inputs.clone();
    let out = on_deep_stack(|| crate::layout::layout_block_in_place(&mut inputs, &runs, &run_texts, &grids, &inlines, &reuse.maths.values, f64::NAN, f64::NAN, w, h, icb_wm, root_rtl, None, true));
    crate::float_shapes::forget_wanted();
    let crate::layout::Outcome::LaidOut(mut laid) = out else { return Ok(None) };
    let tall = tall_glyphs(&laid.texts, &paint, &inputs);
    let traits: Vec<walk::Traits> = extents.iter().map(|e| e.traits).collect();
    mark_traits(&mut laid, &traits);
    store(arena, root, basis, &mut laid, &inputs, &inline_nids, &tall, walked);
    reuse.keep(walk_reuse::KeptPass { inputs: built_inputs, runs, run_texts, grids, inlines, extents, inline_nids, walked, paint, counted }, ends, ids);
    let painted = || arena.with_text(reuse.last(), |g| crate::paint::Painted::of(arena, g, &laid, &inputs, reuse.last().map_or(&[], |last| &last.inline_nids)));
    Ok(crate::svg_geometry::with_instance_styles(engine, painted))
}

// A face as the layout measures with it: by the metrics its file has (`FontMetrics::face`) or the `@font-face` overrides of
// them — none where it has no handle.
pub(crate) fn measuring_face((handle, overrides): crate::font_resolve::Resolved) -> Option<Face> {
    let (v, space, xh) = crate::font::with_font(handle, |fm| fm.face(overrides)).flatten()?;
    let varies = crate::font::with_font(handle, crate::font::FontMetrics::varies).unwrap_or(false);
    (handle >= 0).then(|| Face { handle, asc: v.asc, desc: v.desc, gap: v.gap, space, xh: if xh > 0.0 { xh } else { 0.5 }, varies })
}
// A face learnt for a family and a styling.
pub(crate) fn learn_face(scope: &mut v8::PinScope<'_, '_>, cid: i32, family: String, styling: crate::font_faces::Styling, resolved: crate::font_resolve::Resolved) {
    let face = measuring_face(resolved);
    // (…a face the style engine computed a font metric without: its styles are computed again, `ex` and `ch` from it)
    let d = dom(scope);
    let Some(arena) = d.arena.enter_known(cid) else { return };
    let told = arena.faces.with(|faces| faces.learn((family, styling), face));
    if told.root_line {
        if let Some(engine) = d.styles.get(&cid) {
            engine.root_line_told(arena);
        }
    }
    if told.restyle {
        if let Some(engine) = d.styles.get_mut(&cid) {
            engine.faces_told();
        }
        // (…and nothing a walk built before is spliced back: its font metrics were a stand-in's)
        if let Some(reuse) = d.walk_reuse.get_mut(&cid) {
            reuse.forget();
        }
    }
}

// The text pieces whose glyphs — their font's content box, on their baseline — reach past their line's edges, where its
// line-height is less than it: each its record, a control's own lines aside, and that box in the document.
fn tall_glyphs(rows: &[crate::layout::TextRow], paint: &[walk::PaintMark], inputs: &[crate::layout::Input]) -> Vec<(usize, [f64; 4])> {
    let mut at = 0; // (…the mark of the last row's run, or the next one's: the rows are in all but the runs' order)
    let past = rows.iter().filter_map(|r| {
        let run = r[0] as usize;
        let is = |k: usize| paint.get(k).is_some_and(|m| m.run == run);
        at = if is(at) { at } else if is(at + 1) { at + 1 } else { paint.binary_search_by_key(&run, |m| m.run).ok()? };
        let mark = &paint[at];
        let [top, height] = mark.band_of(r);
        (top < r[4] || top + height > r[4] + r[9]).then(|| (r[0] as i32, crate::layout::text_row_rect(r, [r[3], top, r[6], height])))
    });
    let mut past = past.collect::<Vec<_>>();
    past.sort_unstable_by_key(|p| p.0);
    let mut out = Vec::with_capacity(past.len());
    for (at, n) in inputs.iter().enumerate().filter(|(_, n)| !past.is_empty() && n.run_start >= 0 && n.run_count > 0 && !n.form_control) {
        let from = past.partition_point(|p| p.0 < n.run_start);
        out.extend(past[from..].iter().take_while(|p| p.0 < n.run_start + n.run_count).map(|&(_, rect)| (at, rect)));
    }
    out
}
