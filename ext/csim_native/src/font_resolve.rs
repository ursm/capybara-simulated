// The face a family stack is measured with, at a weight / style bucket — what the layout measures a run with and a canvas
// shapes its text with: the document's `@font-face` the stack takes (font_faces.rs `pick`) under its `size-adjust`, read
// from the first of its sources that gives a file (font_files.rs `face_file`), else the family's system face — or,
// where the document's faces split a run's characters by `unicode-range`, the stack of them registered as one face
// (`font::register_stack`). Kept per (stack, bucket) until the document's face list moves (font_faces.rs `hand`) or a
// download lands (`fontFetchLand`). A face whose download is under way has no file yet: the stack falls back past it, as text is
// laid out with the fallback through a face's block and swap periods (CSS Fonts 4 §4.9). The page side fetches what a
// source names and takes a face through its FontFaceSet's loading cycle; a family's system face is fontconfig's
// (system_fonts.rs).

use crate::dom::{dom, realm, realm_id, register};
use crate::font_files::{face_file, FaceFile, Terminated};

// A face as the layout takes it: its handle (-1 for none it can measure with) and the `@font-face` overrides of the
// vertical metrics its file has (`ascent-override`, `descent-override`, `line-gap-override`, em fractions; none for a
// system face's).
pub(crate) type Resolved = (i32, [Option<f64>; 3]);

// What the page side does for the engine, its bindings' steps (`hostSteps`): `subresources(step, …)` a source's file
// fetched or looked up (font_files.rs, subresource-host.js `subresourceHost`), `settle(set, face, what)` a face of the
// realm's list taken through its FontFaceSet's loading cycle as it comes to something (`FACE_*`; font-face.js
// `fontSetFace`, the face by its rule's identity or as the FontFace script added).
struct Host<'s> {
    subresources: v8::Local<'s, v8::Function>,
    settle: v8::Local<'s, v8::Function>,
    // (…and whether this is a download's landing task, which settles what it asks about in it; and whether it is a layout
    // pass's, whose line boxes use a stack's own face only as its characters ask for it, where the style engine's `ch` /
    // `ex` and a canvas's text op ASK for it: they read its metrics — Chrome and Firefox load the first available font
    // for them, and take it at once where it is cached, csim-bench font7 `cc2`: `ch` 200px warm, 100px cold, the face
    // `loading` then)
    landing: bool,
    in_pass: bool,
}
// …the current realm's: none where its bindings have none (none yet, or the script is terminated).
fn page_host<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<Host<'s>> {
    let subresources = crate::dom::host_step(scope, "subresourceHost")?;
    let settle = crate::dom::host_step(scope, "settleFontFace")?;
    Some(Host { subresources, settle, landing: false, in_pass: false })
}
// What a face came to, as `settle` is told: its file failed, or loaded — there as it was first asked for, which its load
// settles a task later (CSS Font Loading "load()": "when the load operation completes … queue a task"), or as its
// download lands (`FACE_LANDED` with it), in the landing's task — or its download began.
const FACE_ERROR: u32 = 0;
const FACE_LOADED: u32 = 1;
const FACE_LOADING: u32 = 2;
const FACE_LANDED: u32 = 4;

// The realm's FontFaceSet, by its state's object (`RealmArena::font_set`) — none before its bindings made it.
pub(crate) fn realm_set<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32) -> Option<v8::Local<'s, v8::Object>> {
    let kept = realm(scope, cid).font_set.clone()?;
    Some(v8::Local::new(scope, kept))
}

