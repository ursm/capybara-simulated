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
// …plaintext, what is in it overridden all the same: of a box whose characters stand upright.
pub(crate) const BIDI_PLAINTEXT_OVERRIDE: u8 = 6;
// Whether `code` has each paragraph find its own direction.
pub(crate) fn is_plaintext(code: u8) -> bool {
    matches!(code, BIDI_PLAINTEXT | BIDI_PLAINTEXT_OVERRIDE)
}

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
// The level of each byte of `text`, a paragraph of a block that is `rtl` or not.
pub(crate) fn levels(text: &str, rtl: bool) -> Vec<Level> {
    let base = if rtl { Level::rtl() } else { Level::ltr() };
    BidiInfo::new_with_data_source(&Classes, text, Some(base)).levels
}
// …and the runs of one level of it, as where in it each is and whether it reads right to left, in visual order.
pub(crate) fn visual_runs(text: &str, rtl: bool) -> Vec<(std::ops::Range<usize>, bool)> {
    let levels = levels(text, rtl);
    let mut runs: Vec<(std::ops::Range<usize>, Level)> = Vec::new();
    for (at, &level) in levels.iter().enumerate() {
        match runs.last_mut().filter(|(_, last)| *last == level) {
            Some((run, _)) => run.end = at + 1,
            None => runs.push((at..at + 1, level)),
        }
    }
    let of_runs: Vec<Level> = runs.iter().map(|&(_, level)| level).collect();
    BidiInfo::reorder_visual(&of_runs).into_iter().map(|k| (runs[k].0.clone(), runs[k].1.is_rtl())).collect()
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

// Whether all of `text`, a paragraph of a block that is `rtl` or not, is at that direction's own level: it holds nothing
// that starts another — in right-to-left text a left-to-right letter, a number or a formatting character.
pub(crate) fn runs_one_way(text: &str, rtl: bool) -> bool {
    use BidiClass as C;
    let turns = |c| matches!(bidi_class(c), C::L | C::EN | C::AN | C::LRE | C::LRO | C::RLE | C::RLO | C::PDF | C::LRI | C::RLI | C::FSI | C::PDI);
    !(if rtl { text.contains(turns) } else { text.contains(rtl_char) })
}

// Whether a block's lines need reordering at all: its paragraphs are right-to-left or find their own direction, it
// overrides its content's direction (`code`, its own `unicode-bidi` — whose `embed` and `isolate` a block container, which
// the UA sheet gives most of them, already is: §2.4.1), an inline box in it is rtl, or its text can be right-to-left
// (`rtl_text`). `boxes` answers an inline box's `unicode-bidi` and whether its `direction` is rtl, by its
// inline table index.
pub(crate) fn needed(runs: &[Run], texts: &[RunText], rtl: bool, code: u8, boxes: &dyn Fn(usize) -> (u8, bool)) -> bool {
    rtl || matches!(code, BIDI_OVERRIDE | BIDI_ISOLATE_OVERRIDE) || is_plaintext(code)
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
pub(crate) fn opening(code: u8, rtl: bool) -> &'static str {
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
        (BIDI_PLAINTEXT_OVERRIDE, false) => "\u{2068}\u{202D}",
        (BIDI_PLAINTEXT_OVERRIDE, true) => "\u{2068}\u{202E}",
        _ => "",
    }
}
pub(crate) fn closing(code: u8) -> &'static str {
    match code {
        BIDI_EMBED | BIDI_OVERRIDE => "\u{202C}",
        BIDI_ISOLATE | BIDI_PLAINTEXT => "\u{2069}",
        BIDI_ISOLATE_OVERRIDE | BIDI_PLAINTEXT_OVERRIDE => "\u{202C}\u{2069}",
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
        if matches!(code, BIDI_OVERRIDE | BIDI_ISOLATE_OVERRIDE | BIDI_PLAINTEXT_OVERRIDE) {
            open.push((BIDI_OVERRIDE, rtl));
            s.push_str(opening(BIDI_OVERRIDE, rtl));
        }
        let isolating = |code: u8| matches!(code, BIDI_ISOLATE | BIDI_ISOLATE_OVERRIDE) || is_plaintext(code);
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
        let base = (!is_plaintext(code)).then(|| if rtl { Level::rtl() } else { Level::ltr() });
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
    // White space with no text of its run on the line, at the level the white space between two placed things has.
    Space,
    // An inline box's margin, or its border and padding, on one side — `frag` its fragment table index, `opening` whether
    // its OPENING edge (its start side), `left` whether its physical left one, `margin` which of the two. It is no
    // character: it goes beside the box's content, wherever the reordering puts that (`LineOrder::new`).
    Edge { frag: usize, opening: bool, left: bool, margin: bool },
}

