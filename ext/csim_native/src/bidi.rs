// The Unicode Bidirectional Algorithm (UAX #9) as a text block's lines take it (CSS Writing Modes 3 §2): the block's runs
// read as ONE bidi text — its paragraphs ended by its forced breaks, each inline box's `unicode-bidi` the explicit
// formatting characters CSS maps it to (§2.4.2), an atomic inline an object replacement character — whose characters are
// given their embedding levels (`Levels`), and each LINE, broken in logical order, then put in visual order by the
// reordering rules L1–L2 (`LineOrder`). Glyph shaping is no part of it: every piece is measured as it is in an ltr line,
// and only where it goes on its line changes.
//
// A block none of whose text can be right-to-left — no R, AL or AN character, no right-to-left formatting character — in
// an ltr block with no rtl box and no override has every level 0 and is in visual order as it stands, so `needed` says so
// up front and the line layout does none of this (rule 3: an ASCII page pays a scan of its text).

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
// …and whether a character is one (R, AL, AN, or a formatting character that embeds, overrides or isolates right to left):
// none below the Hebrew block.
pub(crate) fn rtl_char(c: char) -> bool {
    u32::from(c) >= 0x0590 && matches!(bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::AN | BidiClass::RLE | BidiClass::RLO | BidiClass::RLI)
}
// …and whether the text holds such a character.
pub(crate) fn rtl_text(text: &[u16]) -> bool {
    let mut i = 0;
    while i < text.len() {
        if may_be_rtl(text[i]) && char::decode_utf16(text[i..].iter().copied()).next().and_then(Result::ok).is_some_and(rtl_char) {
            return true;
        }
        i += 1;
    }
    false
}

// Whether a block's lines need reordering at all: its paragraphs are right-to-left or find their own direction, it
// overrides its content's direction (`code`, its own `unicode-bidi` — whose `embed` and `isolate` a block container, which
// the UA sheet gives most of them, already is: §2.4.1), an inline box in it is rtl, or its text can be right-to-left
// (`rtl_text`). `boxes` answers an inline box's `unicode-bidi` and whether its `direction` is rtl, by its
// inline table index.
pub(crate) fn needed(runs: &[Run], texts: &[RunText], rtl: bool, code: u8, boxes: &dyn Fn(usize) -> (u8, bool)) -> bool {
    rtl || matches!(code, BIDI_OVERRIDE | BIDI_ISOLATE_OVERRIDE | BIDI_PLAINTEXT)
        || runs.iter().zip(texts).any(|(run, text)| match run.kind {
            RUN_TEXT => text.as_deref().is_some_and(rtl_text),
            RUN_OPEN => boxes(run.font as usize).1,
            _ => false,
        })
}

