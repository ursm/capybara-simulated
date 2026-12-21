// The Unicode Bidirectional Algorithm (UAX #9) as a text block's lines take it (CSS Writing Modes 3 §2): the block's runs
// read as ONE bidi text — its paragraphs ended by its forced breaks, each inline box's `unicode-bidi` the explicit
// formatting characters CSS maps it to (§2.4.2), an atomic inline an object replacement character — whose characters are
// given their embedding levels (`Levels`), and each LINE, broken in logical order, then put in visual order by the
// reordering rules L1–L2 (`LineOrder`). Glyph shaping is no part of it: every piece is measured as it is in an ltr line,
// and only where it goes on its line changes.
//
// A block none of whose text can be right-to-left — no R, AL or AN character, no right-to-left formatting character — in
// an ltr block with no rtl box that embeds or isolates has every level 0 and is in visual order as it stands, so
// `needed` says so up front and the line layout does none of this (rule 3: an ASCII page pays a scan of its text).

use crate::layout::{Run, RunText, RUN_ATOMIC, RUN_BR, RUN_CLOSE, RUN_OOF, RUN_OPEN, RUN_TEXT};
use unicode_bidi::{BidiClass, BidiDataSource, BidiInfo, Level};

// An inline box's `unicode-bidi` (`InlineBox::unicode_bidi`): the explicit formatting characters around its content
// (CSS Writing Modes 3 §2.4.2) — none, an embedding, an isolate, an override, an isolate holding an override, an isolate
// whose direction is its content's first strong character's.
pub(crate) const BIDI_NORMAL: u8 = 0;
pub(crate) const BIDI_EMBED: u8 = 1;
pub(crate) const BIDI_ISOLATE: u8 = 2;
pub(crate) const BIDI_OVERRIDE: u8 = 3;
pub(crate) const BIDI_ISOLATE_OVERRIDE: u8 = 4;
pub(crate) const BIDI_PLAINTEXT: u8 = 5;

// The Bidi_Class of a character as ICU4X's tables have it — the ones `dir=auto` reads (`unicode::first_strong_direction`),
// so a paragraph's direction and its characters' levels come from one Unicode version.
pub(crate) struct Classes;
impl BidiDataSource for Classes {
    fn bidi_class(&self, c: char) -> BidiClass {
        use icu_properties::props::BidiClass as C;
        match icu_properties::CodePointMapData::<C>::new().get(c) {
            C::RightToLeft => BidiClass::R,
            C::EuropeanNumber => BidiClass::EN,
            C::EuropeanSeparator => BidiClass::ES,
            C::EuropeanTerminator => BidiClass::ET,
            C::ArabicNumber => BidiClass::AN,
            C::CommonSeparator => BidiClass::CS,
            C::ParagraphSeparator => BidiClass::B,
            C::SegmentSeparator => BidiClass::S,
            C::WhiteSpace => BidiClass::WS,
            C::OtherNeutral => BidiClass::ON,
            C::LeftToRightEmbedding => BidiClass::LRE,
            C::LeftToRightOverride => BidiClass::LRO,
            C::ArabicLetter => BidiClass::AL,
            C::RightToLeftEmbedding => BidiClass::RLE,
            C::RightToLeftOverride => BidiClass::RLO,
            C::PopDirectionalFormat => BidiClass::PDF,
            C::NonspacingMark => BidiClass::NSM,
            C::BoundaryNeutral => BidiClass::BN,
            C::FirstStrongIsolate => BidiClass::FSI,
            C::LeftToRightIsolate => BidiClass::LRI,
            C::RightToLeftIsolate => BidiClass::RLI,
            C::PopDirectionalIsolate => BidiClass::PDI,
            _ => BidiClass::L,
        }
    }
}
pub(crate) fn bidi_class(c: char) -> BidiClass {
    Classes.bidi_class(c)
}