// One LINE in visual order (UAX #9 L1–L2). What the line placed, in the order it placed it (`Placed`), and what lies between
// those — its white space — at the level the stream resolved the character after the last of them to (or before the first,
// at the line's start), and the paragraph's where nothing follows it on the line (L1: trailing white space). The levels then
// reverse every maximal stretch at or above each level from the highest down to the lowest odd one (L2), and each piece is
// laid down from the line's start in the order that leaves: one at an odd level reads right to left inside its own extent
// too. An inline box's edges are no part of that: each goes on its own side of the box's content as reordered — its left
// one before the leftmost piece of it, its right one after the rightmost — as Chrome and Firefox put them, outside the
// edges of the boxes it holds (CSS 2.1 §8.6, §9.10: a box's left padding is on its left).
//
// What the line placed is asked about by its place in the line's order — the index of the item, of the item a marker
// stands before, the items a box holds — not by where it is along the line: a negative margin moves the pen back over
// what is already placed, so a position can be two things' at once.
pub(crate) struct LineOrder {
    // Every stretch in logical order: what the line placed, and the white space between two of those.
    segs: Vec<Seg>,
    // …the seg each placed item is…
    item_seg: Vec<usize>,
    // …and the items of each box with any on the line: (its fragment table index, its first item, past its last), by index.
    boxes: Vec<(usize, usize, usize)>,
    // The edges a box that takes them on every fragment has where the reordering splits it (`Cloned`).
    cloned: Vec<Cloned>,
    origin: f64,
    end: f64,
    rtl: bool,
}
// An edge of an inline box's fragment where what the box holds is parted by what is beside it in the line's order (CSS
// Fragmentation 3 §5.4: "UAs should also apply box-decoration-break to control rendering at bidi-imposed breaks — i.e. when bidi
// reordering causes an inline to split into non-contiguous fragments"; Firefox does, at each run of one level, and Chrome
// does not): the left one before the character of the rank `rank`, or the right one after it.
#[derive(Clone, Copy)]
struct Cloned {
    frag: usize,
    rank: usize,
    left: bool,
    margin: bool,
    w: f64,
    start: f64,
}
// …of a box, by its fragment table index: its left and its right edge, each `[its border and padding, its margin]`.
pub(crate) type CloneEdges = (usize, [[f64; 2]; 2]);
#[derive(Clone, Copy)]
struct Seg {
    p: Placed,
    // Whether it is white space, between two placed things or placed itself (`Kind::Space`).
    neutral: bool,
    // How far it moves the pen once reordered: its extent, the negative one a negative margin's edge pulls what follows it
    // back by, and nothing for white space that hangs at the line's end.
    w: f64,
    // …and where it starts once reordered.
    start: f64,
}

const SEG_EPS: f64 = 1e-6;

impl Seg {
    // Whether it is white space hanging off the line's end, which moves the pen by nothing.
    fn hangs(&self) -> bool {
        self.neutral && self.w == 0.0 && self.p.to > self.p.at
    }
}