// The embedding level of everything in a block's run stream (UAX #9 X1–I2, and L1's segment separators): of each TEXT
// run's characters, by UTF-16 unit; of each ATOMIC, the object replacement character it is read as. And of the characters
// either side of a stretch of them (`around`): the white space a line puts between two things it placed is at the level of
// the character that follows the first, as the stream resolved it.
pub(crate) struct Levels {
    // The stream as one string, each byte's level and class, and where each run's units — an atomic's character, a box's
    // opening — start in it.
    text: String,
    levels: Vec<u8>,
    classes: Vec<BidiClass>,
    units: Vec<Vec<u32>>,
    // …where a box ISOLATES its content, the isolate initiator and the PDI that stand for its edges, by its OPEN and CLOSE
    // runs; and each paragraph's: (its first byte, its level).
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
    // The levels of a block's stream: its paragraphs `rtl` or not, or — `code` plaintext — each its own first strong
    // character's direction; its content overridden to that direction where `code` overrides (§2.4.1: on a block container
    // `bidi-override` and `isolate-override` override its inline content, which is isolated already).
    pub(crate) fn new(runs: &[Run], texts: &[RunText], rtl: bool, code: u8, boxes: &dyn Fn(usize) -> (u8, bool)) -> Levels {
        // The stream as one string, and where in it each run's units (an atomic's character, a box's opening) are.
        // A forced break — a `<br>`, a newline its run keeps — is a paragraph separator, and an inline box open across
        // one is closed before it and opened again after (§2.4.1: its embedding does not reach into the next
        // paragraph, its content there does); a newline white space collapses is a space.
        let mut s = String::new();
        let mut at: Vec<Vec<u32>> = vec![Vec::new(); runs.len()];
        let mut isolates: Vec<Option<u32>> = vec![None; runs.len()];
        let mut open: Vec<(u8, bool)> = Vec::new();
        if matches!(code, BIDI_OVERRIDE | BIDI_ISOLATE_OVERRIDE) {
            open.push((BIDI_OVERRIDE, rtl));
            s.push_str(opening(BIDI_OVERRIDE, rtl));
        }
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
                    // (…white space as the run's `white-space` leaves it: a newline it collapses a space, and a tab too —
                    // only a preserved tab is a segment separator, UAX #9 L1)
                    let keeps_newlines = matches!(run.ws_mode, 2..=5);
                    let keeps_tabs = matches!(run.ws_mode, 2 | 3 | 5);
                    let mut units = Vec::with_capacity(text.len());
                    for c in char::decode_utf16(text.iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)) {
                        units.push(s.len() as u32);
                        if c.len_utf16() == 2 {
                            units.push(s.len() as u32);
                        }
                        match c {
                            '\n' if keeps_newlines => separate(&mut s, &open, '\n'),
                            '\n' => s.push(' '),
                            '\t' if !keeps_tabs => s.push(' '),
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
        let base = (code != BIDI_PLAINTEXT).then(|| if rtl { Level::rtl() } else { Level::ltr() });
        let info = BidiInfo::new_with_data_source(&Classes, &s, base);
        let paragraphs: Vec<(usize, u8)> = info.paragraphs.iter().map(|p| (p.range.start, p.level.number())).collect();
        let mut levels: Vec<u8> = info.levels.iter().map(|l| l.number()).collect();
        let classes = info.original_classes;
        // L1 on the stream as a whole, as no line can change it: a segment separator (a tab) and a paragraph separator at
        // their paragraph's level, and the white space and isolate formatting characters before them, the explicit
        // formatting characters X9 removed among them. (What white space ENDS a line is the line's to say: `LineOrder`.)
        let mut reset = false;
        for (b, c) in s.char_indices().rev() {
            match classes[b] {
                BidiClass::S | BidiClass::B => reset = true,
                BidiClass::WS | BidiClass::FSI | BidiClass::LRI | BidiClass::RLI | BidiClass::PDI => {}
                class if removed(class) => {}
                _ => reset = false,
            }
            if reset {
                let level = paragraph_of(&paragraphs, b);
                levels[b..b + c.len_utf8()].fill(level);
            }
        }
        Levels { text: s, levels, classes, units: at, isolates, paragraphs }
    }

    // The level of unit `at` of run `ri` (an atomic's at 0).
    pub(crate) fn of(&self, ri: usize, at: usize) -> u8 {
        self.units.get(ri).and_then(|u| u.get(at).or(u.last())).map_or(0, |&b| self.levels[b as usize])
    }
    // …and, by its OPEN or CLOSE run, the level the isolate initiator or the PDI that stands for that edge of an isolating
    // box resolved to (W1–I2: a neutral like any other, which an R before it and a number after it make R) — None for a
    // box that does not isolate.
    pub(crate) fn of_isolate(&self, ri: usize) -> Option<u8> {
        self.isolates.get(ri).copied().flatten().map(|b| self.levels[b as usize])
    }
    // …and the levels of the characters either side of units `start..end` of run `ri` — the first before it and the first
    // after it that are TEXT: not an explicit embedding X9 removed, nor the formatting character an isolating box's edge
    // stands as (`of_isolate`), which a line places apart; its paragraph's where there is none.
    pub(crate) fn around(&self, ri: usize, start: usize, end: usize) -> (u8, u8) {
        let Some(units) = self.units.get(ri).filter(|u| !u.is_empty()) else { return (0, 0) };
        let from = units[start.min(units.len() - 1)] as usize;
        let last = units[end.saturating_sub(1).min(units.len() - 1)] as usize;
        let past = last + self.text[last..].chars().next().map_or(0, char::len_utf8);
        let text = |&(b, _): &(usize, char)| !removed(self.classes[b]) && !matches!(self.classes[b], BidiClass::LRI | BidiClass::RLI | BidiClass::FSI | BidiClass::PDI);
        let before = self.text[..from].char_indices().rev().find(text).map(|(b, _)| self.levels[b]);
        let after = self.text[past..].char_indices().map(|(b, c)| (past + b, c)).find(text).map(|(b, _)| self.levels[b]);
        (before.unwrap_or_else(|| paragraph_of(&self.paragraphs, from)), after.unwrap_or_else(|| paragraph_of(&self.paragraphs, last)))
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

// Whether a character of `class` is one X9 removes: an embedding, an override, their PDF, a boundary neutral.
fn removed(class: BidiClass) -> bool {
    matches!(class, BidiClass::LRE | BidiClass::RLE | BidiClass::LRO | BidiClass::RLO | BidiClass::PDF | BidiClass::BN)
}
// The level of the paragraph byte `b` is in.
fn paragraph_of(paragraphs: &[(usize, u8)], b: usize) -> u8 {
    paragraphs.iter().rev().find(|p| p.0 <= b).map_or(0, |p| p.1)
}

// One thing a line placed, `[at, to)` along it in logical order: what it is (`Kind`), its bidi level — and, of a stretch
// of text or an atomic, the levels of the characters either side of it in the stream (`Levels::around`), which the white
// space the line puts beside it takes.
#[derive(Clone, Copy)]
pub(crate) struct Placed {
    pub(crate) at: f64,
    pub(crate) to: f64,
    pub(crate) level: u8,
    pub(crate) kind: Kind,
    pub(crate) before: u8,
    pub(crate) after: u8,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    // A stretch of text of one level, or an atomic.
    Text,
    // The isolate initiator or PDI an isolating box's edge stands as: nothing on the line, but a character at its own level,
    // which ends every run of a higher level there.
    Isolate,
    // An inline box's margin, border and padding on one side — `frag` its fragment table index, `opening` whether its
    // OPENING edge (its start side), `left` whether its physical left one. It is no character: it goes beside the box's
    // content, wherever the reordering puts that (`LineOrder::new`).
    Edge { frag: usize, opening: bool, left: bool },
}

// One LINE in visual order (UAX #9 L1–L2). What the line placed, in the order it placed it (`Placed`), and what lies between
// those — its white space — at the level the stream resolved the character after the last of them to (or before the first,
// at the line's start), and the paragraph's where nothing follows it on the line (L1: trailing white space). The levels then
// reverse every maximal stretch at or above each level from the highest down to the lowest odd one (L2), and each piece is
// laid down from the line's start in the order that leaves: one at an odd level reads right to left inside its own extent
// too. An inline box's edges are no part of that: each goes on its own side of the box's content as reordered — its left
// one before the leftmost piece of it, its right one after the rightmost — as Chrome and Firefox put them, outside the
// edges of the boxes it holds (CSS 2.1 §8.6, §9.10: a box's left padding is on its left).
pub(crate) struct LineOrder {
    // Every stretch, white space included, in logical order — whether it is white space between two placed things — and
    // where it starts once reordered.
    segs: Vec<(Placed, bool, f64)>,
    // …and the extent in logical order of each box with content on the line: (its fragment table index, from, to), by index.
    boxes: Vec<(usize, f64, f64)>,
    origin: f64,
    end: f64,
    rtl: bool,
}

const SEG_EPS: f64 = 1e-6;

impl LineOrder {
    // The line from `origin` to `end`, its paragraph right-to-left where `rtl` says, what it placed (`items`), and the extent
    // of each box with content on it (`boxes`).
    pub(crate) fn new(items: &[Placed], boxes: Vec<(usize, f64, f64)>, origin: f64, end: f64, rtl: bool) -> LineOrder {
        let para = u8::from(rtl);
        let mut segs: Vec<(Placed, bool)> = Vec::with_capacity(items.len() * 2 + 1);
        let neutral = |at: f64, to: f64| (Placed { at, to, level: para, kind: Kind::Text, before: para, after: para }, true);
        let mut pen = origin;
        for p in items {
            let (at, to) = (p.at.max(origin).min(end), p.to.max(origin).min(end));
            if at > pen + SEG_EPS {
                segs.push(neutral(pen, at));
            }
            // (…a zero-width isolate kept: it places nothing but ends a run)
            if to > at || p.kind == Kind::Isolate {
                segs.push((Placed { at: at.max(pen), to: to.max(pen), ..*p }, false));
            }
            pen = pen.max(to);
        }
        if end > pen + SEG_EPS {
            segs.push(neutral(pen, end));
        }
        // (…the white space between two placed things at the level the stream gave it)
        let placed = |s: &&(Placed, bool)| !s.1 && s.0.kind == Kind::Text;
        let levels: Vec<u8> = (0..segs.len())
            .map(|k| {
                if !segs[k].1 {
                    return segs[k].0.level;
                }
                match (segs[..k].iter().rev().find(placed), segs[k + 1..].iter().find(placed)) {
                    (_, None) => para,
                    (Some(before), Some(_)) => before.0.after,
                    (None, Some(after)) => after.0.before,
                }
            })
            .collect();
        for (s, &level) in segs.iter_mut().zip(&levels) {
            s.0.level = level;
        }
        let mut order = LineOrder { segs: segs.into_iter().map(|(p, n)| (p, n, 0.0)).collect(), boxes, origin, end, rtl };
        let mut x = origin;
        for k in order.arrange(&[]) {
            order.segs[k].2 = x;
            x += order.segs[k].0.to - order.segs[k].0.at;
        }
        order
    }

    // The visual order of the segs, by index — with zero-width characters at level `markers[m].1` standing at
    // `markers[m].0` in logical order, where they are asked about (`LineOrder::markers`, sorted by where they stand), as
    // the indices `segs.len() + m`.
    fn arrange(&self, markers: &[(f64, u8)]) -> Vec<usize> {
        let n = self.segs.len();
        // The characters (white space and isolates among them), in logical order, the markers among them where they stand…
        let mut chars: Vec<usize> = Vec::with_capacity(n + markers.len());
        let mut m = 0;
        for k in (0..n).filter(|&k| !matches!(self.segs[k].0.kind, Kind::Edge { .. })) {
            while m < markers.len() && self.segs[k].0.to > markers[m].0 + SEG_EPS {
                chars.push(n + m);
                m += 1;
            }
            chars.push(k);
        }
        chars.extend((m..markers.len()).map(|m| n + m));
        let level = |k: usize| if k >= n { markers[k - n].1 } else { self.segs[k].0.level };
        let levels: Vec<Level> = chars.iter().map(|&k| Level::new(level(k)).unwrap_or_else(|_| Level::ltr())).collect();
        let order = BidiInfo::reorder_visual(&levels);
        // …and where each is once reordered (its rank), and the least and greatest rank among the ones of any extent of
        // them that hold something — a range-minimum table, so that a line of thousands of boxes asks each in O(1).
        let mut rank = vec![0usize; chars.len()];
        for (r, &j) in order.iter().enumerate() {
            rank[j] = r;
        }
        let marked = (!markers.is_empty()).then(|| {
            (
                RangeTable::new((0..chars.len()).map(|j| if chars[j] >= n { rank[j] } else { usize::MAX }).collect(), usize::min),
                RangeTable::new((0..chars.len()).map(|j| if chars[j] >= n { rank[j] } else { 0 }).collect(), usize::max),
            )
        });
        let wide = |j: usize| chars[j] < n && self.segs[chars[j]].0.to > self.segs[chars[j]].0.at + SEG_EPS;
        let lows = RangeTable::new((0..chars.len()).map(|j| if wide(j) { rank[j] } else { usize::MAX }).collect(), usize::min);
        let highs = RangeTable::new((0..chars.len()).map(|j| if wide(j) { rank[j] } else { 0 }).collect(), usize::max);
        // Each edge then goes beside the rank of the character it sides with: (rank, before 0 / after 2 it, an order among the
        // edges there), the characters themselves at 1. Outer boxes' left edges before inner ones', inner boxes' right
        // edges before outer ones' — and, of one box's side, its margin outside its padding.
        let mut keys: Vec<((usize, u8, i64, u8, u8), usize)> = (0..chars.len()).map(|j| ((rank[j], 1, 0, 0, 0), chars[j])).collect();
        let mut edges: Vec<usize> = (0..n).filter(|&k| matches!(self.segs[k].0.kind, Kind::Edge { .. })).collect();
        edges.sort_by_key(|&k| (frag_of(&self.segs[k].0), k));
        let starts: Vec<f64> = chars.iter().map(|&k| if k < n { self.segs[k].0.at } else { markers[k - n].0 }).collect();
        let ends: Vec<f64> = chars.iter().map(|&k| if k < n { self.segs[k].0.to } else { markers[k - n].0 }).collect();
        for group in edges.chunk_by(|&a, &b| frag_of(&self.segs[a].0) == frag_of(&self.segs[b].0)) {
            let frag = frag_of(&self.segs[group[0]].0);
            let (a, b) = self.boxes.binary_search_by_key(&frag, |bx| bx.0).ok().map(|i| self.boxes[i]).map_or((self.segs[group[0]].0.at, self.segs[group[group.len() - 1]].0.to), |bx| (bx.1, bx.2));
            let (from, to) = (starts.partition_point(|&s| s < a - SEG_EPS), ends.partition_point(|&e| e <= b + SEG_EPS));
            let (mut lo, mut hi) = if from < to { (lows.query(from, to), highs.query(from, to)) } else { (usize::MAX, 0) };
            // (…the markers among what it holds that stand between the box's opening and closing edges: past what the line
            // put down of the one and before the other, which is where a box's content goes — with an edge of no width on
            // a side, nothing a marker beside the box could be put on the wrong side of)
            if let Some((mlows, mhighs)) = &marked {
                let edge = |opening: bool| group.iter().map(|&k| &self.segs[k].0).filter(move |p| matches!(p.kind, Kind::Edge { opening: o, .. } if o == opening));
                let past = edge(true).map(|p| p.to).fold(a, f64::max);
                let before = edge(false).map(|p| p.at).fold(b, f64::min);
                let (from, to) = (starts.partition_point(|&s| s < past - SEG_EPS), ends.partition_point(|&e| e <= before + SEG_EPS));
                if from < to {
                    (lo, hi) = (lo.min(mlows.query(from, to)), hi.max(mhighs.query(from, to)));
                }
            }
            // (…a box with nothing on the line, beside the text after it — before it where that reads left to right, after
            // it where it reads right to left — or else the text before it, or the line's start)
            let beside = (lo == usize::MAX).then(|| {
                let text = |j: &usize| chars[*j] < n && !self.segs[chars[*j]].1 && self.segs[chars[*j]].0.kind == Kind::Text && wide(*j);
                match ((to..chars.len()).find(text), (0..from).rev().find(text)) {
                    (Some(j), _) => (rank[j], if level(chars[j]) % 2 == 0 { 0 } else { 2 }),
                    (None, Some(j)) => (rank[j], if level(chars[j]) % 2 == 0 { 2 } else { 0 }),
                    (None, None) => if self.rtl { (chars.len(), 0) } else { (0, 0) },
                }
            });
            let (mut out, mut inner) = (0u8, 0u8);
            for &k in group {
                let Kind::Edge { opening, left, .. } = self.segs[k].0.kind else { continue };
                // (…how far out from the content it is: a closing edge's halves in the order they were placed, padding
                // first, an opening edge's the other way round)
                let rank_out = if opening { inner += 1; u8::MAX - inner } else { out += 1; out };
                let key = match beside {
                    Some((r, slot)) => (r, slot, frag as i64, u8::from(!left), if left { u8::MAX - rank_out } else { rank_out }),
                    None if left => (lo, 0, frag as i64, 0, u8::MAX - rank_out),
                    None => (hi, 2, -(frag as i64), 0, rank_out),
                };
                keys.push((key, k));
            }
        }
        keys.sort_by_key(|&(key, _)| key);
        keys.into_iter().map(|(_, k)| k).collect()
    }

    // Where the stretch `[lo, hi)` of the seg `p` that starts at `start` lies once reordered — read from its far side where
    // it reads right to left, and so is an opening edge on a box's right, its margin (first in the line's order) outside
    // its border and padding.
    fn mapped(p: &Placed, start: f64, lo: f64, hi: f64) -> [f64; 2] {
        let reversed = match p.kind {
            Kind::Edge { opening, left, .. } => opening && !left,
            _ => p.level % 2 == 1,
        };
        if reversed {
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
        let k = self.segs.partition_point(|s| s.0.to - SEG_EPS <= x);
        let seg = self.segs.get(k).filter(|s| x >= s.0.at - SEG_EPS).or(self.segs.last());
        match seg {
            Some((p, _, start)) if x >= self.origin - SEG_EPS && x <= self.end + SEG_EPS => {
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
    // inline box's edge is part of the piece it went beside.
    pub(crate) fn interval(&self, a: f64, b: f64) -> Vec<[f64; 2]> {
        let mut out: Vec<([f64; 2], Option<u8>)> = Vec::new();
        let touches = |p: &[f64; 2], q: &[f64; 2]| (p[1] - q[0]).abs() < SEG_EPS || (q[1] - p[0]).abs() < SEG_EPS;
        if b.min(self.origin) > a + SEG_EPS {
            out.push((self.off(a, b.min(self.origin)), None));
        }
        let first = self.segs.partition_point(|s| s.0.to <= a + SEG_EPS);
        for (p, _, start) in self.segs[first..].iter().take_while(|s| s.0.at < b - SEG_EPS) {
            let (lo, hi) = (a.max(p.at), b.min(p.to));
            if hi <= lo + SEG_EPS {
                continue;
            }
            let piece = Self::mapped(p, *start, lo, hi);
            let level = (!matches!(p.kind, Kind::Edge { .. })).then_some(p.level);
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
        // (…an edge that went beside a piece other than the one before it in the line's order — its box's last word, on the
        // side the box reads from, or a box's inside it — with the piece it touches or lies in)
        let meets = |p: &[f64; 2], q: &[f64; 2]| p[0] <= q[1] + SEG_EPS && q[0] <= p[1] + SEG_EPS;
        let mut k = 0;
        while k < out.len() {
            match (out[k].1, (0..out.len()).find(|&j| j != k && out[j].1.is_some() && meets(&out[j].0, &out[k].0))) {
                (None, Some(j)) => {
                    let edge = out.remove(k).0;
                    let j = if j > k { j - 1 } else { j };
                    out[j].0 = [out[j].0[0].min(edge[0]), out[j].0[1].max(edge[1])];
                }
                _ => k += 1,
            }
        }
        out.into_iter().map(|(p, _)| p).collect()
    }

    // …and where each zero-width thing at its level that stands where it does in logical order is once reordered (`markers`):
    // an out-of-flow box's static position, the object replacement character it is in the line's text. Inside a stretch,
    // where the stretch puts it; between two, or at the line's end, wherever its own level puts it among them — every one
    // of a line in one arrangement, each a character of no width.
    pub(crate) fn markers(&self, markers: &[(f64, u8)]) -> Vec<f64> {
        let mut out = vec![0.0; markers.len()];
        let mut between: Vec<(f64, u8)> = Vec::new();
        let mut asked: Vec<usize> = Vec::new();
        for (m, &(x, level)) in markers.iter().enumerate() {
            let k = self.segs.partition_point(|s| s.0.to <= x + SEG_EPS);
            if self.segs.get(k).is_some_and(|s| x > s.0.at + SEG_EPS) {
                out[m] = self.point(x);
            } else {
                between.push((x, level));
                asked.push(m);
            }
        }
        if between.is_empty() {
            return out;
        }
        let mut by_x: Vec<usize> = (0..between.len()).collect();
        by_x.sort_by(|&a, &b| between[a].0.total_cmp(&between[b].0));
        let sorted: Vec<(f64, u8)> = by_x.iter().map(|&i| between[i]).collect();
        let n = self.segs.len();
        let mut x = self.origin;
        for k in self.arrange(&sorted) {
            if k >= n {
                out[asked[by_x[k - n]]] = x;
            } else {
                x += self.segs[k].0.to - self.segs[k].0.at;
            }
        }
        out
    }

    // …and where a piece `[a, b)` of one stretch starts: its left edge once reordered.
    pub(crate) fn place(&self, a: f64, b: f64) -> f64 {
        self.interval(a, b).first().map_or_else(|| self.point(a), |p| p[0])
    }
}

// The fragment table index of an edge (`Kind::Edge`), 0 for anything else.
fn frag_of(p: &Placed) -> usize {
    match p.kind {
        Kind::Edge { frag, .. } => frag,
        _ => 0,
    }
}

// The least (or greatest, by `pick`) of every range of a list in O(1) a query, after an O(n log n) build: each level's
// entry is the pick of the 2^level values from it.
struct RangeTable {
    levels: Vec<Vec<usize>>,
    pick: fn(usize, usize) -> usize,
}
impl RangeTable {
    fn new(values: Vec<usize>, pick: fn(usize, usize) -> usize) -> RangeTable {
        let mut levels = vec![values];
        let mut span = 1;
        while span * 2 <= levels[0].len() {
            let last = &levels[levels.len() - 1];
            let next = (0..=levels[0].len() - span * 2).map(|i| pick(last[i], last[i + span])).collect();
            levels.push(next);
            span *= 2;
        }
        RangeTable { levels, pick }
    }
    // …of `from..to`, which holds at least one.
    fn query(&self, from: usize, to: usize) -> usize {
        let level = (usize::BITS - 1 - (to - from).leading_zeros()) as usize;
        (self.pick)(self.levels[level][from], self.levels[level][to - (1 << level)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A stretch of text at `level`, the white space either side of it at `around` (the level the stream resolved it to).
    fn text(at: f64, to: f64, level: u8, around: u8) -> Placed {
        Placed { at, to, level, kind: Kind::Text, before: around, after: around }
    }
    // …and an edge of box `frag`.
    fn edge(at: f64, to: f64, frag: usize, opening: bool, left: bool) -> Placed {
        Placed { at, to, level: 0, kind: Kind::Edge { frag, opening, left }, before: 0, after: 0 }
    }

    #[test]
    fn keeps_an_edge_beside_its_content() {
        // An rtl box's edges — its opening one its right, 3 wide, its closing one its left, 10 — around the ltr text it
        // holds (level 2), in an rtl paragraph: one piece, its left edge on the left.
        let order = LineOrder::new(&[edge(0.0, 3.0, 0, true, false), text(3.0, 6.0, 2, 1), edge(6.0, 16.0, 0, false, true)], vec![(0, 0.0, 16.0)], 0.0, 16.0, true);
        assert_eq!(order.interval(0.0, 16.0), vec![[0.0, 16.0]]);
        assert_eq!(order.place(3.0, 6.0), 10.0);
    }

    #[test]
    fn puts_an_edge_beside_the_side_of_its_content_it_is_on() {
        // x [שלום abc] y in an ltr paragraph, the box ltr with a right padding 2 wide: the padding after `abc`, the box's
        // rightmost content, not after the Hebrew it opens with.
        let items = [text(0.0, 1.0, 0, 0), text(2.0, 6.0, 1, 0), text(7.0, 10.0, 0, 0), edge(10.0, 12.0, 0, false, false), text(13.0, 14.0, 0, 0)];
        let order = LineOrder::new(&items, vec![(0, 2.0, 12.0)], 0.0, 14.0, false);
        assert_eq!(order.place(2.0, 6.0), 2.0);
        assert_eq!(order.place(7.0, 10.0), 7.0);
        assert_eq!(order.interval(10.0, 12.0), vec![[10.0, 12.0]]);
        // (…the box a fragment for each of its runs, in logical order, the padding with the run it went beside)
        assert_eq!(order.interval(2.0, 12.0), vec![[2.0, 6.0], [6.0, 12.0]]);
    }

    #[test]
    fn puts_an_outer_edge_outside_an_inner_one() {
        // [[אב]] in an ltr paragraph, both boxes ltr with a left padding (1 the outer, 2 the inner) and a right one (3, 4).
        let items = [edge(0.0, 1.0, 0, true, true), edge(1.0, 3.0, 1, true, true), text(3.0, 5.0, 1, 0), edge(5.0, 9.0, 1, false, false), edge(9.0, 12.0, 0, false, false)];
        let order = LineOrder::new(&items, vec![(0, 0.0, 12.0), (1, 1.0, 9.0)], 0.0, 12.0, false);
        assert_eq!([order.point(0.0), order.point(1.0), order.place(3.0, 5.0), order.point(5.0), order.point(9.0)], [0.0, 1.0, 3.0, 5.0, 9.0]);
    }

    #[test]
    fn puts_an_empty_box_beside_the_text_after_it() {
        // אב [] abc in an rtl paragraph, the empty box's padding 7 wide: left of `abc`, which it is logically before.
        let items = [text(0.0, 2.0, 1, 1), edge(3.0, 10.0, 0, false, true), text(11.0, 14.0, 2, 1)];
        let order = LineOrder::new(&items, Vec::new(), 0.0, 14.0, true);
        assert_eq!(order.place(11.0, 14.0), 7.0);
        assert_eq!(order.interval(3.0, 10.0), vec![[0.0, 7.0]]);
    }

    #[test]
    fn reverses_an_rtl_line_and_keeps_its_ltr_stretch_in_order() {
        // שלום abc עולם in an rtl paragraph: words at 0..4, 5..8, 9..13 (a unit each), the spaces between — neutrals between
        // R and L, at the paragraph's level.
        let order = LineOrder::new(&[text(0.0, 4.0, 1, 1), text(5.0, 8.0, 2, 1), text(9.0, 13.0, 1, 1)], Vec::new(), 0.0, 13.0, true);
        assert_eq!(order.place(0.0, 4.0), 9.0);
        assert_eq!(order.place(5.0, 8.0), 5.0);
        assert_eq!(order.place(9.0, 13.0), 0.0);
        // (…the point at the start of the first word is its right edge)
        assert_eq!(order.point(0.0), 13.0);
        // (…and a box around the last two words a piece each — its two runs — in logical order)
        assert_eq!(order.interval(5.0, 13.0), vec![[5.0, 8.0], [0.0, 5.0]]);
        // (…and a zero-width thing at level 1 between the first two words goes between them)
        assert_eq!(order.markers(&[(4.5, 1)]), vec![8.5]);
    }

    #[test]
    fn splits_a_box_the_reordering_separates() {
        // abc DEF ghi in an ltr paragraph, where DEF is right-to-left and a box holds "c DE": once DEF reads right
        // to left, the box is "c " on the left and "DE" at the far end of DEF.
        let order = LineOrder::new(&[text(0.0, 3.0, 0, 0), text(4.0, 7.0, 1, 0), text(8.0, 11.0, 0, 0)], Vec::new(), 0.0, 11.0, false);
        assert_eq!(order.interval(2.0, 6.0), vec![[2.0, 4.0], [5.0, 7.0]]);
    }

    fn levels_of(text: &str, ws_mode: u8, rtl: bool, code: u8) -> Levels {
        let texts: Vec<RunText> = vec![Some(text.encode_utf16().collect::<Vec<u16>>().into())];
        let run = Run {
            kind: RUN_TEXT, font: 0, size: 16.0, ls: 0.0, ws: 0.0, line_height: 18.0, asc: 14.0, other_faces: None, metric: 0.0, ws_mode, tab_px: 0.0, tab_min: 0.0,
            line_mode: 0, lands: false, plain: 0.0, isolated: false, block_level: false,
        };
        Levels::new(&[run], &texts, rtl, code, &|_| (BIDI_NORMAL, false))
    }

    #[test]
    fn levels_a_mixed_paragraph() {
        // (…the space between the Hebrew and the number a neutral between R and EN, which counts as R: level 1)
        assert_eq!(levels_of("abc \u{5d0}\u{5d1} 12", 0, true, BIDI_NORMAL).stretches(0, 0, 9), vec![(0, 3, 2), (3, 7, 1), (7, 9, 2)]);
    }

    #[test]
    fn puts_a_tab_at_its_paragraphs_level() {
        // L1: אב⇥גד in an ltr paragraph, `white-space: pre` — the tab between two R at level 0, not 1…
        assert_eq!(levels_of("\u{5d0}\u{5d1}\t\u{5d2}\u{5d3}", 2, false, BIDI_NORMAL).stretches(0, 0, 5), vec![(0, 2, 1), (2, 3, 0), (3, 5, 1)]);
        // …and, `white-space: nowrap`, which collapses it to a space, between the two at their level.
        assert_eq!(levels_of("\u{5d0}\u{5d1}\t\u{5d2}\u{5d3}", 1, false, BIDI_NORMAL).stretches(0, 0, 5), vec![(0, 5, 1)]);
    }

    #[test]
    fn overrides_a_blocks_content() {
        // A block's `bidi-override` (rtl): Latin letters at an odd level.
        assert_eq!(levels_of("ab", 0, true, BIDI_OVERRIDE).of(0, 0) % 2, 1);
    }
}