// The generation of what the realm's faces resolve by — its rule set's (`GEN_CASCADE`: a sheet adding or dropping an
// `@font-face`), and beside it what its FontFaceSet holds (font_face_set.rs, which moves as script adds or deletes a face)
// and what its downloads gave (font_files.rs) — what the faces the walk and the style engine's font metrics were told are
// good for (walk.rs `Faces::at_generation`).
pub(crate) fn generation(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> u64 {
    let set = realm_set(scope, cid).and_then(|s| crate::font_face_set::set(scope, s.into())).map_or(0, crate::font_face_set::SetHandle::generation);
    let arena = realm(scope, cid);
    let fonts = set.wrapping_add(arena.font_files.generation);
    (u64::from(arena.generations.get(crate::dom::GEN_CASCADE)) << 32) | u64::from(fonts)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "fontFamilyHandle", font_family_handle, context_id);
    register(scope, ns, "fontFaceFile", font_face_file, context_id);
    register(scope, ns, "fontFetchLand", font_fetch_land, context_id);
    register(scope, ns, "fontFacesWanted", font_faces_wanted, context_id);
    register(scope, ns, "fontsDeclared", fonts_declared, context_id);
    register(scope, ns, "fontFetchesForget", font_fetches_forget, context_id);
    register(scope, ns, "fontFetchesAbort", font_fetches_abort, context_id);
    register(scope, ns, "fontSetOfRealm", font_set_of_realm, context_id);
    register(scope, ns, "teachStyleFaces", teach_style_faces_op, context_id);
}

// The file the document's face `index` is read from (`face_file`), asked once per face list: the face's set told what it
// came to the first time (`settle`) — its download begun, or its file there or not.
fn indexed_file(scope: &mut v8::PinScope<'_, '_>, cid: i32, index: usize, host: &Host<'_>) -> Result<FaceFile, Terminated> {
    let arena = realm(scope, cid);
    if let Some(Some(known)) = arena.face_files.get(index) {
        return Ok(known.clone());
    }
    let none = FaceFile::Settled { file: None, loaded: false };
    let Some(face) = arena.font_faces.get(index).cloned() else { return Ok(none) };
    let got = face_file(scope, cid, face.file.as_deref(), &face.sources, face.local_style(), face.referrer.as_deref(), face.usable_for, host.subresources, None)?;
    let files = &mut realm(scope, cid).face_files;
    if files.len() <= index {
        files.resize(index + 1, None);
    }
    files[index] = Some(got.clone());
    let what = match got {
        FaceFile::Pending => FACE_LOADING,
        FaceFile::Settled { loaded, .. } => (if loaded { FACE_LOADED } else { FACE_ERROR }) | if host.landing { FACE_LANDED } else { 0 },
    };
    settle(scope, cid, index, what, host)?;
    Ok(got)
}
// …the face `index` of the list taken through the loading cycle of the realm's set, as it came to `what`: a rule's face by
// the rule's identity (its set makes the face it is connected to), one script added as its FontFace — nothing where no set
// is made yet, whose faces start as what their files came to (font-face.js `connectedFaces`).
fn settle(scope: &mut v8::PinScope<'_, '_>, cid: i32, index: usize, what: u32, host: &Host<'_>) -> Result<(), Terminated> {
    let Some(state) = realm_set(scope, cid) else { return Ok(()) };
    let Some(set) = crate::font_face_set::set(scope, state.into()) else { return Ok(()) };
    let Some(owner) = set.owner(scope) else { return Ok(()) };
    let rules = &realm(scope, cid).face_rules;
    let face: v8::Local<v8::Value> = match rules.get(index) {
        Some(&rule) => v8::Integer::new_from_unsigned(scope, rule).into(),
        None => {
            let k = index - rules.len();
            let Some(face) = set.added_faces(scope).get(k).copied() else { return Ok(()) };
            face.into()
        }
    };
    let args = [owner.into(), face, v8::Integer::new_from_unsigned(scope, what).into()];
    call(scope, host.settle, &args)
}

// `f(args)` on the page side, whatever it answers or throws — Terminated where the script was.
fn call(scope: &mut v8::PinScope<'_, '_>, f: v8::Local<'_, v8::Function>, args: &[v8::Local<'_, v8::Value>]) -> Result<(), Terminated> {
    let undefined = v8::undefined(scope).into();
    v8::tc_scope!(let tc, scope);
    f.call(tc, undefined, args);
    if tc.has_terminated() {
        return Err(Terminated);
    }
    Ok(())
}

