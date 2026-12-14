// The Rust walk's ops: `layoutBuild`, the layout pass the Rust walk builds from the style engine's values, the faces it
// asks for resolved on the way (font_resolve.rs).

use crate::deep_stack::on_deep_stack;
use crate::dom::{dom, realm, realm_id, register, NodeId, RealmArena, GEN_CASCADE, GEN_DIRTY, GEN_SCROLL, GEN_SETTLE};
use crate::walk::{self, Basis, Face, Outcome};
use crate::walk_reuse;

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "layoutBuild", layout_build, context_id);
    register(scope, ns, "layoutDue", layout_due, context_id);
    register(scope, ns, "forgetLayout", forget_layout, context_id);
    register(scope, ns, "layoutGeneration", layout_generation, context_id);
    register(scope, ns, "noteScrolled", note_scrolled, context_id);
}

// __dom.layoutDue() -> whether the realm's document is to be laid out again: what a pass reads moved since the last —
// the settle generation (a mutation), the rule set's, and the layout dirty sequence (the marks a restyle made, which move
// neither) — taken as laid out as of them now.
fn layout_due(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let arena = realm(scope, cid);
    let due = !laid_out(arena);
    arena.laid_out_at = Some(layout_state(arena));
    rv.set_bool(due);
}
pub(crate) fn layout_state(realm: &crate::dom::RealmState) -> [u32; 3] {
    [GEN_SETTLE, GEN_CASCADE, GEN_DIRTY].map(|w| realm.generations.get(w))
}
// Whether the last layout is of the realm's document as it is.
pub(crate) fn laid_out(arena: &RealmArena) -> bool {
    arena.laid_out_at == Some(layout_state(arena))
}
// __dom.forgetLayout(): the next layout read lays the document out whatever the generations say — a viewport moved
// (the window's, or the frame's container), which moves none of them, or a pass recording what it lays out.
fn forget_layout(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    realm(scope, cid).laid_out_at = None;
}
// __dom.layoutGeneration() -> the generation geometry is valid for: two reads of one value cannot see different boxes,
// so a repeated observer pass over unchanged geometry returns at once — the settle, rule set, scroll and layout dirty
// generations' sum, which moves whenever one does (each only counts up; four u32 words stay inside a double's exact
// integers).
fn layout_generation(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let g = &realm(scope, cid).generations;
    rv.set_double([GEN_SETTLE, GEN_CASCADE, GEN_SCROLL, GEN_DIRTY].iter().map(|&w| f64::from(g.get(w))).sum());
}
// __dom.noteScrolled(): a scroll offset moved, or a scroll into view was asked for — the scroll generation moved.
fn note_scrolled(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    realm(scope, cid).generations.bump(GEN_SCROLL);
}