// Whether a UTF-16 unit may begin a character that makes text right-to-left: the blocks every R, AL and AN character is
// in (Hebrew through Arabic Extended, the presentation forms, the supplementary right-to-left scripts' surrogates) and the
// right-to-left formatting characters. A filter, not an answer — `rtl_text` asks the class of what it lets through — so an
// ASCII or CJK text costs one comparison a unit.
fn may_be_rtl(u: u16) -> bool {
    matches!(u, 0x0590..=0x08FF | 0xFB1D..=0xFEFE | 0x200F | 0x202B | 0x202E | 0x2067 | 0xD802..=0xD803 | 0xD83A..=0xD83B)
}
// …and whether the text holds such a character.
pub(crate) fn rtl_text(text: &[u16]) -> bool {
    let mut i = 0;
    while i < text.len() {
        if may_be_rtl(text[i]) {
            let c = char::decode_utf16(text[i..].iter().copied()).next().and_then(Result::ok);
            if c.is_some_and(|c| matches!(bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::AN | BidiClass::RLE | BidiClass::RLO | BidiClass::RLI)) {
                return true;
            }
        }
        i += 1;
    }
    false
}

// Whether a block's lines need reordering at all: its paragraphs are right-to-left or find their own direction, an
// inline box in it embeds or isolates right-to-left, or its text can be right-to-left (`rtl_text`). `boxes` answers an
// inline box's `unicode-bidi` and whether its `direction` is rtl, by its inline table index.
pub(crate) fn needed(runs: &[Run], texts: &[RunText], rtl: bool, plaintext: bool, boxes: &dyn Fn(usize) -> (u8, bool)) -> bool {
    rtl || plaintext
        || runs.iter().zip(texts).any(|(run, text)| match run.kind {
            RUN_TEXT => text.as_deref().is_some_and(rtl_text),
            RUN_OPEN => {
                let (code, rtl) = boxes(run.font as usize);
                rtl && code != BIDI_NORMAL
            }
            _ => false,
        })
}

// The embedding level of everything in a block's run stream (UAX #9 X1–I2): of each TEXT run's characters, by UTF-16
// unit; of each ATOMIC, the object replacement character it is read as; and of each inline box, the level its content is
// embedded at — the one its edges take, which reorder with its content (a box that neither embeds nor isolates, the level
// around it). And of the characters either side of a stretch of them (`around`): the white space a line puts between two
// things it placed is at the level of the character that follows the first, as the stream resolved it.
pub(crate) struct Levels {
    // The stream as one string, each byte's level and class, and where each run's units — an atomic's character, a box's
    // opening — start in it.
    text: String,
    levels: Vec<u8>,
    classes: Vec<BidiClass>,
    units: Vec<Vec<u32>>,
    // …each inline box's edges, by its OPEN and CLOSE runs (`Levels::edge`); where a box ISOLATES its content, the
    // isolate initiator and the PDI that stand for them; and each paragraph's: (its first byte, its level).
    edges: Vec<Option<(u8, bool)>>,
    isolates: Vec<Option<u32>>,
    paragraphs: Vec<(usize, u8)>,
}

// The explicit formatting characters an inline box's `unicode-bidi` opens and closes its content with (CSS Writing
// Modes 3 §2.4.2: `isolate-override` is an isolate holding an override, `plaintext` an FSI isolate).
fn opening(code: u8, rtl: bool) -> &'static str {
    match (code, rtl) {
        (BIDI_EMBED, false) => "\u{202A}",
        (BIDI_EMBED, true) => "\u{202B}",
        (BIDI_ISOLATE, false) => "\u{2066}",
        (BIDI_ISOLATE, true) => "\u{2067}",
        (BIDI_OVERRIDE, false) => "\u{202D}",
        (BIDI_OVERRIDE, true) => "\u{202E}",
        (BIDI_ISOLATE_OVERRIDE, false) => "\u{2066}\u{202D}",
        (BIDI_ISOLATE_OVERRIDE, true) => "\u{2067}\u{202E}",
        (BIDI_PLAINTEXT, _) => "\u{2068}",
        _ => "",
    }
}
fn closing(code: u8) -> &'static str {
    match code {
        BIDI_EMBED | BIDI_OVERRIDE => "\u{202C}",
        BIDI_ISOLATE | BIDI_PLAINTEXT => "\u{2069}",
        BIDI_ISOLATE_OVERRIDE => "\u{202C}\u{2069}",
        _ => "",
    }
}