// The face `family` takes at `bucket` in realm `cid` (see the top of the file), its face list made current first
// (font_faces.rs `hand`) — `in_pass` a layout pass's ask. (…one a pass took its own face of tentatively not handed to an
// ask of no pass's, which asks for that face itself; none where the realm's bindings have no steps to fetch by)
pub(crate) fn family_face(scope: &mut v8::PinScope<'_, '_>, cid: i32, family: &str, bucket: &str, in_pass: bool) -> Result<Resolved, Terminated> {
    crate::font_faces::hand(scope, cid);
    if let Some(&(known, tentative)) = realm(scope, cid).family_faces.get(family).and_then(|by_bucket| by_bucket.get(bucket)) {
        if in_pass || !tentative {
            return Ok(known);
        }
    }
    let Some(host) = page_host(scope) else { return Ok((-1, [None; 3])) };
    let host = &Host { in_pass, ..host };
    let faces = realm(scope, cid).font_faces.clone();
    // (…a face whose `unicode-range` restricts it, which no character has asked for yet: loaded only once one does —
    // CSS Fonts 4 §4.5, "if the unicode-range of a font face does not cover any of the characters … it is not
    // downloaded", Chrome and Firefox csim-bench font7 `f10`, `u2` — a member of the split that asks as it is measured)
    let unasked = |arena: &crate::dom::RealmArena, k: usize| faces[k].ranges.is_some() && arena.face_files.get(k).is_none_or(Option::is_none);
    // (…a face no character has asked for yet whose file is there already — the host's font cache's — which is measured
    // with as soon as a character asks for it, its ask settling it after the pass: `known`)
    let known = |scope: &mut v8::PinScope<'_, '_>, k: usize| {
        let f = &faces[k];
        crate::font_files::known_file(scope, cid, f.file.as_deref(), &f.sources, f.local_style(), f.referrer.as_deref(), f.usable_for, host.subresources)
    };
    // (…the stack's own face, its first available font where that is one of its faces and has a file — one scoped by a
    // range loaded only as a character asks for it, as the split's other faces are: §4.5, "must not download or use the
    // font for codepoints outside this set", Chrome `g1`, `g3`; Firefox loads it as the line's font. Until then the
    // stack's lines are laid out by its system face — or, its file there already, by it, tentatively: kept where a
    // character of the pass asks for it, refused and the pass laid out again where none does (`fontFacesWanted`). An ask
    // of no pass's — the style engine's metrics, a canvas's text — asks for it outright (`Host::in_pass`).)
    // (…a family of no faces before its own face answered by whether it is installed: `installed_before`)
    let installed = installed_before(&faces, family, bucket);
    let mut tentative = false;
    let own = match crate::font_faces::first_available(&faces, family, bucket, |f, quoted| installed.iter().any(|(i, q)| i == f && *q == quoted)) {
        Some(k) if !host.in_pass || !unasked(realm(scope, cid), k) => indexed_file(scope, cid, k, host)?.file().map(|path| (k, path)),
        Some(k) if !realm(scope, cid).own_refused.contains(&k) => {
            let path = known(scope, k)?;
            tentative = path.is_some();
            if tentative {
                realm(scope, cid).own_tentative.push(k);
            }
            path.map(|path| (k, path))
        }
        _ => None,
    };
    let overrides = own.as_ref().map_or([None; 3], |&(k, _)| faces[k].overrides);
    let mut handle = None;
    if faces.iter().any(|f| f.ranges.is_some()) {
        // The candidates a run's characters pick from — each character the FIRST whose range covers it, so a
        // `size-adjust` face scoped to A–Z reshapes only those glyphs — in pick order, the family's SYSTEM face the last
        // resort: Chrome never renders a code point through a face that excludes it.
        let mut candidates: Vec<Candidate> = Vec::new();
        let mut restricted = false;
        for k in crate::font_faces::pick(&faces, family, bucket) {
            if unasked(realm(scope, cid), k) {
                restricted = true;
                candidates.push((Some(k), known(scope, k)?, true));
                continue;
            }
            let Some(path) = indexed_file(scope, cid, k, host)?.file() else { continue };
            restricted |= faces[k].ranges.is_some();
            candidates.push((Some(k), Some(path), false));
        }
        if restricted {
            if let Some(path) = crate::system_fonts::stack(family, bucket).filter(|p| crate::font::register_path(p) >= 0) {
                candidates.push((None, Some(path), false));
            }
            let wanted = (cid, realm(scope, cid).face_list_gen);
            handle = Some(stack_handle(wanted, &faces, own.as_ref().map(|&(k, _)| k), &candidates));
        }
    }
    let handle = match handle {
        Some(h) => h,
        None => {
            let path = match &own {
                Some((_, path)) => Some(path.clone()),
                None => crate::system_fonts::stack(family, bucket),
            };
            let h = path.map_or(-1, |p| crate::font::register_path(&p));
            own.as_ref().map_or(h, |&(k, _)| crate::font::register_scaled(h, faces[k].size_adjust))
        }
    };
    let resolved = (handle, overrides);
    realm(scope, cid).family_faces.entry(family.to_owned()).or_default().insert(bucket.to_owned(), (resolved, tentative));
    Ok(resolved)
}