// __dom.layoutBuild(rootNid, records, check, wanted): a whole layout pass the Rust walk builds from the arena and the style
// engine — its records, runs and tables — and lays out against the realm's viewport (viewport.rs, the root placed
// natively), its boxes kept in the arena for the geometry (geometry.rs `store_layout`) — `records` `RECORD_GEOMETRY` or
// `RECORD_PAINT` recording its text pieces for the text geometry too (text_geometry.rs) — and where it is `RECORD_PAINT`,
// for a pass a painter records,
// each text piece as it draws it, kept for the painter (paint.rs `Painted`): answered `true`. Or `false`: the faces the
// walk needed first were told (font_resolve.rs `teach`), and the pass is to be asked again once the style engine has
// restyled with them — or the walk's decline, a string. A pass built is laid out again, once, where the `unicode-range`
// faces its text asked for are loaded and one's file was there at once (font_resolve.rs `faces_wanted`) — unless
// `wanted` says it was already — and a pass laid out again so that needed faces first answers `null`: its faces told,
// and the rounds counted again from there (layout.js `nlRustPass`).
fn layout_build(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let Some(root) = NodeId::from_i64(args.get(0).number_value(scope).unwrap_or(-1.0) as i64) else { return };
    let [w, h] = crate::viewport::here(scope, &args);
    let basis = Basis { w, h };
    let records = args.get(1).integer_value(scope).unwrap_or(0);
    // …and whether to CHECK every measure put back against laying it out again (`CSIM_NL_REUSE_VERIFY`).
    let check = args.get(2).is_true();
    let mut wanted = args.get(3).is_true();
    let mut again = false;
    let answer = loop {
        match build_pass(scope, cid, root, basis, records, check) {
            Pass::Built if !wanted && crate::font_resolve::faces_wanted(scope, cid) => (wanted, again) = (true, true),
            Pass::Built => break Ok(Some(true)),
            Pass::NeedsFaces(faces) => {
                let told = crate::font_resolve::teach(scope, cid, &faces, true).map_err(|_| "terminated".to_owned());
                break told.map(|()| (!again).then_some(false));
            }
            Pass::Declined(why) => break Err(why),
            Pass::Gone => return,
        }
    };
    match answer {
        Ok(Some(built)) => rv.set_bool(built),
        Ok(None) => rv.set_null(),
        Err(why) => rv.set(v8::String::new(scope, &why).unwrap().into()),
    }
}
// What a pass came to: built and kept, the faces it needs first, its decline (or a reuse mismatch, by name) — or nothing,
// the realm gone.
enum Pass {
    Built,
    NeedsFaces(Vec<walk::FaceKey>),
    Declined(String),
    Gone,
}
const RECORD_GEOMETRY: i64 = 1;
const RECORD_PAINT: i64 = 2;
fn build_pass(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, basis: Basis, records: i64, check: bool) -> Pass {
    let (texts, paints) = (records >= RECORD_GEOMETRY, records == RECORD_PAINT);
    let generation = crate::font_resolve::generation(scope, cid);
    let d = dom(scope);
    let Some(arena) = d.arena.enter_known(cid) else { return Pass::Gone };
    // (…a pass that paints keeps the pieces it placed, or none where it lays nothing out)
    if paints {
        arena.painted.replace(None);
    }
    // (…and its style engine, for a style the traversal leaves to whoever asks: a `::placeholder`'s)
    let engine = d.styles.get(&cid);
    // (…the edge of the initial containing block the root sits at: `walk::principal_starts_right`)
    let root_rtl = walk::principal_starts_right(arena, root);
    // (…splicing back from the last kept pass what did not change since it: `Walk::splice`; under the check, the pass is
    // walked whole as well, and the two held against each other)
    // (…a pass that paints splicing only what the last kept whole, the marks of its text runs included)
    let (maths, prior) = d.walk_reuse.entry(cid).or_default().for_walk(generation);
    let (built, whole) = loop {
        arena.faces.with(|faces| faces.at_generation(generation));
        let built = on_deep_stack(|| walk::build(arena, engine, root, basis, &arena.faces, maths, prior, texts));
        let whole = (check && prior.is_some()).then(|| on_deep_stack(|| walk::build(arena, engine, root, basis, &arena.faces, maths, None, texts)));
        // (…the generated boxes it met that render with no slot to name them by: made, and the pass walked again)
        let Outcome::NeedsBoxes(boxes) = &built else { break (built, whole) };
        for &(el, which) in boxes {
            arena.link_generated(el, which);
        }
    };
    // (…a whole walk that could not build what the spliced one built — it asked for a face, a box, or declined — is a
    // difference as much as a record that differs: the spliced one got past what the whole walk met)
    let mismatch = match (&built, &whole) {
        (Outcome::Built(spliced), Some(Outcome::Built(whole))) => walk_reuse::splice_mismatch(spliced, whole),
        (Outcome::Built(_), Some(_)) => Some("the whole walk built no pass".to_owned()),
        _ => None,
    };
    if let Some(why) = mismatch {
        return Pass::Declined(format!("reuse mismatch: {why}"));
    }
    let built = match built {
        Outcome::Built(built) => built,
        Outcome::Declined(why) => return Pass::Declined(why.to_owned()),
        Outcome::NeedsBoxes(_) => unreachable!("the loop above made every generated box the walk asked for"),
        Outcome::NeedsFaces => return Pass::NeedsFaces(arena.faces.with(|faces| faces.missing.clone())),
    };
    let walk::Built { mut inputs, runs, run_texts, inlines, grids, anon, inline_nids, extents, spliced, walked, paint } = built;
    // The layout of every subtree built as the last pass built it is the measure cache's to put back (`walk_reuse`) — for
    // a pass that answers its text pieces, a measure that holds them (`layout::Measured::texts`).
    let reuse = dom(scope).walk_reuse.entry(cid).or_default();
    let streams = walk_reuse::Streams { inputs: &inputs, runs: &runs, run_texts: &run_texts, grids: &grids, inlines: &inlines, extents: &extents, spliced: &spliced };
    let walk_reuse::Pass { roots, ends, ids } = reuse.chunks(&streams);
    let built_inputs = inputs.clone();
    let mut measure = std::mem::take(&mut reuse.measure);
    let maths = std::mem::take(&mut reuse.maths);
    let cache = Some((&mut measure, roots, check));
    let out = on_deep_stack(|| crate::layout::layout_block_in_place(&mut inputs, &runs, &run_texts, &grids, &inlines, &maths.values, f64::NAN, f64::NAN, basis.w, root_rtl, cache, texts));
    // (…and a pass that paints answers each text piece as the painter draws it — beside the rows that index the runs, which
    // only this side has: its row, its text and its pen steps, the baseline's run shift taken back off and a hyphen's owner
    // the character's before it)
    let painted = match &out {
        crate::layout::Outcome::LaidOut(laid) if paints => Some(paint_rows(&laid.texts, &paint, &runs, &run_texts)),
        _ => None,
    };
    // (…and, under the check, the pass laid out again with nothing kept, from one pass to the next or within one)
    let afresh = check.then(|| {
        let inputs = &built_inputs;
        on_deep_stack(|| crate::layout::layout_block(inputs, &runs, &run_texts, &grids, &inlines, &maths.values, f64::NAN, f64::NAN, basis.w, root_rtl))
    });
    let mismatch = measure.mismatch.take().or_else(|| out.differs_from(&afresh?));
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
        anon: anon.clone(),
        inline_nids: inline_nids.clone(),
        walked,
        paint,
    };
    reuse.keep(kept, ends, ids);
    if let Some(why) = mismatch {
        return Pass::Declined(format!("reuse mismatch: {why}"));
    }
    let crate::layout::Outcome::LaidOut(mut laid) = out else { return Pass::Declined("native declined".to_owned()) };
    // (…and each box's `position`, which the walk read off the same style: the writer's own question of it, answered
    // by the style engine here — and the root and the viewport the geometry reads the boxes against)
    if let Some(arena) = dom(scope).arena.enter_known(cid) {
        for b in laid.boxes.iter_mut().filter(|b| b.nid >= 0.0) {
            b.position = NodeId::from_i64(b.nid as i64)
                .and_then(|id| crate::geometry::box_style(arena, id))
                .map_or(0, |s| walk::position_code(s.get_box().clone_position()));
        }
        arena.begin_layout(root, [basis.w, basis.h]);
        crate::geometry::store_layout(arena, &laid, &inline_nids, &anon);
        // (…and where its text is, with the runs the walk kept: text_geometry.rs)
        if texts {
            *arena.text_geometry.borrow_mut() = Some(crate::text_geometry::TextGeometry::new(arena.layout_pass, walked, std::mem::take(&mut laid.texts)));
        }
    }
    // (…answered `true` — the boxes are the arena's now — a pass that paints keeping its text pieces for the painter)
    if let (Some((rows, texts, steps)), Some(arena)) = (painted, dom(scope).arena.enter_known(cid)) {
        arena.painted.replace(Some(crate::paint::Painted { rows, texts, steps }));
    }
    Pass::Built
}