impl Levels {
    pub(crate) fn new(runs: &[Run], texts: &[RunText], rtl: bool, plaintext: bool, boxes: &dyn Fn(usize) -> (u8, bool)) -> Levels {
        // The stream as one string, and where in it each run's units (an atomic's character, a box's opening) are.
        // A forced break — a `<br>`, a newline its run keeps — is a paragraph separator, and an inline box open across
        // one is closed before it and opened again after (§2.4.1: its embedding does not reach into the next
        // paragraph, its content there does); a newline white space collapses is a space.
        let mut s = String::new();
        let mut at: Vec<Vec<u32>> = vec![Vec::new(); runs.len()];
        let mut isolates: Vec<Option<u32>> = vec![None; runs.len()];
        // (…and where in it each box's CLOSE run is, before what it closes with)
        let mut closes: Vec<u32> = vec![0; runs.len()];
        let mut open: Vec<(u8, bool)> = Vec::new();
        let isolating = |code: u8| matches!(code, BIDI_ISOLATE | BIDI_ISOLATE_OVERRIDE | BIDI_PLAINTEXT);
        let separate = |s: &mut String, open: &[(u8, bool)], sep: char| {
            for &(code, _) in open.iter().rev() {
                s.push_str(closing(code));
            }
            s.push(sep);
            for &(code, rtl) in open {
                s.push_str(opening(code, rtl));
            }
        };
        for (ri, run) in runs.iter().enumerate() {
            match run.kind {
                RUN_TEXT => {
                    let Some(text) = texts[ri].as_deref() else { continue };
                    let keeps_newlines = matches!(run.ws_mode, 2..=5);
                    let mut units = Vec::with_capacity(text.len());
                    for c in char::decode_utf16(text.iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)) {
                        units.push(s.len() as u32);
                        if c.len_utf16() == 2 {
                            units.push(s.len() as u32);
                        }
                        match c {
                            '\n' if keeps_newlines => separate(&mut s, &open, '\n'),
                            '\n' => s.push(' '),
                            c => s.push(c),
                        }
                    }
                    at[ri] = units;
                }
                RUN_OPEN => {
                    let (code, rtl) = boxes(run.font as usize);
                    at[ri] = vec![s.len() as u32];
                    isolates[ri] = isolating(code).then_some(s.len() as u32);
                    s.push_str(opening(code, rtl));
                    open.push((code, rtl));
                }
                RUN_CLOSE => {
                    closes[ri] = s.len() as u32;
                    if let Some((code, _)) = open.pop() {
                        s.push_str(closing(code));
                        isolates[ri] = isolating(code).then(|| (s.len() - '\u{2069}'.len_utf8()) as u32);
                    }
                }
                // (…an atomic, and an out-of-flow box's static position on the line, an object replacement character: a
                // neutral the text beside it resolves, Chrome's — Firefox reads it as nothing)
                RUN_ATOMIC => {
                    at[ri] = vec![s.len() as u32];
                    s.push('\u{FFFC}');
                }
                RUN_OOF if !run.block_level => {
                    at[ri] = vec![s.len() as u32];
                    s.push('\u{FFFC}');
                }
                RUN_BR => separate(&mut s, &open, '\u{2029}'),
                _ => {}
            }
        }
        let base = (!plaintext).then(|| if rtl { Level::rtl() } else { Level::ltr() });
        let info = BidiInfo::new_with_data_source(&Classes, &s, base);
        let paragraphs: Vec<(usize, u8)> = info.paragraphs.iter().map(|p| (p.range.start, p.level.number())).collect();
        let paragraph_at = |b: usize| paragraphs.iter().rev().find(|p| p.0 <= b).map_or(0, |p| p.1);
        let levels: Vec<u8> = info.levels.iter().map(|l| l.number()).collect();
        let classes = info.original_classes;
        // Each box's edges. One that embeds or isolates its content is at its content's level: the least greater level of its
        // direction than the one around it — its paragraph's, or the box around it's (X2–X5c; an FSI's direction its
        // content's first strong character's). One that does neither is no boundary in the text at all, and each of its
        // edges goes with the content it touches — at the level of the first character after its opening, of the last
        // before its close.
        let kept = |b: usize| !matches!(classes[b], BidiClass::LRE | BidiClass::RLE | BidiClass::LRO | BidiClass::RLO | BidiClass::PDF | BidiClass::BN);
        let after = |b: usize| s[b..].char_indices().map(|(o, _)| b + o).find(|&b| kept(b)).map(|b| levels[b]);
        let before = |b: usize| s[..b].char_indices().rev().map(|(b, _)| b).find(|&b| kept(b)).map(|b| levels[b]);
        let mut nested: Vec<(u8, bool, bool)> = Vec::new();
        let mut edges: Vec<Option<(u8, bool)>> = vec![None; runs.len()];
        for (ri, run) in runs.iter().enumerate() {
            match run.kind {
                RUN_OPEN => {
                    let b = at[ri][0] as usize;
                    let around = nested.last().map_or_else(|| paragraph_at(b), |n| n.0);
                    let (code, rtl) = boxes(run.font as usize);
                    let rtl = if code == BIDI_PLAINTEXT { first_strong_rtl(&s, &classes, b + opening(code, rtl).len()) } else { rtl };
                    let normal = code == BIDI_NORMAL;
                    let own = if normal { around } else { (around + 1 + u8::from((around % 2 == 1) == rtl)).min(125) };
                    let level = if normal { after(b).unwrap_or(own) } else { own };
                    // (…its opening edges its physical left ones where they are at an even level, its right ones at an odd
                    // one, and its closing edges the others: `InlineBox::oriented`)
                    let mirrored = level % 2 == 1;
                    nested.push((own, normal, mirrored));
                    edges[ri] = Some((level, mirrored));
                }
                RUN_CLOSE => {
                    if let Some((own, normal, mirrored)) = nested.pop() {
                        let level = if normal { before(closes[ri] as usize).unwrap_or(own) } else { own };
                        edges[ri] = Some((level, mirrored));
                    }
                }
                _ => {}
            }
        }
        Levels { text: s, levels, classes, units: at, edges, isolates, paragraphs }
    }

    // The level of unit `at` of run `ri` (an atomic's at 0).
    pub(crate) fn of(&self, ri: usize, at: usize) -> u8 {
        self.units.get(ri).and_then(|u| u.get(at).or(u.last())).map_or(0, |&b| self.levels[b as usize])
    }
    // …an inline box's edge's, by its OPEN or CLOSE run — the level it reorders at — and whether the box's opening edges are
    // its physical RIGHT ones: what an edge at an odd level is, which a line puts on the right of the content after it
    // (CSS Writing Modes 3 §2.4.3: the edge on the content's side it is at).
    pub(crate) fn edge(&self, ri: usize) -> (u8, bool) {
        self.edges.get(ri).copied().flatten().unwrap_or((0, false))
    }
    // …and, by its OPEN or CLOSE run, the level the isolate initiator or the PDI that stands for that edge of an isolating
    // box resolved to (W1–I2: a neutral like any other, which an R before it and a number after it make R) — None for a
    // box that does not isolate.
    pub(crate) fn of_isolate(&self, ri: usize) -> Option<u8> {
        self.isolates.get(ri).copied().flatten().map(|b| self.levels[b as usize])
    }
    // …and the levels of the characters either side of units `start..end` of run `ri` — the first before it and the first
    // after it that the explicit embeddings did not remove (X9), its paragraph's where there is none.
    pub(crate) fn around(&self, ri: usize, start: usize, end: usize) -> (u8, u8) {
        let Some(units) = self.units.get(ri).filter(|u| !u.is_empty()) else { return (0, 0) };
        let from = units[start.min(units.len() - 1)] as usize;
        let last = units[end.saturating_sub(1).min(units.len() - 1)] as usize;
        let past = last + self.text[last..].chars().next().map_or(0, char::len_utf8);
        let kept = |&(b, _): &(usize, char)| !matches!(self.classes[b], BidiClass::LRE | BidiClass::RLE | BidiClass::LRO | BidiClass::RLO | BidiClass::PDF | BidiClass::BN);
        let before = self.text[..from].char_indices().rev().find(kept).map(|(b, _)| self.levels[b]);
        let after = self.text[past..].char_indices().map(|(b, c)| (past + b, c)).find(kept).map(|(b, _)| self.levels[b]);
        let paragraph = |b: usize| self.paragraphs.iter().rev().find(|p| p.0 <= b).map_or(0, |p| p.1);
        (before.unwrap_or_else(|| paragraph(from)), after.unwrap_or_else(|| paragraph(last)))
    }
    // Units `start..end` of run `ri` as the stretches of one level each: (start, end, level).
    pub(crate) fn stretches(&self, ri: usize, start: usize, end: usize) -> Vec<(usize, usize, u8)> {
        let mut out: Vec<(usize, usize, u8)> = Vec::new();
        for i in start..end {
            let level = self.of(ri, i);
            match out.last_mut() {
                Some(last) if last.2 == level => last.1 = i + 1,
                _ => out.push((i, i + 1, level)),
            }
        }
        out
    }
}