// The families of the stack `family` that `font_faces::first_available` asks about (`unknown_families`) that are installed
// — none asked where the realm has no faces.
fn installed_before(faces: &[crate::font_faces::FaceRecord], family: &str, bucket: &str) -> Vec<(String, bool)> {
    if faces.is_empty() {
        return Vec::new();
    }
    crate::font_faces::unknown_families(faces, family, bucket).into_iter().filter(|(name, quoted)| crate::font_files::installed(name, *quoted, bucket)).collect()
}

// A `unicode-range` split registered as one face: each candidate its own registered face — a downloaded one under its
// `size-adjust` — in pick order with its `@font-face` metric overrides (its vertical metrics raise the line a run's
// characters select it on, font.rs `run_vmax`) and its ranges. The stack's own face is the stack's primary — what a
// character no candidate covers is measured by, and what a `ch` is (style_fonts.rs) — or the system face, the candidate
// of no face, where it has none. -1 where any candidate has no file native reads, or none is the stack's own. A candidate
// one no character has asked for (`asks`) is a member that asks as one does (`StackMember::wanted`, of the realm and the
// generation of its face list `list`), measured past where it has no file yet (`None`).
type Candidate = (Option<usize>, Option<String>, bool);
fn stack_handle(list: (i32, u32), faces: &[crate::font_faces::FaceRecord], own: Option<usize>, candidates: &[Candidate]) -> i32 {
    let mut primary = -1;
    let mut members = Vec::new();
    for (k, path, asks) in candidates {
        let face = k.map(|k| &faces[k]);
        let ranges = face.and_then(|f| f.ranges.clone());
        let wanted = k.filter(|_| *asks).map(|k| (list.0, list.1, k));
        let Some(path) = path else {
            members.push(crate::font::StackMember { ranges, handle: -1, vertical: None, wanted });
            continue;
        };
        let h = crate::font::register_scaled(crate::font::register_path(path), face.map_or(1.0, |f| f.size_adjust));
        if h < 0 {
            return -1;
        }
        if *k == own && primary < 0 {
            primary = h;
        }
        let overrides = face.map_or([None; 3], |f| f.overrides);
        let vertical = crate::font::with_font(h, |fm| fm.face(overrides).map(|(v, _, _)| v)).flatten();
        members.push(crate::font::StackMember { ranges, handle: h, vertical, wanted });
    }
    crate::font::register_stack(primary, members)
}