impl LineOrder {
    // The line from `origin` to `end`, its paragraph right-to-left where `rtl` says, what it placed (`items`), and the items
    // of each box with any on it (`boxes`), with the edges of those that take them on every fragment (`clones`).
    pub(crate) fn new(items: &[Placed], mut boxes: Vec<(usize, usize, usize)>, clones: &[CloneEdges], origin: f64, end: f64, rtl: bool) -> LineOrder {
        let para = u8::from(rtl);
        let neutral = |at: f64, to: f64| Seg { p: Placed { at, to, level: para, kind: Kind::Text, before: para, after: para }, neutral: true, w: to - at, start: 0.0 };
        let mut segs: Vec<Seg> = Vec::with_capacity(items.len() * 2 + 1);
        let mut item_seg = Vec::with_capacity(items.len());
        let mut pen = origin;
        for p in items {
            if p.at > pen + SEG_EPS {
                segs.push(neutral(pen, p.at));
            }
            item_seg.push(segs.len());
            segs.push(Seg { p: *p, neutral: p.kind == Kind::Space, w: p.to - p.at, start: 0.0 });
            pen = p.to;
        }
        if end > pen + SEG_EPS {
            segs.push(neutral(pen, end));
        }
        // (…the white space after the last thing the line placed that holds anything is what hangs off its end, where the
        // line has less room than everything on it takes — collapsible white space at a line's end, which takes none)
        let last = segs.iter().rposition(|s| !s.neutral && s.p.kind == Kind::Text && s.w > SEG_EPS);
        let taken: f64 = segs.iter().map(|s| s.w).sum();
        if taken > end - origin + SEG_EPS {
            for s in segs.iter_mut().skip(last.map_or(0, |k| k + 1)).filter(|s| s.neutral) {
                s.w = 0.0;
            }
        }
        // (…the white space between two placed things at the level the stream gave it)
        let placed = |s: &&Seg| !s.neutral && s.p.kind == Kind::Text;
        let levels: Vec<u8> = (0..segs.len())
            .map(|k| {
                if !segs[k].neutral {
                    return segs[k].p.level;
                }
                match (segs[..k].iter().rev().find(placed), segs[k + 1..].iter().find(placed)) {
                    (_, None) => para,
                    (Some(before), Some(_)) => before.p.after,
                    (None, Some(after)) => after.p.before,
                }
            })
            .collect();
        for (s, &level) in segs.iter_mut().zip(&levels) {
            s.p.level = level;
        }
        boxes.retain(|b| b.1 < b.2);
        let mut order = LineOrder { segs, item_seg, boxes, cloned: Vec::new(), origin, end, rtl };
        if !clones.is_empty() {
            let visual = order.content_order();
            order.cloned = clones.iter().flat_map(|clone| order.split(clone, &visual)).collect();
            order.cloned.sort_by_key(|c| c.frag);
        }
        let mut x = origin;
        for k in order.arrange(&[]) {
            let (w, start) = match k.checked_sub(order.segs.len()) {
                Some(c) => (order.cloned[c].w, &mut order.cloned[c].start),
                None => (order.segs[k].w, &mut order.segs[k].start),
            };
            *start = x;
            x += w;
        }
        order.end += order.cloned_width();
        order
    }
    // How much wider the line is for the edges the reordering gives boxes that take them on every fragment.
    pub(crate) fn cloned_width(&self) -> f64 {
        self.cloned.iter().map(|c| c.w).sum()
    }
    // What holds anything on the line, no edge, in visual order: each its rank; and the place of each seg among them.
    fn content_order(&self) -> (Vec<usize>, Vec<Option<usize>>) {
        let chars: Vec<usize> = (0..self.segs.len()).filter(|&k| !matches!(self.segs[k].p.kind, Kind::Edge { .. })).collect();
        let levels: Vec<Level> = chars.iter().map(|&k| Level::new(self.segs[k].p.level).unwrap_or_else(|_| Level::ltr())).collect();
        let (mut ranks, mut places) = (Vec::new(), vec![None; self.segs.len()]);
        for (rank, &j) in BidiInfo::reorder_visual(&levels).iter().enumerate().filter(|&(_, &j)| self.segs[chars[j]].w > SEG_EPS) {
            places[chars[j]] = Some(ranks.len());
            ranks.push(rank);
        }
        (ranks, places)
    }
    // The edges of one of those boxes, between each two parts of what it holds that something else on the line is between.
    fn split(&self, &(frag, [left, right]): &CloneEdges, (ranks, places): &(Vec<usize>, Vec<Option<usize>>)) -> Vec<Cloned> {
        let Ok(i) = self.boxes.binary_search_by_key(&frag, |bx| bx.0) else { return Vec::new() };
        let mut held: Vec<usize> = places[self.item_seg[self.boxes[i].1]..=self.item_seg[self.boxes[i].2 - 1]].iter().flatten().copied().collect();
        held.sort_unstable();
        let mut out = Vec::new();
        for parted in held.windows(2).filter(|at| at[1] > at[0] + 1) {
            for (rank, is_left, edge) in [(ranks[parted[0]], false, right), (ranks[parted[1]], true, left)] {
                let halves = [(false, edge[0]), (true, edge[1])].into_iter().filter(|(_, w)| *w != 0.0);
                out.extend(halves.map(|(margin, w)| Cloned { frag, rank, left: is_left, margin, w, start: 0.0 }));
            }
        }
        out
    }

