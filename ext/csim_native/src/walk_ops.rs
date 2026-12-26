// The layout of a realm's document: the pass the Rust walk builds from the style engine's values, made where a read of
// its geometry finds it due, the faces it asks for resolved on the way (font_resolve.rs).

use crate::deep_stack::on_deep_stack;
use crate::dom::{dom, realm, realm_id, register, NodeId, RealmArena, GEN_CASCADE, GEN_DIRTY, GEN_SCROLL, GEN_SETTLE};
use crate::font_files::Terminated;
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
// the loop woken for one that resumes a lazy image the scroll brought near, a frame's among them.
pub(crate) fn note_scrolled(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    let arena = realm(scope, cid);
    arena.generations.bump(GEN_SCROLL);
    if arena.lazy_pending(None) {
        crate::timers::wake(scope);
    }
    crate::observations::scrolled(scope, cid);
}

// __dom.ensureLayout(records): the realm's document styled and laid out as it stands — what a read of its geometry is in
// a browser (`lay_out`), its text geometry with it (text_geometry.rs) — and, `records` `RECORD_PAINT`, the pieces a
// painter draws, the document laid out again for them.
fn ensure_layout(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let paints = args.get(0).integer_value(scope) == Some(RECORD_PAINT);
    let _ = pass(scope, cid, paints);
}
// …realm `cid`'s, whichever realm's code reads it: the current one's here, another's by its own bindings, whose steps
// fetch its sheets and settle its faces.
pub(crate) fn lay_out_realm(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), Terminated> {
    pass_in(scope, cid, false)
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
    let records = v8::Number::new(scope, if paints { RECORD_PAINT as f64 } else { 0.0 }).into();
    crate::dom::call_host_step(scope, "ensureLayoutOf", &[doc, records]).map(|_| ()).ok_or(Terminated)
}
// Realm `cid`'s document — where it has a document element — styled as it stands (`styled`) and laid out where what a pass
// reads moved since the last (`laid_out`): by the Rust walk from its root element, its boxes kept in the arena for the
// geometry (geometry.rs `store_layout`). What the walk lays nothing out for — the root of an XML document that is neither
// an HTML element nor an `<svg>`, or a page it declined, counted by reason (`LayoutCounts`) — has the root's box
// alone. Every pass records where its text landed (text_geometry.rs), which a query of the text reads off: one of its
// own was one pass in sixteen of an Avo run's, each laid out nearly whole, as the measures a pass kept without the
// text pieces held none.
pub(crate) fn lay_out(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), Terminated> {
    pass(scope, cid, false)
}
// …or laid out whether anything moved or not, recording what a painter draws as well (`paints`), which no other pass
// does. (Styled first all the same: its container queries' settling lays it out too, for no painter.)
fn pass(scope: &mut v8::PinScope<'_, '_>, cid: i32, paints: bool) -> Result<(), Terminated> {
    let laid = settle_layout(scope, cid, paints);
    // (…once, whatever passes it took: what one of them made of a box on its way elsewhere is no layout a scroller saw)
    let rested = realm(scope, cid).scroll_rests.take();
    laid?;
    if let Some(rested) = rested {
        settle_scrolls(scope, cid, &rested);
    }
    crate::scroll_into_view::reveal_selected(scope, cid);
    crate::scroll_into_view::reveal_carets(scope, cid);
    Ok(())
}
// The scrollers of realm `cid` in the layout it settled on: each offset clamped to its range, moved by as much as the
// layout moved the scroller's anchor (scroll_anchoring.rs), and each snap container where it rests now, `rested` being where
// it did before.
fn settle_scrolls(scope: &mut v8::PinScope<'_, '_>, cid: i32, rested: &[crate::scroll_snap::Rest]) {
    let arena = realm(scope, cid);
    crate::geometry::reclamp_scrolls(arena);
    for (scroller, to) in crate::scroll_anchoring::adjust(arena) {
        crate::scroll_boxes::anchoring_move(scope, cid, scroller, to);
    }
    if realm(scope, cid).scroll_snaps.any() {
        for (container, to) in crate::scroll_snap::resnap(realm(scope, cid), rested) {
            crate::scroll_boxes::scroll_move(scope, cid, container, to.map(Some));
        }
    }
}
fn settle_layout(scope: &mut v8::PinScope<'_, '_>, cid: i32, paints: bool) -> Result<(), Terminated> {
    while !settles(scope, cid, paints)? {}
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
    // (…a box placed by an anchor going elsewhere with nothing else to lay out: what is in the top layer, a rendering update)
    if !paints && laid_out(arena) {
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
        // (…and a page without one is scrolled over nothing, and starts over: Chrome and Firefox)
        arena.rewind_scroll(root);
    }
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

// The layouts of a realm's document since its page began: how many passes, how many of them the Rust walk built, and its
// declines by reason.
#[derive(Default)]
pub(crate) struct LayoutCounts {
    passes: u32,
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
const RECORD_PAINT: i64 = 2;
fn build_pass(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, basis: Basis, paints: bool, check: bool) -> Result<Pass, Terminated> {
    let generation = crate::font_resolve::generation(scope, cid);
    let d = dom(scope);
    let Some(arena) = d.arena.enter_known(cid) else { return Ok(Pass::Gone) };
    // (…a pass that paints keeps the pieces it placed, or none where it lays nothing out)
    if paints {
        arena.painted.replace(None);
    }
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
        for &(el, which) in boxes {
            arena.link_generated(el, which);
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
    let out = on_deep_stack(|| crate::layout::layout_block_in_place(&mut inputs, &runs, &run_texts, &grids, &inlines, &maths.values, f64::NAN, f64::NAN, basis.w, basis.h, icb_wm, root_rtl, cache, true));
    // (…and a pass that paints answers each text piece as the painter draws it — beside the rows that index the runs, which
    // only this side has: its row, its text and its pen steps, the baseline's run shift taken back off and a hyphen's owner
    // the character's before it)
    let painted = match &out {
        crate::layout::Outcome::LaidOut(laid) if paints => Some(crate::paint::Painted { first_lines: first_lines(&laid.first_lines, &inputs), ..paint_rows(&laid.texts, &paint, &runs, &run_texts) }),
        _ => None,
    };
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
    // (…and what the walk read of each box's style for the geometry)
    for (b, traits) in laid.boxes.iter_mut().zip(traits) {
        (b.position, b.traits) = (traits.position, traits.flags);
    }
    if let Some(arena) = dom(scope).arena.enter_known(cid) {
        // (…each scroller's anchor and what it is snapped to held on the boxes of the last settled layout: `settle_scrolls`)
        if arena.scroll_rests.is_none() {
            arena.scroll_rests = Some(crate::scroll_snap::rests(arena));
            crate::scroll_anchoring::hold(arena);
        }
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
        arena.begin_layout(root, [basis.w, basis.h]);
        crate::geometry::store_layout(arena, &laid, &inputs, &inline_nids, &tall);
        // (…and where its text is, with the runs the walk kept: text_geometry.rs)
        *arena.text_geometry.borrow_mut() = Some(crate::text_geometry::TextGeometry::new(arena.layout_pass, walked, std::mem::take(&mut laid.texts), std::mem::take(&mut laid.whites)));
    }
    // (…answered `true` — the boxes are the arena's now — a pass that paints keeping its text pieces for the painter)
    if let (Some(painted), Some(arena)) = (painted, dom(scope).arena.enter_known(cid)) {
        arena.painted.replace(Some(painted));
    }
    Ok(Pass::Built)
}

// A face learnt for a family and a styling, laid out by the metrics its file has (`FontMetrics::face`) or the
// `@font-face` overrides of them — none the layout can measure with where it has no handle.
pub(crate) fn learn_face(scope: &mut v8::PinScope<'_, '_>, cid: i32, family: String, styling: crate::font_faces::Styling, (handle, overrides): crate::font_resolve::Resolved) {
    let metrics = crate::font::with_font(handle, |fm| fm.face(overrides)).flatten();
    let face = match metrics {
        Some((v, space, xh)) => Face { handle, asc: v.asc, desc: v.desc, gap: v.gap, space, xh: if xh > 0.0 { xh } else { 0.5 } },
        None => Face { handle: -1, asc: f64::NAN, desc: f64::NAN, gap: f64::NAN, space: f64::NAN, xh: 0.5 },
    };
    let usable = face.handle >= 0;
    // (…a face the style engine computed a font metric without: its styles are computed again, `ex` and `ch` from it)
    let d = dom(scope);
    let Some(arena) = d.arena.enter_known(cid) else { return };
    let told = arena.faces.with(|faces| faces.learn((family, styling), usable.then_some(face)));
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

// The rows a painter draws, a word each: a row the line made of several pieces across plain spaces (layout.rs, which keeps
// one for them) split back at its spaces, each word where the pen over the run's text puts it — the flow's own advance,
// the figure a painter condenses a word to.
fn words(rows: &[crate::layout::TextRow], paint: &[walk::PaintMark], runs: &[crate::layout::Run], run_texts: &[crate::layout::RunText]) -> Vec<crate::layout::TextRow> {
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let (start, end) = (r[1] as usize, r[2] as usize);
        let piece = walk::text_of(paint, run_texts, r).get(start..end).unwrap_or(&[]);
        let per = (start < end && piece.iter().any(|u| matches!(u, 0x20 | 0x09)))
            .then(|| walk::run_of(paint, runs, r).and_then(|ri| crate::font::with_font(ri.font, |fm| fm.pen_steps(piece, ri.size, ri.ls, ri.ws, r[7], r[8], ri.tab_px, ri.tab_min))))
            .flatten();
        let Some(per) = per else {
            out.push(*r);
            continue;
        };
        // (…walking its code points: a word from its first unit to the space after it, its width the steps over it — from
        // the piece's right edge in a right-to-left one)
        let across = |x: f64, w: f64| r[3] + if r[13] % 2.0 == 1.0 { r[6] - x - w } else { x };
        let (mut pen, mut unit, mut word): (f64, usize, Option<(usize, f64, f64)>) = (0.0, 0, None);
        for (k, cp) in crate::font::code_points(piece).enumerate() {
            let step = per.get(k * 3 + 1).copied().unwrap_or(0.0);
            let len = if cp > 0xFFFF { 2 } else { 1 };
            if matches!(cp, 0x20 | 0x09) {
                if let Some((ws, x, w)) = word.take() {
                    let before = if ws == 0 { r[14] } else { r[13] };
                    out.push(word_row(r, [(start + ws) as f64, (start + unit) as f64, across(x, w), w, r[8] + x, before, r[13]]));
                }
            } else {
                let (_, _, w) = word.get_or_insert((unit, pen, 0.0));
                *w += step;
            }
            pen += step;
            unit += len;
        }
        if let Some((ws, x, w)) = word {
            let before = if ws == 0 { r[14] } else { r[13] };
            out.push(word_row(r, [(start + ws) as f64, end as f64, across(x, w), w, r[8] + x, before, r[15]]));
        }
    }
    out
}

// …a word of row `r`: `[start, end, x, width, pen, level before, level after]`, the rest of the row's.
fn word_row(r: &crate::layout::TextRow, [start, end, x, w, pen, before, after]: [f64; 7]) -> crate::layout::TextRow {
    let mut out = *r;
    [out[1], out[2], out[3], out[6], out[8], out[14], out[15]] = [start, end, x, w, pen, before, after];
    out
}

// The white space between two words of one line, as a row of its own, and where in its run's text it is — the first's, the
// second's, or one of its own between them: all there is between two of one run, a justified line's stretch with it, and a
// space's own advance beside the word it is written with where they are of two, between which a box's padding or a picture
// may be.
fn space_between(a: &crate::layout::TextRow, b: &crate::layout::TextRow, paint: &[walk::PaintMark], runs: &[crate::layout::Run], run_texts: &[crate::layout::RunText]) -> Option<(crate::layout::TextRow, u32)> {
    let pieces = (a[11], b[11]);
    if a[4] != b[4] || !(pieces.0 == pieces.1 && a[0] == b[0] || pieces.1 == pieces.0 + 1.0) {
        return None;
    }
    let blank = |run: usize, at: usize| {
        let unit = run_texts.get(run).and_then(|t| t.as_deref()).and_then(|t| t.get(at));
        unit.is_some_and(|&u| matches!(u, 0x20 | 0x09 | 0x0A | 0x0D | 0x0C))
    };
    let (first, second) = (a[0] as usize, b[0] as usize);
    let (after, before) = (a[2] as usize, (b[1] as usize).checked_sub(1));
    let (from, run, at) = if blank(first, after) {
        (a, first, after)
    } else if let Some(between) = (first + 1..second).find(|&run| blank(run, 0)) {
        (a, between, 0)
    } else {
        (b, second, before.filter(|&at| blank(second, at))?)
    };
    // (…a right-to-left line's first word its right one)
    let forwards = a[3] <= b[3];
    let (left, right) = if forwards { (a[3] + a[6], b[3]) } else { (b[3] + b[6], a[3]) };
    let gap = right - left;
    let mut out = *from;
    out[0] = run as f64;
    let written = walk::run_of(paint, runs, &out)?;
    let width = if first == second {
        gap
    } else {
        let own = crate::font::with_font(written.font, |fm| fm.pen_steps(&[0x20], written.size, written.ls, written.ws, 0.0, 0.0, written.tab_px, written.tab_min))?;
        gap.min(own.get(1).copied().unwrap_or(0.0) + from[crate::layout::TEXT_ROW_SPREAD])
    };
    if !(width > 0.0) {
        return None;
    }
    out[3] = if std::ptr::eq(from, a) == forwards { left } else { right - width };
    out[6] = width;
    Some((out, at as u32))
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

// The boxes of the first lines a `::first-line` styles (`layout::Laid::first_lines`, in the records' order), in the document,
// each with the block it is the first line of: the one whose record has its run, or is around the anonymous one that has.
fn first_lines(rows: &[crate::layout::TextRow], inputs: &[crate::layout::Input]) -> Vec<(NodeId, [f64; 4])> {
    let mut rows = rows.iter().peekable();
    let mut out = Vec::new();
    for n in inputs.iter().filter(|n| n.first_line) {
        let Some(r) = rows.next_if(|r| (n.run_start..n.run_start + n.run_count).contains(&(r[0] as i32))) else { continue };
        let block = std::iter::successors(Some(n), |n| inputs.get(n.parent as usize)).find(|n| n.nid >= 0.0).and_then(|n| NodeId::from_i64(n.nid as i64));
        out.extend(block.map(|block| (block, crate::layout::text_row_rect(r, [r[3], r[4], r[6], r[9]]))));
    }
    out
}

// Each text row (`layout::TextRow`) as the painter draws it — whether its owner's `::placeholder` is what it is drawn
// in, or what a `::first-line` makes of its style, and where its characters' pen steps start in the third list and how many there are, for a piece it cannot draw
// whole (`FontMetrics::pen_steps`): a spaced, justified or tabbed one, one whose characters a split face spreads
// over several faces, or one of a vertical writing mode, some of whose characters may stand upright.
fn paint_rows(rows: &[crate::layout::TextRow], paint: &[walk::PaintMark], runs: &[crate::layout::Run], run_texts: &[crate::layout::RunText]) -> crate::paint::Painted {
    let row_of = |r: &crate::layout::TextRow, at: u32, steps: std::ops::Range<usize>| {
        let mark = walk::mark_of(paint, r[0] as usize);
        let owner = mark.and_then(|m| m.owners.iter().rev().find(|&&(o, _)| o <= at)).map_or(-1.0, |&(_, nid)| nid);
        let drawn_in = match mark {
            Some(m) if m.placeholder => crate::paint::IN_PLACEHOLDER,
            _ if r[10] as u8 & crate::layout::ON_FIRST_LINE != 0 => crate::paint::IN_FIRST_LINE,
            _ => 0.0,
        };
        let [a, b, c, d, e, f] = crate::layout::text_row_matrix(r);
        [r[3], r[4], r[5] - mark.map_or(0.0, |m| m.shift_of(r)), r[6], r[7], owner, drawn_in, steps.start as f64, (steps.len() / 3) as f64, r[13] % 2.0, a, b, c, d, e, f]
    };
    let words = words(rows, paint, runs, run_texts);
    let spaces = words.windows(2).enumerate().filter_map(|(k, w)| {
        let (r, at) = space_between(&w[0], &w[1], paint, runs, run_texts)?;
        Some((k, row_of(&r, at, 0..0)))
    });
    let spaces = spaces.collect();
    let mut out = Vec::new();
    let mut strings = Vec::new();
    let mut steps = Vec::new();
    for r in &words {
        let (start, end) = (r[1] as usize, r[2] as usize);
        let hyphen = start == end;
        let text = walk::text_of(paint, run_texts, r);
        let piece = if hyphen { vec![u16::from(b'-')] } else { text.get(start..end).unwrap_or(&[]).to_vec() };
        let at = if hyphen { start.saturating_sub(1) } else { start } as u32;
        let from = steps.len();
        if let Some(run) = walk::run_of(paint, runs, r) {
            let by_char = run.ls != 0.0 || run.ws != 0.0 || r[7] != 0.0 || piece.contains(&0x09) || r[crate::layout::TEXT_ROW_WM] != 0.0;
            if let Some(per) = crate::font::with_font(run.font, |fm| (by_char || fm.splits(&piece)).then(|| fm.pen_steps(&piece, run.size, run.ls, run.ws, r[7], r[8], run.tab_px, run.tab_min))).flatten() {
                steps.extend(per);
            }
        }
        out.extend(row_of(r, at, from..steps.len()));
        strings.push(piece);
    }
    crate::paint::Painted { rows: out, texts: strings, steps, spaces, first_lines: Vec::new() }
}