// The faces native asked for — the Rust walk's (`in_pass`), or the style engine's font metrics' — each resolved
// (`family_face`) and learnt (walk_ops.rs `learn_face`). A face that yields no measure — no file native can read, or one
// with no vertical metrics, as a colour emoji font has (`font-family: emoji`) — is learnt as the face its text FALLS
// BACK to: the next family of the stack that does measure, else the default sans-serif, which a browser draws the
// letters with (Chrome: `emoji, monospace` sets `abc def` in monospace). The walk lays it out with that rather than
// declining the page. (Chrome keeps the emoji face's own space and line box — 62.6 and 19 for `abc def` alone, where
// this gives sans-serif's 52.5 and 17 — which wants a per-character fallback this model does not have.)
pub(crate) fn teach(scope: &mut v8::PinScope<'_, '_>, cid: i32, wanted: &[crate::walk::FaceKey], in_pass: bool) -> Result<(), Terminated> {
    for (family, bucket) in wanted {
        let mut face = family_face(scope, cid, family, bucket, in_pass)?;
        if !measures(face) {
            let fallbacks = crate::font_faces::serialized_family_list(family).into_iter().skip(1).chain(std::iter::once("sans-serif".to_owned()));
            for next in fallbacks {
                face = family_face(scope, cid, &next, bucket, in_pass)?;
                if measures(face) {
                    break;
                }
            }
        }
        crate::walk_ops::learn_face(scope, cid, family.clone(), bucket, face);
    }
    Ok(())
}
// …whether native can lay a run out with it (`FontMetrics::face`).
fn measures((handle, overrides): Resolved) -> bool {
    crate::font::with_font(handle, |fm| fm.face(overrides).is_some()).unwrap_or(false)
}
// Whether the style engine of realm `cid` computed a font metric (`ex`, `ch`, `lh`) with a stand-in for a face not told
// yet — the faces it read made the realm's as of what they resolve by now (`generation`), each asked for again once
// that moved — those faces now told (`teach`), its styles computed again with them where one changed: asked after
// every style read (dom.rs `styleValue`, `styleFlush`; resolved.rs), so a value read before any layout is not the
// stand-in's.
pub(crate) fn teach_style_faces(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    let generation = generation(scope, cid);
    let d = dom(scope);
    let Some(arena) = d.arena.enter_known(cid) else { return false };
    arena.faces.with(|faces| faces.at_generation(generation));
    if let Some(engine) = d.styles.get(&cid) {
        engine.note_root_line_read(arena);
    }
    let wanted = arena.faces.with(|faces| faces.metrics_missing().to_vec());
    !wanted.is_empty() && teach(scope, cid, &wanted, false).is_ok()
}

// …those of the realm whose arena holds `el`: this realm's told here, another's asked of it (its bindings' `teachStyleFacesOf`,
// which hand it to that realm's `teachStyleFaces`).
pub(crate) fn teach_style_faces_of(scope: &mut v8::PinScope<'_, '_>, el: crate::dom::NodeId) {
    let Some(cid) = dom(scope).arena.get(el).map(|n| n.realm) else { return };
    if crate::dom::current_realm(scope) == Some(cid) {
        teach_style_faces(scope, cid);
    } else {
        let target = crate::dom::node_value(scope, Some(el));
        crate::dom::call_host_step(scope, "teachStyleFacesOf", &[target]);
    }
}

// __dom.fontFamilyHandle(family, bucket) -> the handle of the face `family` takes at `bucket` (`family_face`) — what a
// canvas's text op shapes with, asked on every one — the realm's sheets handed its engine first, as a style read has
// them (sheet_feed.rs `fresh`). It asks for a stack's own face.
fn font_family_handle(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (family, bucket) = (args.get(0).to_rust_string_lossy(scope), args.get(1).to_rust_string_lossy(scope));
    let cid = realm_id(scope, &args);
    rv.set_int32(handle(scope, cid, &family, &bucket));
}
pub(crate) fn handle(scope: &mut v8::PinScope<'_, '_>, cid: i32, family: &str, bucket: &str) -> i32 {
    if let Some(host) = page_host(scope) {
        if crate::sheet_feed::fresh(scope, cid, host.subresources).is_err() {
            return -1;
        }
    }
    family_face(scope, cid, family, bucket, false).map_or(-1, |(handle, _)| handle)
}

// The place in the realm's face list of the face of the `@font-face` rule `rule` (its identity), the list made current
// first — none for a rule of no face there.
fn rule_index(scope: &mut v8::PinScope<'_, '_>, cid: i32, rule: Option<u32>) -> Option<usize> {
    crate::font_faces::hand(scope, cid);
    let rule = rule?;
    realm(scope, cid).face_rules.iter().position(|&r| r == rule)
}

// __dom.fontFaceFile(rule) -> the file the face of the document's `@font-face` rule `rule` is read from (`indexed_file`),
// null where it has none native reads, undefined while its download is under way: a script's ask (FontFaceSet `load()`).
fn font_face_file(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let rule = args.get(0).uint32_value(scope);
    // (…fetched through its own realm's host steps: a set of another realm's, `load()` called across, asks of it none)
    if crate::dom::current_realm(scope) != Some(cid) {
        return rv.set_null();
    }
    let (Some(index), Some(host)) = (rule_index(scope, cid, rule), page_host(scope)) else { return rv.set_null() };
    let file = indexed_file(scope, cid, index, &host);
    crate::font_files::answer_file(scope, &mut rv, file);
}