// The direction of the first strong character from byte `from` of `s` on, the isolates it holds skipped, up to the PDI
// that ends the isolate it starts in or the end of its paragraph: right-to-left where it is R or AL, else left-to-right
// (X5c, P2–P3).
fn first_strong_rtl(s: &str, classes: &[BidiClass], from: usize) -> bool {
    let mut depth = 0usize;
    for (b, _) in s[from.min(s.len())..].char_indices() {
        match classes[from + b] {
            BidiClass::LRI | BidiClass::RLI | BidiClass::FSI => depth += 1,
            BidiClass::PDI if depth == 0 => return false,
            BidiClass::PDI => depth -= 1,
            BidiClass::B => return false,
            BidiClass::L if depth == 0 => return false,
            BidiClass::R | BidiClass::AL if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

// One thing a line placed, `[at, to)` along it in logical order, at its bidi level: a stretch of its text or an atomic —
// with the levels of the characters either side of it in the stream (`Levels::around`), which the white space the line
// puts beside it takes — or an inline box's EDGE, which goes where its level puts it but belongs to no run of its own
// (`LineOrder::interval`).
#[derive(Clone, Copy)]
pub(crate) struct Placed {
    pub(crate) at: f64,
    pub(crate) to: f64,
    pub(crate) level: u8,
    pub(crate) edge: bool,
    pub(crate) before: u8,
    pub(crate) after: u8,
}

// One LINE in visual order (UAX #9 L1–L2). What the line placed, in the order it placed it (`Placed`), and what lies between
// those — its white space — at the level the stream resolved the character after the last of them to (or before the first,
// at the line's start), and the paragraph's where nothing follows it on the line (L1: trailing white space). The levels then
// reverse every maximal stretch at or above each level from the highest down to the lowest odd one (L2), and each piece is
// laid down from the line's start in the order that leaves: one at an odd level reads right to left inside its own extent
// too.
pub(crate) struct LineOrder {
    // Every stretch, white space included, in logical order — and where it starts once reordered.
    segs: Vec<(Placed, f64)>,
    origin: f64,
    end: f64,
    rtl: bool,
}

const SEG_EPS: f64 = 1e-6;

impl LineOrder {
    // The line from `origin` to `end`, its paragraph right-to-left where `rtl` says, and what it placed (`items`).
    pub(crate) fn new(items: &[Placed], origin: f64, end: f64, rtl: bool) -> LineOrder {
        let para = u8::from(rtl);
        let mut segs: Vec<(Placed, bool)> = Vec::with_capacity(items.len() * 2 + 1);
        let neutral = |at: f64, to: f64| (Placed { at, to, level: para, edge: false, before: para, after: para }, true);
        let mut pen = origin;
        for p in items {
            let (at, to) = (p.at.max(origin).min(end), p.to.max(origin).min(end));
            if at > pen + SEG_EPS {
                segs.push(neutral(pen, at));
            }
            // (…a zero-width EDGE kept: an isolating box's initiator or PDI, which places nothing but ends a run)
            if to > at || p.edge {
                segs.push((Placed { at: at.max(pen), to: to.max(pen), ..*p }, false));
            }
            pen = pen.max(to);
        }
        if end > pen + SEG_EPS {
            segs.push(neutral(pen, end));
        }
        let levels: Vec<Level> = (0..segs.len())
            .map(|k| {
                let level = if segs[k].1 {
                    let placed = |s: &&(Placed, bool)| !s.1 && !s.0.edge;
                    match (segs[..k].iter().rev().find(placed), segs[k + 1..].iter().find(placed)) {
                        (_, None) => para,
                        (Some(before), Some(_)) => before.0.after,
                        (None, Some(after)) => after.0.before,
                    }
                } else {
                    segs[k].0.level
                };
                Level::new(level).unwrap_or_else(|_| Level::ltr())
            })
            .collect();
        let order = BidiInfo::reorder_visual(&levels);
        let mut starts = vec![0.0; segs.len()];
        let mut x = origin;
        for &k in &order {
            starts[k] = x;
            x += segs[k].0.to - segs[k].0.at;
        }
        let segs = segs.iter().zip(&levels).zip(starts).map(|((s, l), start)| (Placed { level: l.number(), ..s.0 }, start)).collect();
        LineOrder { segs, origin, end, rtl }
    }

    // Where the stretch `[lo, hi)` of the seg `p` that starts at `start` lies once reordered — read from its far side where
    // it reads right to left.
    fn mapped(p: &Placed, start: f64, lo: f64, hi: f64) -> [f64; 2] {
        if p.level % 2 == 1 {
            [start + (p.to - hi), start + (p.to - lo)]
        } else {
            [start + (lo - p.at), start + (hi - p.at)]
        }
    }
    // …and what lies off the line — its hanging white space — where it is in an ltr paragraph, turned round the line in an
    // rtl one, so it hangs off the left.
    fn off(&self, lo: f64, hi: f64) -> [f64; 2] {
        if self.rtl { [self.origin + self.end - hi, self.origin + self.end - lo] } else { [lo, hi] }
    }

    // Where the point `x` along the line in logical order is once it is reordered: in the stretch it starts (or the one it
    // ends, at the line's end).
    pub(crate) fn point(&self, x: f64) -> f64 {
        let seg = self.segs.iter().find(|s| x >= s.0.at - SEG_EPS && x < s.0.to - SEG_EPS).or(self.segs.last());
        match seg {
            Some((p, start)) if x >= self.origin - SEG_EPS && x <= self.end + SEG_EPS => {
                let x = x.clamp(p.at, p.to);
                Self::mapped(p, *start, x, x)[0]
            }
            _ => self.off(x, x)[0],
        }
    }

    // …and the stretch `[a, b)` of it, as the pieces it lies in once reordered: one for each run of one level it crosses, in
    // logical order — what an inline box holding it is a fragment for each of (CSS Writing Modes 3 §2.4.3; CSSOM View
    // lists a box's fragments in content order, as Firefox does: Chrome lists them left to right, and breaks a box at each
    // box inside it too). A run reads as one piece, its stretches adjacent in visual order, whichever way it reads; an
    // inline box's edge is part of the piece it touches, whatever its own level (both engines: an rtl box's padding beside
    // the ltr text it holds is one fragment with it).
    pub(crate) fn interval(&self, a: f64, b: f64) -> Vec<[f64; 2]> {
        let mut out: Vec<([f64; 2], Option<u8>)> = Vec::new();
        let touches = |p: &[f64; 2], q: &[f64; 2]| (p[1] - q[0]).abs() < SEG_EPS || (q[1] - p[0]).abs() < SEG_EPS;
        if b.min(self.origin) > a + SEG_EPS {
            out.push((self.off(a, b.min(self.origin)), None));
        }
        for (p, start) in &self.segs {
            let (lo, hi) = (a.max(p.at), b.min(p.to));
            if hi <= lo + SEG_EPS {
                continue;
            }
            let piece = Self::mapped(p, *start, lo, hi);
            let level = (!p.edge).then_some(p.level);
            match out.last_mut() {
                Some((last, run)) if (level.is_some() && *run == level) || ((level.is_none() || run.is_none()) && touches(last, &piece)) => {
                    *last = [last[0].min(piece[0]), last[1].max(piece[1])];
                    *run = run.or(level);
                }
                _ => out.push((piece, level)),
            }
        }
        if b > a.max(self.end) + SEG_EPS {
            out.push((self.off(a.max(self.end), b), None));
        }
        out.into_iter().map(|(p, _)| p).collect()
    }

    // …and where a zero-width thing at `level` that stands at `x` in logical order is once reordered: an out-of-flow box's
    // static position, the object replacement character it is in the line's text. Inside a stretch, where the stretch
    // puts it; between two, or at the line's end, wherever its own level puts it among them.
    pub(crate) fn marker(&self, x: f64, level: u8) -> f64 {
        if self.segs.iter().any(|(p, _)| x > p.at + SEG_EPS && x < p.to - SEG_EPS) {
            return self.point(x);
        }
        let k = self.segs.iter().take_while(|(p, _)| p.to <= x + SEG_EPS).count();
        let mut levels: Vec<Level> = self.segs.iter().map(|(p, _)| Level::new(p.level).unwrap_or_else(|_| Level::ltr())).collect();
        levels.insert(k, Level::new(level).unwrap_or_else(|_| Level::ltr()));
        let width = |i: usize| match i.cmp(&k) {
            std::cmp::Ordering::Less => self.segs[i].0.to - self.segs[i].0.at,
            std::cmp::Ordering::Equal => 0.0,
            std::cmp::Ordering::Greater => self.segs[i - 1].0.to - self.segs[i - 1].0.at,
        };
        let order = BidiInfo::reorder_visual(&levels);
        self.origin + order.iter().take_while(|&&i| i != k).map(|&i| width(i)).sum::<f64>()
    }

    // …and where a piece `[a, b)` of one stretch starts: its left edge once reordered.
    pub(crate) fn place(&self, a: f64, b: f64) -> f64 {
        self.interval(a, b).first().map_or_else(|| self.point(a), |p| p[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A stretch of text at `level`, the white space either side of it at `around` (the level the stream resolved it to).
    fn text(at: f64, to: f64, level: u8, around: u8) -> Placed {
        Placed { at, to, level, edge: false, before: around, after: around }
    }

    #[test]
    fn keeps_an_edge_with_the_run_it_touches() {
        // An rtl box's edges (level 1) around the ltr text it holds (level 2), in an rtl paragraph: one piece.
        let edge = |at: f64, to: f64| Placed { at, to, level: 1, edge: true, before: 1, after: 1 };
        let order = LineOrder::new(&[edge(0.0, 3.0), text(3.0, 6.0, 2, 1), edge(6.0, 16.0)], 0.0, 16.0, true);
        assert_eq!(order.interval(0.0, 16.0), vec![[0.0, 16.0]]);
        assert_eq!(order.place(3.0, 6.0), 10.0);
    }

    #[test]
    fn reverses_an_rtl_line_and_keeps_its_ltr_stretch_in_order() {
        // שלום abc עולם in an rtl paragraph: words at 0..4, 5..8, 9..13 (a unit each), the spaces between — neutrals between
        // R and L, at the paragraph's level.
        let order = LineOrder::new(&[text(0.0, 4.0, 1, 1), text(5.0, 8.0, 2, 1), text(9.0, 13.0, 1, 1)], 0.0, 13.0, true);
        assert_eq!(order.place(0.0, 4.0), 9.0);
        assert_eq!(order.place(5.0, 8.0), 5.0);
        assert_eq!(order.place(9.0, 13.0), 0.0);
        // (…the point at the start of the first word is its right edge)
        assert_eq!(order.point(0.0), 13.0);
        // (…and a box around the last two words a piece each — its two runs — in logical order)
        assert_eq!(order.interval(5.0, 13.0), vec![[5.0, 8.0], [0.0, 5.0]]);
    }

    #[test]
    fn splits_a_box_the_reordering_separates() {
        // abc DEF ghi in an ltr paragraph, where DEF is right-to-left and a box holds "c DE": once DEF reads right
        // to left, the box is "c " on the left and "DE" at the far end of DEF.
        let order = LineOrder::new(&[text(0.0, 3.0, 0, 0), text(4.0, 7.0, 1, 0), text(8.0, 11.0, 0, 0)], 0.0, 11.0, false);
        assert_eq!(order.interval(2.0, 6.0), vec![[2.0, 4.0], [5.0, 7.0]]);
    }

    #[test]
    fn levels_a_mixed_paragraph() {
        let texts: Vec<RunText> = vec![Some("abc \u{5d0}\u{5d1} 12".encode_utf16().collect::<Vec<u16>>().into())];
        let run = Run {
            kind: RUN_TEXT, font: 0, size: 16.0, ls: 0.0, ws: 0.0, line_height: 18.0, asc: 14.0, other_faces: None, metric: 0.0, ws_mode: 0, tab_px: 0.0, tab_min: 0.0,
            line_mode: 0, lands: false, plain: 0.0, isolated: false, block_level: false,
        };
        let levels = Levels::new(&[run], &texts, true, false, &|_| (BIDI_NORMAL, false));
        // (…the space between the Hebrew and the number a neutral between R and EN, which counts as R: level 1)
        assert_eq!(levels.stretches(0, 0, 9), vec![(0, 3, 2), (3, 7, 1), (7, 9, 2)]);
    }
}