// A face learnt for a family and a bucket, laid out by the metrics its file has (`FontMetrics::face`) or the
// `@font-face` overrides of them — none the layout can measure with where it has no handle.
pub(crate) fn learn_face(scope: &mut v8::PinScope<'_, '_>, cid: i32, family: String, bucket: crate::font_faces::Bucket, (handle, overrides): crate::font_resolve::Resolved) {
    let metrics = crate::font::with_font(handle, |fm| fm.face(overrides)).flatten();
    let face = match metrics {
        Some((v, space, xh)) => Face { handle, asc: v.asc, desc: v.desc, gap: v.gap, space, xh: if xh > 0.0 { xh } else { 0.5 } },
        None => Face { handle: -1, asc: f64::NAN, desc: f64::NAN, gap: f64::NAN, space: f64::NAN, xh: 0.5 },
    };
    let usable = face.handle >= 0;
    // (…a face the style engine computed a font metric without: its styles are computed again, `ex` and `ch` from it)
    let d = dom(scope);
    let Some(arena) = d.arena.enter_known(cid) else { return };
    let told = arena.faces.with(|faces| faces.learn((family, bucket), usable.then_some(face)));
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
fn words(rows: &[crate::layout::TextRow], runs: &[crate::layout::Run], run_texts: &[crate::layout::RunText]) -> Vec<crate::layout::TextRow> {
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let (run, start, end) = (r[0] as usize, r[1] as usize, r[2] as usize);
        let piece = run_texts.get(run).and_then(|t| t.as_deref()).and_then(|t| t.get(start..end)).unwrap_or(&[]);
        let per = (start < end && piece.contains(&0x20))
            .then(|| runs.get(run).and_then(|ri| crate::font::with_font(ri.font, |fm| fm.pen_steps(piece, ri.size, ri.ls, ri.ws, r[7], r[8], ri.tab_px, ri.tab_min))))
            .flatten();
        let Some(per) = per else {
            out.push(*r);
            continue;
        };
        // (…walking its code points: a word from its first unit to the space after it, its width the steps over it)
        let (mut pen, mut unit, mut word): (f64, usize, Option<(usize, f64, f64)>) = (0.0, 0, None);
        for (k, cp) in crate::font::code_points(piece).enumerate() {
            let step = per.get(k * 3 + 1).copied().unwrap_or(0.0);
            let len = if cp > 0xFFFF { 2 } else { 1 };
            if cp == 0x20 {
                if let Some((ws, x, w)) = word.take() {
                    out.push([r[0], (start + ws) as f64, (start + unit) as f64, r[3] + x, r[4], r[5], w, r[7], r[8] + x, r[9], r[10], r[11], r[12]]);
                }
            } else {
                let (_, _, w) = word.get_or_insert((unit, pen, 0.0));
                *w += step;
            }
            pen += step;
            unit += len;
        }
        if let Some((ws, x, w)) = word {
            out.push([r[0], (start + ws) as f64, end as f64, r[3] + x, r[4], r[5], w, r[7], r[8] + x, r[9], r[10], r[11], r[12]]);
        }
    }
    out
}