// __dom.fontFetchLand(id) -> the FontFaces whose `load()` the download `id` (font_files.rs; a
// host slot's number, where it has one) settles, `[face, loaded, …]`: CSS Font Loading "load()", "when the load operation completes … queue a task" — this
// task, the document's load waiting for it (bridge.entry.js `queueFontLand`). Its file kept (font_files.rs `land`), what the
// realm's faces read from moved: the faces each family stack takes forgotten, the layout due again (`GEN_DIRTY`) — text
// laid out with the fallback measured with the face now, where it came within its `font-display` periods — and every face
// of the document's list whose load was waiting for it asked about again, its set told what it came to (`indexed_file`:
// loaded or not, or the next of its sources begun) — none that never asked, of the same URL though it is (Chrome and
// Firefox leave it `unloaded`, csim-bench rv `r1`, `sh1nob`); and each FontFace whose own `load()` waited asked again in
// turn.
fn font_fetch_land(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(host) = page_host(scope) else { return };
    let host = Host { landing: true, ..host };
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope, &args);
    let Ok(Some(landed)) = crate::font_files::land(scope, cid, id, host.subresources) else { return };
    let arena = realm(scope, cid);
    let reading: Vec<usize> = (0..arena.font_faces.len())
        .filter(|&k| matches!(arena.face_files.get(k), Some(Some(FaceFile::Pending))))
        .filter(|&k| arena.font_faces[k].sources.iter().any(|s| matches!(s, crate::font_faces::FaceSource::Url(u) if *u == landed.url)))
        .collect();
    for &k in &reading {
        arena.face_files[k] = None;
    }
    arena.family_faces.clear();
    arena.generations.bump(crate::dom::GEN_DIRTY);
    for k in reading {
        if indexed_file(scope, cid, k, &host).is_err() {
            return;
        }
    }
    let mut settled: Vec<v8::Local<v8::Value>> = Vec::new();
    for (face, state) in landed.waiters {
        let (face, state) = (v8::Local::new(scope, face), v8::Local::new(scope, state));
        let Some((file, sources, bucket, referrer)) = crate::font_face_state::load_inputs(scope, state.into()) else { continue };
        let Ok(got) = face_file(scope, cid, file.as_deref(), &sources, bucket, referrer.as_deref(), f64::INFINITY, host.subresources, Some((face, state))) else { return };
        if let FaceFile::Settled { loaded, .. } = got {
            settled.push(face.into());
            settled.push(v8::Boolean::new(scope, loaded).into());
        }
    }
    crate::font_files::landed(scope, cid);
    rv.set(v8::Array::new_with_elements(scope, &settled).into());
}

// __dom.fontFacesWanted() -> whether what was laid out is to be laid out again (`faces_wanted`): asked at each rendering
// update and as a canvas's text is measured or drawn — what a layout pass asks itself (walk_ops.rs `layoutBuild`).
fn font_faces_wanted(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    rv.set_bool(faces_wanted(scope, cid));
}
// The faces of the realm's list a character measured has asked for since (font.rs `take_wanted`: a `unicode-range` face,
// loaded only once text uses it) asked for now — its load begun (`indexed_file`) — and the faces each family stack takes
// made again of them. Laid out again where one's file was there at once that was not measured with already, a stack's
// own face taken tentatively (`family_face`) no character asked for — refused from now: what the realm's faces read from
// moved (the layout due again, as a landing does).
pub(crate) fn faces_wanted(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    let wanted = crate::font::take_wanted(cid, realm(scope, cid).face_list_gen);
    let tentative = std::mem::take(&mut realm(scope, cid).own_tentative);
    if wanted.is_empty() && tentative.is_empty() {
        return false;
    }
    let Some(host) = page_host(scope) else { return false };
    let mut there = false;
    for &(k, measured) in &wanted {
        match indexed_file(scope, cid, k, &host) {
            Ok(got) => there |= got.file().is_some() && !measured,
            Err(Terminated) => return false,
        }
    }
    let arena = realm(scope, cid);
    for k in tentative {
        if !wanted.iter().any(|&(w, _)| w == k) {
            arena.own_refused.push(k);
            there = true;
        }
    }
    arena.family_faces.clear();
    if there {
        arena.font_files.generation = arena.font_files.generation.wrapping_add(1);
        arena.generations.bump(crate::dom::GEN_DIRTY);
    }
    there
}

