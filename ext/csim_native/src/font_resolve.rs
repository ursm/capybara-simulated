// The face a family stack is measured with, at a weight, a slant and a stretch (font_faces.rs `Styling`) — what the layout
// measures a run with and a canvas shapes its text with: the document's `@font-face` the stack takes (font_faces.rs
// `first_available`) under its `size-adjust`, read from the first of its sources that gives a file (font_files.rs
// `face_file`), else the family's system face — or, where its families split a run's characters (by `unicode-range`, by
// the glyphs each face has), the faces of every family registered as one face (`font::register_stack`). Kept per (stack, styling) until the document's face list moves (font_faces.rs `hand`) or a
// download lands (`fontFetchLand`). A face whose download is under way has no file yet: the stack falls back past it, as text is
// laid out with the fallback through a face's block and swap periods (CSS Fonts 4 §4.9). The page side fetches what a
// source names and takes a face through its FontFaceSet's loading cycle; a family's system face is fontconfig's
// (system_fonts.rs).

use crate::dom::{dom, realm, realm_id, register};
use crate::font_faces::Styling;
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

// …its low half: how far the realm's font loads are — what its downloads gave and its FontFaceSet holds — whatever its
// rules.
pub(crate) fn loads(generation: u64) -> u32 {
    generation as u32
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "fontFaceFile", font_face_file);
    register(scope, ns, "fontFetchLand", font_fetch_land);
    register(scope, ns, "fontFacesWanted", font_faces_wanted);
    register(scope, ns, "fontsDeclared", fonts_declared);
    register(scope, ns, "fontFetchesAbort", font_fetches_abort);
    register(scope, ns, "fontSetOfRealm", font_set_of_realm);
    register(scope, ns, "teachStyleFaces", teach_style_faces_op);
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
    let got = face_file(scope, cid, face.file.as_deref(), &face.sources, face.referrer.as_deref(), face.usable_for, host.subresources, None)?;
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