// Each text row (`layout::TextRow`) as the painter draws it — whether its owner's `::placeholder` is what it is drawn
// in, and where its characters' pen steps start in the third list and how many there are, for a piece it cannot draw
// whole (`FontMetrics::pen_steps`): a spaced, justified or tabbed one, or one whose characters a split face spreads
// over several faces.
fn paint_rows(rows: &[crate::layout::TextRow], paint: &[walk::PaintMark], runs: &[crate::layout::Run], run_texts: &[crate::layout::RunText]) -> (Vec<f64>, Vec<Vec<u16>>, Vec<f64>) {
    let mut out = Vec::new();
    let mut strings = Vec::new();
    let mut steps = Vec::new();
    for r in &words(rows, runs, run_texts) {
        let (run, start, end) = (r[0] as usize, r[1] as usize, r[2] as usize);
        let hyphen = start == end;
        // (…the marks in run order, as the walk committed them)
        let mark = paint.binary_search_by_key(&run, |m| m.run).ok().map(|k| &paint[k]);
        let text = run_texts.get(run).and_then(|t| t.as_deref()).unwrap_or(&[]);
        let piece = if hyphen { vec![u16::from(b'-')] } else { text.get(start..end).unwrap_or(&[]).to_vec() };
        let at = if hyphen { start.saturating_sub(1) } else { start } as u32;
        let owner = mark.and_then(|m| m.owners.iter().rev().find(|&&(o, _)| o <= at)).map_or(-1.0, |&(_, nid)| nid);
        let from = steps.len();
        if let Some(run) = runs.get(run) {
            let by_char = run.ls != 0.0 || run.ws != 0.0 || r[7] != 0.0 || piece.contains(&0x09);
            if let Some(per) = crate::font::with_font(run.font, |fm| (by_char || fm.splits(&piece)).then(|| fm.pen_steps(&piece, run.size, run.ls, run.ws, r[7], r[8], run.tab_px, run.tab_min))).flatten() {
                steps.extend(per);
            }
        }
        let placeholder = f64::from(u8::from(mark.is_some_and(|m| m.placeholder)));
        out.extend([r[3], r[4], r[5] - mark.map_or(0.0, |m| m.shift), r[6], r[7], owner, placeholder, from as f64, ((steps.len() - from) / 3) as f64]);
        strings.push(piece);
    }
    (out, strings, steps)
}