// What the face of the document's `@font-face` rule `rule` (its identity) came to as text or a script asked for it, as
// its FontFace's status: `unloaded` where nothing asked (a face naming the URL another face downloaded included: Chrome
// and Firefox, csim-bench rv `sh1nob`), `loading` while its download is under way, else `loaded` or `error` — what a
// CSS-connected face made after starts as (font_face_set.rs `fsConnect`).
pub(crate) fn rule_status(scope: &mut v8::PinScope<'_, '_>, cid: i32, rule: Option<u32>) -> u32 {
    use crate::font_face_state::{ERROR, LOADED, LOADING, UNLOADED};
    let Some(index) = rule_index(scope, cid, rule) else { return UNLOADED };
    match realm(scope, cid).face_files.get(index) {
        Some(Some(FaceFile::Pending)) => LOADING,
        Some(Some(FaceFile::Settled { loaded: true, .. })) => LOADED,
        Some(Some(FaceFile::Settled { loaded: false, .. })) => ERROR,
        _ => UNLOADED,
    }
}

// __dom.fontFetchesForget(subresources) — the realm's downloads under way let go of: a new document begins in it.
fn font_fetches_forget(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let cid = realm_id(scope, &args);
    crate::font::forget_wanted(cid);
    let _ = crate::font_files::drop_flights(scope, cid, host, false);
}
// __dom.fontFetchesAbort(subresources) -> the numbers of the realm's downloads under way, cancelled by its document's abort
// (HTML "abort a document": "cancel any instances of the fetch algorithm"): each to land at once as a network error, its
// faces failed — in a task, as their load's completion is (Firefox `st1`: `loading` after `stop()`, `error` a task later;
// Chrome errors them as it stops) — bridge.entry.js `wakeFontLands`.
fn font_fetches_abort(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let cid = realm_id(scope, &args);
    let Ok(ids) = crate::font_files::drop_flights(scope, cid, host, true) else { return };
    rv.set(crate::dom::f64_array(scope, &ids.into_iter().map(f64::from).collect::<Vec<_>>()).into());
}

// Whether realm `cid`'s document is one its style engine styles, its `@font-face` rules made current
// (`dom::current_rule_faces`) — its sheets handed the engine first, as a style read has them (sheet_feed.rs `fresh`):
// by this realm's host, another realm's by its own bindings (`feedStyleEngineSheetsOf` its document: a frame's script
// reading its parent's `document.fonts`).
pub(crate) fn declared_rules(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    if crate::dom::current_realm(scope) == Some(cid) {
        if let Some(host) = page_host(scope) {
            if crate::sheet_feed::fresh(scope, cid, host.subresources).is_err() {
                return false;
            }
        }
    } else if let Some(doc) = realm(scope, cid).realm_document(cid) {
        let doc = crate::dom::node_value(scope, Some(doc));
        crate::dom::call_host_step(scope, "feedStyleEngineSheetsOf", &[doc]);
    }
    crate::dom::current_rule_faces(scope, cid)
}
// __dom.fontsDeclared() -> whether the realm's document declares an `@font-face` that applies (`declared_rules`): a page
// with none makes no FontFaceSet for the rendering update to load its faces by (font-face.js `loadUsedFonts`).
fn fonts_declared(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let declared = declared_rules(scope, cid) && !realm(scope, cid).rule_rows.is_empty();
    rv.set_bool(declared);
}

// __dom.fontSetOfRealm(set): the FontFaceSet whose state is `set` is the realm's (`realm_set`) — its document's, or a
// worker's own.
fn font_set_of_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(state) = v8::Local::<v8::Object>::try_from(args.get(0)) else { return };
    if crate::font_face_set::set(scope, state.into()).is_none() {
        return;
    }
    let cid = realm_id(scope, &args);
    let kept = v8::Global::new(scope, state);
    realm(scope, cid).font_set = Some(kept);
}

// __dom.teachStyleFaces() — the faces the realm's style engine computed a font metric without told (`teach_style_faces`):
// another realm's engine asking of this one's, which only this realm's bindings fetch and settle faces for (canvas_state.rs
// `font_base`).
fn teach_style_faces_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    teach_style_faces(scope, cid);
}