    // The visual order of the segs, by index — with zero-width characters at level `markers[m].1` standing before the seg
    // `markers[m].0`, where they are asked about (`LineOrder::markers`, in that order), as the indices `segs.len() + m`.
    fn arrange(&self, markers: &[(usize, u8)]) -> Vec<usize> {
        let n = self.segs.len();
        // The characters (white space and isolates among them), in logical order, the markers among them where they stand,
        // each with where that is: `2 k + 1` the seg `k`, `2 k` a marker before it…
        let mut chars: Vec<usize> = Vec::with_capacity(n + markers.len());
        let mut keys: Vec<usize> = Vec::with_capacity(n + markers.len());
        let mut m = 0;
        for k in 0..=n {
            while m < markers.len() && markers[m].0 <= k {
                chars.push(n + m);
                keys.push(2 * k);
                m += 1;
            }
            if k < n && !matches!(self.segs[k].p.kind, Kind::Edge { .. }) {
                chars.push(k);
                keys.push(2 * k + 1);
            }
        }
        let level = |k: usize| if k >= n { markers[k - n].1 } else { self.segs[k].p.level };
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
        let wide = |j: usize| chars[j] < n && self.segs[chars[j]].w > SEG_EPS;
        let lows = RangeTable::new((0..chars.len()).map(|j| if wide(j) { rank[j] } else { usize::MAX }).collect(), usize::min);
        let highs = RangeTable::new((0..chars.len()).map(|j| if wide(j) { rank[j] } else { 0 }).collect(), usize::max);
        // (…the characters from the seg `a` to the seg `b`, both included)
        let span = |a: usize, b: usize| (keys.partition_point(|&k| k < 2 * a + 1), keys.partition_point(|&k| k < 2 * b + 2));
        // Each edge then goes beside the rank of the character it sides with: (rank, before 0 / after 2 it, an order among the
        // edges there), the characters themselves at 1. Outer boxes' left edges before inner ones', inner boxes' right
        // edges before outer ones' — and, of one box's side, its margin outside its padding.
        let mut sorted: Vec<((usize, u8, i64, u8, u8), usize)> = (0..chars.len()).map(|j| ((rank[j], 1, 0, 0, 0), chars[j])).collect();
        let mut edges: Vec<usize> = (0..n).filter(|&k| matches!(self.segs[k].p.kind, Kind::Edge { .. })).collect();
        edges.sort_by_key(|&k| (frag_of(&self.segs[k].p), k));
        for group in edges.chunk_by(|&a, &b| frag_of(&self.segs[a].p) == frag_of(&self.segs[b].p)) {
            let frag = frag_of(&self.segs[group[0]].p);
            let (a, b) = match self.boxes.binary_search_by_key(&frag, |bx| bx.0) {
                Ok(i) => (self.item_seg[self.boxes[i].1], self.item_seg[self.boxes[i].2 - 1]),
                Err(_) => (group[0], group[group.len() - 1]),
            };
            let (from, to) = span(a, b);
            let (mut lo, mut hi) = if from < to { (lows.query(from, to), highs.query(from, to)) } else { (usize::MAX, 0) };
            // (…the markers among what it holds that stand between the box's opening and closing edges, which is where a
            // box's content goes)
            if let Some((mlows, mhighs)) = &marked {
                let edge = |opening: bool| group.iter().copied().filter(move |&k| matches!(self.segs[k].p.kind, Kind::Edge { opening: o, .. } if o == opening));
                let past = edge(true).max().map_or(a, |k| k + 1);
                let before = edge(false).min().unwrap_or(b + 1);
                let (from, to) = (keys.partition_point(|&k| k < 2 * past), keys.partition_point(|&k| k < 2 * before + 1));
                if from < to {
                    (lo, hi) = (lo.min(mlows.query(from, to)), hi.max(mhighs.query(from, to)));
                }
            }
            // (…a box with nothing on the line, beside the text after it — before it where that reads left to right, after
            // it where it reads right to left — or else at the line's end, on the side its paragraph ends it, the last
            // box outermost)
            let beside = (lo == usize::MAX).then(|| {
                let text = |j: &usize| chars[*j] < n && !self.segs[chars[*j]].neutral && self.segs[chars[*j]].p.kind == Kind::Text && wide(*j);
                match (to..chars.len()).find(text) {
                    Some(j) => (rank[j], if level(chars[j]) % 2 == 0 { 0 } else { 2 }, frag as i64),
                    None if self.rtl => (0, 0, -(frag as i64)),
                    None => (chars.len(), 0, frag as i64),
                }
            });
            let (mut out, mut inner) = (0u8, 0u8);
            for &k in group {
                let Kind::Edge { opening, left, .. } = self.segs[k].p.kind else { continue };
                // (…how far out from the content it is: a closing edge's halves in the order they were placed, padding
                // first, an opening edge's the other way round)
                let rank_out = if opening { inner += 1; u8::MAX - inner } else { out += 1; out };
                let key = match beside {
                    Some((r, slot, place)) => (r, slot, place, u8::from(!left), if left { u8::MAX - rank_out } else { rank_out }),
                    None if left => (lo, 0, frag as i64, 0, u8::MAX - rank_out),
                    None => (hi, 2, -(frag as i64), 0, rank_out),
                };
                sorted.push((key, k));
            }
        }
        // (…and those of the parts of a box, no part of where the markers go)
        if markers.is_empty() {
            let out = |c: &Cloned| if c.margin { 2 } else { 1 };
            sorted.extend(self.cloned.iter().enumerate().map(|(i, c)| match c.left {
                true => ((c.rank, 0, c.frag as i64, 0, u8::MAX - out(c)), n + i),
                false => ((c.rank, 2, -(c.frag as i64), 0, out(c)), n + i),
            }));
        }
        sorted.sort_by_key(|&(key, _)| key);
        sorted.into_iter().map(|(_, k)| k).collect()
    }