// The face `family` takes at `styling` in realm `cid` (see the top of the file), its face list made current first
// (font_faces.rs `hand`) — `in_pass` a layout pass's ask. (…one a pass took its own face of tentatively not handed to an
// ask of no pass's, which asks for that face itself; none where the realm's bindings have no steps to fetch by)
pub(crate) fn family_face(scope: &mut v8::PinScope<'_, '_>, cid: i32, family: &str, styling: Styling, in_pass: bool) -> Result<Resolved, Terminated> {
    crate::font_faces::hand(scope, cid);
    if let Some(&(known, tentative)) = realm(scope, cid).family_faces.get(family).and_then(|by_styling| by_styling.get(&styling)) {
        if in_pass || !tentative {
            return Ok(known);
        }
    }
    let Some(host) = page_host(scope) else { return Ok((-1, [None; 3])) };
    let host = &Host { in_pass, ..host };
    let faces = realm(scope, cid).font_faces.clone();
    // (…a face no character has asked for yet whose file is there already — the host's font cache's — which is measured
    // with as soon as a character asks for it, its ask settling it after the pass: `known`)
    let known = |scope: &mut v8::PinScope<'_, '_>, k: usize| {
        let f = &faces[k];
        crate::font_files::known_file(scope, cid, f.file.as_deref(), &f.sources, f.referrer.as_deref(), f.usable_for, host.subresources)
    };
    // (…the stack's own face, its first available font where that is one of its faces and has a file — one scoped by a
    // range loaded only as a character asks for it, as the split's other faces are: §4.5, "must not download or use the
    // font for codepoints outside this set", Chrome `g1`, `g3`; Firefox loads it as the line's font. Until then the
    // stack's lines are laid out by its system face — or, its file there already, by it, tentatively: kept where a
    // character of the pass asks for it, refused and the pass laid out again where none does (`fontFacesWanted`). An ask
    // of no pass's — the style engine's metrics, a canvas's text — asks for it outright (`Host::in_pass`).)
    // (…a family of no faces before its own face answered by whether it is installed: `installed_before`)
    let installed = installed_before(&faces, family, styling);
    let unasked = |arena: &crate::dom::RealmArena, k: usize| arena.face_files.get(k).is_none_or(Option::is_none);
    let mut tentative = false;
    let own = match crate::font_faces::first_available(&faces, family, styling, |f, quoted| installed.iter().any(|(i, q)| i == f && *q == quoted)) {
        Some(k) if !host.in_pass || faces[k].ranges.is_none() || !unasked(realm(scope, cid), k) => indexed_file(scope, cid, k, host)?.file().map(|path| (k, path)),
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
    let own_face = own.as_ref().map(|&(k, _)| k);
    // The faces a run's characters pick from, family by family of the list (CSS Fonts 4 §5): each `@font-face` of a family
    // that has some, best match first, each character the FIRST whose range covers it and that has a glyph for it — so a
    // `size-adjust` face scoped to A–Z reshapes only those glyphs, and a face that lacks one passes it to the next family —
    // and the installed face of a family of none; the standard font the last: Chrome never renders a code point through a face
    // that excludes it. A face other than the stack's own that no character has
    // asked for yet is loaded only once one does: one whose `unicode-range` covers none of the text ("if the
    // unicode-range of a font face does not cover any of the characters … it is not downloaded", Chrome and Firefox
    // csim-bench font7 `f10`, `u2`), and one of a family after the first available font's that no character falls back
    // to (§4.8.1, fonts "only downloaded when used"; Chrome and Firefox leave `Arial, W` `unloaded` under ASCII text and
    // load it for a character Arial lacks, csim-bench hv12 `p2`) — a member of the split that asks as it is measured.
    let mut candidates: Vec<Candidate> = Vec::new();
    for (name, quoted) in crate::font_faces::family_list(family) {
        let picked = crate::font_faces::family_match(&faces, &name, styling, own_face);
        if picked.is_empty() {
            let face = crate::system_fonts::family(&name, quoted, styling).filter(|p| crate::font::register_path(p) >= 0);
            if let Some(path) = face.filter(|p| !candidates.iter().any(|(k, c, _)| k.is_none() && c.as_ref() == Some(p))) {
                candidates.push((None, Some(path), false));
            }
            continue;
        }
        for k in picked {
            if (Some(k) != own_face && unasked(realm(scope, cid), k)) || (Some(k) == own_face && tentative) {
                candidates.push((Some(k), known(scope, k)?, true));
                continue;
            }
            let Some(path) = indexed_file(scope, cid, k, host)?.file() else { continue };
            candidates.push((Some(k), Some(path), false));
        }
    }
    // (…a character none of them sets asked of the standard font before the system, as Chrome and Firefox ask it: the Hebrew
    // of a CJK family is Times New Roman's, whatever face fontconfig answers first)
    if let Some(path) = crate::system_fonts::standard(styling).filter(|p| crate::font::register_path(p) >= 0) {
        if !candidates.iter().any(|(k, c, _)| k.is_none() && c.as_ref() == Some(&path)) {
            candidates.push((None, Some(path), false));
        }
    }
    // (…the stack's own face: its first available font — else, while that one's download is under way or where it has
    // none, the first face of the list there to lay a line out by, as text is laid out with the fallback through a face's
    // block and swap periods)
    let own_at = candidates.iter().position(|&(k, ref path, asks)| match own_face {
        Some(own) => k == Some(own),
        None => path.is_some() && !asks && k.is_none_or(|k| faces[k].covers(0x20)),
    });
    let own_face = own_at.and_then(|at| candidates[at].0);
    let overrides = own_face.map_or([None; 3], |k| faces[k].overrides);
    let handle = match own_at {
        None => -1,
        Some(at) if candidates.len() > 1 => stack_handle((cid, realm(scope, cid).face_list_gen), &faces, styling, at, &candidates),
        Some(at) => {
            let h = candidates[at].1.as_deref().map_or(-1, crate::font::register_path);
            own_face.map_or(h, |k| faces[k].set(h, styling))
        }
    };
    let resolved = (handle, overrides);
    realm(scope, cid).family_faces.entry(family.to_owned()).or_default().insert(styling, (resolved, tentative));
    Ok(resolved)
}

// The families of the stack `family` that `font_faces::first_available` asks about (`unknown_families`) that are installed
// — none asked where the realm has no faces.
fn installed_before(faces: &[crate::font_faces::FaceRecord], family: &str, styling: Styling) -> Vec<(String, bool)> {
    if faces.is_empty() {
        return Vec::new();
    }
    crate::font_faces::unknown_families(faces, family, styling).into_iter().filter(|(name, quoted)| crate::font_files::installed(name, *quoted, styling)).collect()
}

// A split registered as one face: each candidate its own registered face — a downloaded one as its rule sets it for
// `styling` (font_faces.rs `set`) — in pick order with its `@font-face` metric overrides (its vertical metrics raise the
// line a run's characters select it on, font.rs `run_vmax`) and its ranges. The candidate at `own` is the stack's primary
// — what a character no candidate sets is measured by, and what a `ch` is (style_fonts.rs). -1 where any candidate has no
// file native reads. A candidate one no character has asked for (`asks`) is a member that asks as one does
// (`StackMember::wanted`, of the realm and the generation of its face list `list`), measured past where it has no file yet
// (`None`).
type Candidate = (Option<usize>, Option<String>, bool);
fn stack_handle(list: (i32, u32), faces: &[crate::font_faces::FaceRecord], styling: Styling, own: usize, candidates: &[Candidate]) -> i32 {
    let mut primary = -1;
    let mut members = Vec::new();
    for (at, (k, path, asks)) in candidates.iter().enumerate() {
        let face = k.map(|k| &faces[k]);
        let ranges = face.and_then(|f| f.ranges.clone());
        let wanted = k.filter(|_| *asks).map(|k| (list.0, list.1, k));
        let Some(path) = path else {
            members.push(crate::font::StackMember { ranges, handle: -1, vertical: None, wanted });
            continue;
        };
        let h = crate::font::register_path(path);
        let h = face.map_or(h, |f| f.set(h, styling));
        if h < 0 {
            return -1;
        }
        if at == own {
            primary = h;
        }
        let overrides = face.map_or([None; 3], |f| f.overrides);
        let vertical = crate::font::with_font(h, |fm| fm.vertical(overrides)).flatten();
        members.push(crate::font::StackMember { ranges, handle: h, vertical, wanted });
    }
    crate::font::register_stack(primary, own, members)
}

// The faces native asked for — the Rust walk's (`in_pass`), or the style engine's font metrics' — each resolved
// (`family_face`) and learnt (walk_ops.rs `learn_face`). A face that sets no letters — a colour emoji font
// (`font-family: emoji`) — sets what it maps and FALLS BACK for the rest to the rest of the stack from its next family that
// does measure, else the user agent's default font, serif (font.rs `register_fallback`: Chrome and Firefox set `emoji,
// monospace` in monospace, `emoji` alone in serif, around the emoji face's space and on its line box). One no native file
// can read is learnt as that fallback outright. The walk lays it out with either rather than declining the page.
pub(crate) fn teach(scope: &mut v8::PinScope<'_, '_>, cid: i32, wanted: &[crate::walk::FaceKey], in_pass: bool) -> Result<(), Terminated> {
    for &(ref family, styling) in wanted {
        let face = measured(family, &mut |family| family_face(scope, cid, family, styling, in_pass))?;
        crate::walk_ops::learn_face(scope, cid, family.clone(), styling, face);
    }
    Ok(())
}
// …the face the stack `family` is measured with, `face_of` a stack the face it takes: its own where that measures, else that one
// setting what it maps and the rest of the stack's (itself so measured, `serif` past the last family) the rest — or the rest's
// outright, where its own reads no file.
fn measured<E>(family: &str, face_of: &mut dyn FnMut(&str) -> Result<Resolved, E>) -> Result<Resolved, E> {
    let face = face_of(family)?;
    if measures(face) || family == "serif" {
        return Ok(face);
    }
    let families = crate::font_faces::serialized_family_list(family);
    let rest = if families.len() > 1 { families[1..].join(", ") } else { "serif".to_owned() };
    let fallback = measured(&rest, face_of)?;
    if !measures(fallback) {
        return Ok(face);
    }
    let composite = crate::font::register_fallback(face.0, fallback.0);
    Ok(if measures((composite, face.1)) { (composite, face.1) } else { fallback })
}
// …in a document no realm holds, an SVG image's (svg_image.rs), of the `@font-face`s `faces`, each with the file it is read from
// where it has one: those of each of its families, or the system's, and the standard font past them.
pub(crate) fn apart_face(faces: &[crate::font_faces::FaceRecord], files: &[Option<String>], family: &str, styling: Styling) -> Resolved {
    let measured = measured(family, &mut |family| {
        let installed = installed_before(faces, family, styling);
        let own = crate::font_faces::first_available(faces, family, styling, |f, quoted| installed.iter().any(|(i, q)| i == f && *q == quoted)).filter(|&k| files[k].is_some());
        let mut candidates: Vec<Candidate> = Vec::new();
        let mut add = |k: Option<usize>, path: Option<String>| {
            if let Some(path) = path.filter(|p| crate::font::register_path(p) >= 0) {
                let candidate = (k, Some(path), false);
                if !candidates.contains(&candidate) {
                    candidates.push(candidate);
                }
            }
        };
        for (name, quoted) in crate::font_faces::family_list(family) {
            let picked = crate::font_faces::family_match(faces, &name, styling, own);
            if picked.is_empty() {
                add(None, crate::system_fonts::family(&name, quoted, styling));
            }
            picked.into_iter().for_each(|k| add(Some(k), files[k].clone()));
        }
        add(None, crate::system_fonts::standard(styling));
        let at = candidates.iter().position(|(k, ..)| if own.is_some() { *k == own } else { k.is_none_or(|k| faces[k].covers(0x20)) });
        let Some(at) = at else { return Ok((-1, [None; 3])) };
        let face = candidates[at].0.map(|k| &faces[k]);
        let handle = match &candidates[..] {
            [(_, path, _)] => {
                let handle = path.as_deref().map_or(-1, crate::font::register_path);
                face.map_or(handle, |face| face.set(handle, styling))
            }
            _ => stack_handle((-1, 0), faces, styling, at, &candidates),
        };
        Ok::<_, std::convert::Infallible>((handle, face.map_or([None; 3], |face| face.overrides)))
    });
    let Ok(face) = measured;
    face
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

// What `ask` answers of realm `cid`, asked again once a face it went without — an `<svg>`'s text's, one its lengths are in
// units of (svg_lengths.rs) — is told (`teach_style_faces`), and once more for each it got to by that.
pub(crate) fn with_style_faces<R>(scope: &mut v8::PinScope<'_, '_>, cid: i32, ask: impl Fn(&mut v8::PinScope<'_, '_>) -> R) -> R {
    let mut told = Vec::new();
    loop {
        let answer = ask(scope);
        let missing = dom(scope).arena.enter_known(cid).map_or_else(Vec::new, |arena| arena.faces.with(|faces| faces.metrics_missing().to_vec()));
        if missing.iter().all(|key| told.contains(key)) || !teach_style_faces(scope, cid) {
            return answer;
        }
        told.extend(missing);
    }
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

// The handle of the face `family` takes at `styling` in realm `cid` (`family_face`) — what a canvas's text op shapes with,
// asked on every one (canvas_state.rs `canvasFontFace`) — the realm's sheets handed its engine first, as a style read has
// them (sheet_feed.rs `fresh`). It asks for a stack's own face.
pub(crate) fn handle(scope: &mut v8::PinScope<'_, '_>, cid: i32, family: &str, styling: Styling) -> i32 {
    if let Some(host) = page_host(scope) {
        if crate::sheet_feed::fresh(scope, cid, host.subresources).is_err() {
            return -1;
        }
    }
    family_face(scope, cid, family, styling, false).map_or(-1, |(handle, _)| handle)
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
    let cid = realm_id(scope);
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
    let cid = realm_id(scope);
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
    arena.note_felt();
    for k in reading {
        if indexed_file(scope, cid, k, &host).is_err() {
            return;
        }
    }
    let mut settled: Vec<v8::Local<v8::Value>> = Vec::new();
    for (face, state) in landed.waiters {
        let (face, state) = (v8::Local::new(scope, face), v8::Local::new(scope, state));
        let Some((file, sources, referrer)) = crate::font_face_state::load_inputs(scope, state.into()) else { continue };
        let Ok(got) = face_file(scope, cid, file.as_deref(), &sources, referrer.as_deref(), f64::INFINITY, host.subresources, Some((face, state))) else { return };
        if let FaceFile::Settled { loaded, .. } = got {
            settled.push(face.into());
            settled.push(v8::Boolean::new(scope, loaded).into());
        }
    }
    crate::font_files::landed(scope, cid);
    rv.set(v8::Array::new_with_elements(scope, &settled).into());
}

// __dom.fontFacesWanted() -> whether what was laid out is to be laid out again (`faces_wanted`): asked at each rendering
// update and as a canvas's text is measured or drawn — what a layout pass asks itself (walk_ops.rs `walk_pass`).
fn font_faces_wanted(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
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
        arena.note_felt();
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

// __dom.fontFetchesAbort(subresources) -> the numbers of the realm's downloads under way, cancelled by its document's abort
// (HTML "abort a document": "cancel any instances of the fetch algorithm"): each to land at once as a network error, its
// faces failed — in a task, as their load's completion is (Firefox `st1`: `loading` after `stop()`, `error` a task later;
// Chrome errors them as it stops) — bridge.entry.js `wakeFontLands`.
fn font_fetches_abort(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let cid = realm_id(scope);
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
fn fonts_declared(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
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
    let cid = realm_id(scope);
    let kept = v8::Global::new(scope, state);
    realm(scope, cid).font_set = Some(kept);
}

// __dom.teachStyleFaces() — the faces the realm's style engine computed a font metric without told (`teach_style_faces`):
// another realm's engine asking of this one's, which only this realm's bindings fetch and settle faces for (canvas_state.rs
// `font_base`).
fn teach_style_faces_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    teach_style_faces(scope, cid);
}