    // Where the stretch `[lo, hi)` of the seg `s` lies once reordered — read from its far side where it reads right to left,
    // an edge the way its box does.
    fn mapped(s: &Seg, lo: f64, hi: f64) -> [f64; 2] {
        let reversed = match s.p.kind {
            Kind::Edge { opening, left, .. } => opening != left,
            _ => s.p.level % 2 == 1,
        };
        let (lo, hi) = ((lo - s.p.at).clamp(0.0, s.w.max(0.0)), (hi - s.p.at).clamp(0.0, s.w.max(0.0)));
        if reversed { [s.start + s.w - hi, s.start + s.w - lo] } else { [s.start + lo, s.start + hi] }
    }
    // …and what lies off the line — its hanging white space — where it is in an ltr paragraph, turned round the line in an
    // rtl one, so it hangs off the left.
    fn off(&self, lo: f64, hi: f64) -> [f64; 2] {
        if self.rtl { [self.origin + self.end - hi, self.origin + self.end - lo] } else { [lo, hi] }
    }

    // Where the point `x` along the line in logical order is once it is reordered — of a box with nothing on the line, which
    // has no item to ask by: in the last stretch that holds it, but at the line's end on the side its paragraph ends it,
    // whichever way its last word reads.
    pub(crate) fn point(&self, x: f64) -> f64 {
        if x < self.origin - SEG_EPS || x > self.end - SEG_EPS {
            return self.off(x, x)[0];
        }
        let holds = |s: &&Seg| x >= s.p.at - SEG_EPS && x <= s.p.to + SEG_EPS;
        match self.segs.iter().rev().filter(holds).find(|s| s.w > SEG_EPS).or_else(|| self.segs.iter().rev().find(holds)) {
            Some(s) => Self::mapped(s, x, x)[0],
            None => self.off(x, x)[0],
        }
    }

    // …and the box `frag`, which holds the items `from..to` and reaches `[a, b)` along the line, as the pieces it lies in once
    // reordered: one for each run of one level it crosses, in logical order — what it is a fragment for each of (CSS Writing
    // Modes 3 §2.4.3; CSSOM View lists a box's fragments in content order, as Firefox does: Chrome lists them left to right,
    // and breaks a box at each box inside it too) — its own margins no part of it, the white space either side of its items
    // as far as it reaches, and what of that hangs off the line's end past its last item. A run reads as one piece, its
    // stretches adjacent in visual order, whichever way it reads; an inline box's edge is part of the piece it went beside.
    pub(crate) fn interval(&self, frag: usize, from: usize, to: usize, [a, b]: [f64; 2]) -> Vec<[f64; 2]> {
        let mut out: Vec<([f64; 2], Option<u8>)> = Vec::new();
        let touches = |p: &[f64; 2], q: &[f64; 2]| (p[1] - q[0]).abs() < SEG_EPS || (q[1] - p[0]).abs() < SEG_EPS;
        let mut tail = a.max(self.end);
        if from < to {
            let (first, last) = (self.item_seg[from], self.item_seg[to - 1]);
            tail = self.segs[first..=last].iter().rev().find(|s| !s.hangs()).map_or(tail, |s| tail.max(s.p.to));
            // (…the white space before its first item only where that is no edge of its own, which would be past it, and
            // after its last likewise — inside the isolate it opens and closes, if it is one)
            let own = |k: usize, opening: bool| {
                let inward = |k: &usize| self.segs[*k].p.kind != Kind::Isolate;
                let k = if opening { (k..=last).find(inward) } else { (first..=k).rev().find(inward) };
                k.is_some_and(|k| matches!(self.segs[k].p.kind, Kind::Edge { frag: f, opening: o, .. } if f == frag && o == opening))
            };
            let gap = |k: Option<usize>| k.and_then(|k| self.segs.get(k)).filter(|s| s.neutral);
            let lead = gap(first.checked_sub(1)).filter(|s| !own(first, true) && s.p.to > a + SEG_EPS).map(|s| Self::mapped(s, a.max(s.p.at), s.p.to));
            let trail = gap(Some(last + 1)).filter(|s| !own(last, false) && s.p.at < b - SEG_EPS).map(|s| Self::mapped(s, s.p.at, b.min(s.p.to)));
            let own_margin = |s: &Seg| matches!(s.p.kind, Kind::Edge { frag: f, margin: true, .. } if f == frag);
            let segs = self.segs[first..=last].iter().filter(|s| !own_margin(s)).map(|s| (s, [s.start, s.start + s.w]));
            let pieces = lead.map(|p| (&self.segs[first - 1], p)).into_iter().chain(segs).chain(trail.map(|p| (&self.segs[last + 1], p)));
            for (s, piece) in pieces {
                if piece[1] <= piece[0] + SEG_EPS {
                    continue;
                }
                let level = (!matches!(s.p.kind, Kind::Edge { .. })).then_some(s.p.level);
                match out.last_mut() {
                    Some((last, run)) if (level.is_some() && *run == level) || ((level.is_none() || run.is_none()) && touches(last, &piece)) => {
                        *last = [last[0].min(piece[0]), last[1].max(piece[1])];
                        *run = run.or(level);
                    }
                    _ => out.push((piece, level)),
                }
            }
        }
        if b > tail + SEG_EPS {
            out.push((self.off(tail, b), None));
        }
        // (…the edges of its own parts, and all of those of a box in it, innermost first: each touches what the ones in it reach)
        let within = |c: &Cloned| self.boxes.binary_search_by_key(&c.frag, |bx| bx.0).is_ok_and(|i| from <= self.boxes[i].1 && self.boxes[i].2 <= to && c.frag > frag);
        let inside = self.boxes.iter().skip(self.boxes.partition_point(|bx| bx.0 <= frag)).take_while(|bx| from <= bx.1 && bx.2 <= to).last().map_or(frag, |bx| bx.0);
        let [first, end] = [frag, inside + 1].map(|f| self.cloned.partition_point(|c| c.frag < f));
        let mut cloned: Vec<&Cloned> = self.cloned[first..end].iter().filter(|c| c.w > 0.0 && (c.frag == frag && !c.margin || within(c))).collect();
        cloned.sort_by_key(|c| (std::cmp::Reverse(c.frag), c.margin));
        out.extend(cloned.iter().map(|c| ([c.start, c.start + c.w], None)));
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

    // …and where each zero-width thing at its level that stands before the item it does is once reordered (`markers`: that
    // item's index — the items' count at the line's end —, whether it waited on the opening edges that item starts, where
    // it is along the line, its level): an out-of-flow box's
    // static position, the object replacement character it is in the line's text. Wherever its own level puts it — before
    // the white space ahead of that item or after it, by where it is — every one of a line in one arrangement, each a
    // character of no width.
    pub(crate) fn markers(&self, markers: &[(usize, bool, f64, u8)]) -> Vec<f64> {
        if markers.is_empty() {
            return Vec::new();
        }
        let n = self.segs.len();
        let before: Vec<(usize, u8)> = markers
            .iter()
            .map(|&(item, waited, x, level)| {
                // (…past the opening edges after it that its place along the line is past too, where it waited on them: a
                // marker settled as the first content after a box's opening edge is noted before the edge goes down — and
                // one written before a box opens stands before its edges, though a negative margin takes them back past it)
                let lo = item.checked_sub(1).map_or(0, |i| self.item_seg[i] + 1);
                let mut hi = self.item_seg.get(item).copied().unwrap_or(n);
                while waited && hi < n && matches!(self.segs[hi].p.kind, Kind::Edge { opening: true, .. }) && self.segs[hi].p.to <= x + SEG_EPS {
                    hi += 1;
                }
                (lo + self.segs[lo..hi].iter().take_while(|s| s.p.to <= x + SEG_EPS).count(), level)
            })
            .collect();
        let mut by_place: Vec<usize> = (0..markers.len()).collect();
        by_place.sort_by_key(|&m| (before[m].0, m));
        let sorted: Vec<(usize, u8)> = by_place.iter().map(|&m| before[m]).collect();
        let mut out = vec![0.0; markers.len()];
        let mut x = self.origin;
        for k in self.arrange(&sorted) {
            if k >= n {
                out[by_place[k - n]] = x;
            } else {
                x += self.segs[k].w;
            }
        }
        out
    }

    // …and where the item `i` starts: its left edge once reordered.
    pub(crate) fn place(&self, i: usize) -> f64 {
        self.segs[self.item_seg[i]].start
    }
    // …and how far from there the white space beside it starts, before it in logical order and after it: 0 where it has none.
    pub(crate) fn spaces(&self, i: usize) -> [f64; 2] {
        let k = self.item_seg[i];
        [k.checked_sub(1), Some(k + 1)].map(|at| {
            let beside = at.and_then(|at| self.segs.get(at)).filter(|s| s.neutral);
            beside.map_or(0.0, |s| s.start - self.segs[k].start)
        })
    }
    // …and where white space placed as the item `i` does, which may hang off the line's end, and its level.
    pub(crate) fn white(&self, i: usize) -> (f64, u8) {
        let s = &self.segs[self.item_seg[i]];
        (if s.hangs() { self.off(s.p.at, s.p.to)[0] } else { s.start }, s.p.level)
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
    use crate::layout::Justify;

    // A stretch of text at `level`, the white space either side of it at `around` (the level the stream resolved it to).
    fn text(at: f64, to: f64, level: u8, around: u8) -> Placed {
        Placed { at, to, level, kind: Kind::Text, before: around, after: around }
    }
    // …and an edge of box `frag`.
    fn edge(at: f64, to: f64, frag: usize, opening: bool, left: bool) -> Placed {
        Placed { at, to, level: 0, kind: Kind::Edge { frag, opening, left, margin: false }, before: 0, after: 0 }
    }

    #[test]
    fn keeps_an_edge_beside_its_content() {
        // An rtl box's edges — its opening one its right, 3 wide, its closing one its left, 10 — around the ltr text it
        // holds (level 2), in an rtl paragraph: one piece, its left edge on the left.
        let order = LineOrder::new(&[edge(0.0, 3.0, 0, true, false), text(3.0, 6.0, 2, 1), edge(6.0, 16.0, 0, false, true)], vec![(0, 0, 3)], &[], 0.0, 16.0, true);
        assert_eq!(order.interval(0, 0, 3, [f64::INFINITY, f64::NEG_INFINITY]), vec![[0.0, 16.0]]);
        assert_eq!(order.place(1), 10.0);
    }

    #[test]
    fn puts_an_edge_beside_the_side_of_its_content_it_is_on() {
        // x [שלום abc] y in an ltr paragraph, the box ltr with a right padding 2 wide: the padding after `abc`, the box's
        // rightmost content, not after the Hebrew it opens with.
        let items = [text(0.0, 1.0, 0, 0), text(2.0, 6.0, 1, 0), text(7.0, 10.0, 0, 0), edge(10.0, 12.0, 0, false, false), text(13.0, 14.0, 0, 0)];
        let order = LineOrder::new(&items, vec![(0, 1, 4)], &[], 0.0, 14.0, false);
        assert_eq!([order.place(1), order.place(2), order.place(3)], [2.0, 7.0, 10.0]);
        // (…the box a fragment for each of its runs, in logical order, the padding with the run it went beside)
        assert_eq!(order.interval(0, 1, 4, [f64::INFINITY, f64::NEG_INFINITY]), vec![[2.0, 6.0], [6.0, 12.0]]);
    }

    #[test]
    fn puts_an_outer_edge_outside_an_inner_one() {
        // [[אב]] in an ltr paragraph, both boxes ltr with a left padding (1 the outer, 2 the inner) and a right one (3, 4).
        let items = [edge(0.0, 1.0, 0, true, true), edge(1.0, 3.0, 1, true, true), text(3.0, 5.0, 1, 0), edge(5.0, 9.0, 1, false, false), edge(9.0, 12.0, 0, false, false)];
        let order = LineOrder::new(&items, vec![(0, 0, 5), (1, 1, 4)], &[], 0.0, 12.0, false);
        assert_eq!((0..5).map(|i| order.place(i)).collect::<Vec<_>>(), [0.0, 1.0, 3.0, 5.0, 9.0]);
    }

    #[test]
    fn puts_an_empty_box_beside_the_text_after_it() {
        // אב [] abc in an rtl paragraph, the empty box's padding 7 wide: left of `abc`, which it is logically before.
        let items = [text(0.0, 2.0, 1, 1), edge(3.0, 10.0, 0, false, true), text(11.0, 14.0, 2, 1)];
        let order = LineOrder::new(&items, vec![(0, 1, 2)], &[], 0.0, 14.0, true);
        assert_eq!(order.place(2), 7.0);
        assert_eq!(order.interval(0, 1, 2, [f64::INFINITY, f64::NEG_INFINITY]), vec![[0.0, 7.0]]);
    }

    #[test]
    fn reverses_an_rtl_line_and_keeps_its_ltr_stretch_in_order() {
        // שלום abc עולם in an rtl paragraph: words at 0..4, 5..8, 9..13 (a unit each), the spaces between — neutrals between
        // R and L, at the paragraph's level.
        let order = LineOrder::new(&[text(0.0, 4.0, 1, 1), text(5.0, 8.0, 2, 1), text(9.0, 13.0, 1, 1)], Vec::new(), &[], 0.0, 13.0, true);
        assert_eq!([order.place(0), order.place(1), order.place(2)], [9.0, 5.0, 0.0]);
        // (…the point at the start of the first word is its right edge)
        assert_eq!(order.point(0.0), 13.0);
        // (…and a box around the last two words a piece each — its two runs — in logical order)
        assert_eq!(order.interval(0, 1, 3, [f64::INFINITY, f64::NEG_INFINITY]), vec![[5.0, 8.0], [0.0, 5.0]]);
        // (…and a zero-width thing at level 1 between the first two words goes between them, past the space it follows)
        assert_eq!(order.markers(&[(1, false, 5.0, 1)]), vec![8.0]);
    }

    #[test]
    fn pulls_what_follows_a_negative_margin_back() {
        // abc [שלום] def in an ltr paragraph, the box's opening margin -5: the Hebrew 5 back over the space before it, and the
        // box's fragment from there — though the space and the Hebrew are both at 4..5 along the line.
        let items = [text(0.0, 3.0, 0, 0), edge(4.0, -1.0, 0, true, true), text(-1.0, 3.0, 1, 0), text(4.0, 7.0, 0, 0)];
        let order = LineOrder::new(&items, vec![(0, 1, 3)], &[], 0.0, 7.0, false);
        assert_eq!([order.place(0), order.place(2), order.place(3)], [0.0, -1.0, 4.0]);
        assert_eq!(order.interval(0, 1, 3, [f64::INFINITY, f64::NEG_INFINITY]), vec![[-1.0, 3.0]]);
    }

    #[test]
    fn hangs_the_white_space_before_a_closing_edge_at_the_lines_end() {
        // אב [] in an rtl paragraph, an rtl box's closing (left) padding 4 wide after a space that hangs: the line is 2 + 4
        // wide, the padding beside the Hebrew.
        let items = [text(0.0, 2.0, 1, 1), edge(3.0, 7.0, 0, false, true)];
        let order = LineOrder::new(&items, vec![(0, 1, 2)], &[], 0.0, 6.0, true);
        assert_eq!([order.place(0), order.place(1)], [4.0, 0.0]);
    }

    #[test]
    fn splits_a_box_the_reordering_separates() {
        // ab c DE F gh in an ltr paragraph, where DE F is right-to-left and a box holds "c DE": once the Hebrew reads right
        // to left, the box is "c " on the left and "DE" at the far end of it.
        let items = [text(0.0, 2.0, 0, 0), text(2.0, 3.0, 0, 0), text(4.0, 6.0, 1, 1), text(6.0, 7.0, 1, 0), text(8.0, 11.0, 0, 0)];
        let order = LineOrder::new(&items, vec![(0, 1, 3)], &[], 0.0, 11.0, false);
        assert_eq!(order.interval(0, 1, 3, [f64::INFINITY, f64::NEG_INFINITY]), vec![[2.0, 4.0], [5.0, 7.0]]);
    }

    fn levels_of(text: &str, ws_mode: u8, rtl: bool, code: u8) -> Levels {
        let texts: Vec<RunText> = vec![Some(text.encode_utf16().collect::<Vec<u16>>().into())];
        let run = Run {
            kind: RUN_TEXT, font: 0, size: 16.0, ls: 0.0, ws: 0.0, line_height: 18.0, asc: 14.0, other_faces: None, metric: 0.0, ws_mode, tab_px: 0.0, tab_min: 0.0,
            line_mode: 0, lands: false, plain: 0.0, isolated: false, block_level: false, central: false, marked: [false; 2], justify: Justify::Auto,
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
