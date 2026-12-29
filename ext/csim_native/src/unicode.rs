// The Unicode classes native asks of a character, as a regex spells them — IndexedDB's key paths `\p{ID_Start}` /
// `\p{ID_Continue}`, and the general categories layout asks: `\p{M}`, by which
// `font::zero_width` decides whether a character at or above U+0300 is zero-width, `\p{Mc}`, the marks of those that
// are not, and `\p{L}` / `\p{N}`, which `layout::hyphen_breaks_after`
// reads a hyphen's neighbours by.
//
// The classes come from regex-syntax — the regex parsed rather than reimplemented — and NOT from Rust std's
// `char::is_alphabetic` / `is_numeric`. FOUR Unicode versions live in this process (the engine's, Ruby's, Rust
// std's and regex-syntax's) and they move independently: rustc 1.98 knows 4662 code points this V8 does not, and an
// `is_letter` built on it broke a line after a hyphen that the engine's classes keep whole, with the answer
// depending on the toolchain the extension happened to be built with. `char::is_alphanumeric` is wrong for a second
// reason — it is Alphabetic ∪ N, which reads a COMBINING MARK as a letter where `\p{L}` does not.
//
// WHAT THIS PINS US TO, plainly: the classes are regex-syntax's UCD snapshot (16.0.0 as vendored), not the
// engine's. They agree today — every range of every class — and `class_ranges` below exists so that
// `spec/native_layout_text_spec.rb` can keep proving it against the engine's own answer. But when the engine
// picks up a Unicode release first, there is no local fix: the two disagree on every code point the release
// added (4699 of them for Unicode 17), and until regex-syntax ships a matching snapshot layout and the JS text
// metrics read THOSE CHARACTERS DIFFERENTLY — a red spec is the symptom, not the whole cost. The alternative
// (generating the tables from the engine) has no such wait but carries 864 lines of table; the trade was made
// deliberately.
use regex_syntax::hir::{Class, HirKind};
use std::sync::LazyLock;

// One static per class, so the pattern and the table it fills are named together exactly once: writing the
// pair out at each call site let a typo pick the wrong class, and — because the table is built on FIRST use —
// which answer you got would then depend on whether layout or the drift check ran first.
static MARKS: LazyLock<Vec<(u32, u32)>> = LazyLock::new(|| ranges(r"\p{M}"));
static SPACING_MARKS: LazyLock<Vec<(u32, u32)>> = LazyLock::new(|| ranges(r"\p{Mc}"));
static LETTERS: LazyLock<Vec<(u32, u32)>> = LazyLock::new(|| ranges(r"\p{L}"));
static NUMBERS: LazyLock<Vec<(u32, u32)>> = LazyLock::new(|| ranges(r"\p{N}"));
// (…and the two an ECMAScript identifier is spelled by, which IndexedDB's key paths are: `idb::KeyPath::is_valid`)
static ID_START: LazyLock<Vec<(u32, u32)>> = LazyLock::new(|| ranges(r"\p{ID_Start}"));
static ID_CONTINUE: LazyLock<Vec<(u32, u32)>> = LazyLock::new(|| ranges(r"\p{ID_Continue}"));

// (…and what emphasis marks are not put on: `emphasis::is_marked`)
static UNEMPHASIZED: LazyLock<Vec<(u32, u32)>> = LazyLock::new(|| ranges(r"[\p{Z}\p{P}\p{Cc}\p{Cf}\p{Cn}]"));

// A class's code-point ranges: ascending and disjoint, which is what `in_ranges`' binary search needs, and
// non-adjacent besides — regex-syntax canonicalises a `ClassUnicode` on construction (`Interval::canonicalize`
// sorts and merges), so both hold by construction rather than by inspection.
fn ranges(pattern: &'static str) -> Vec<(u32, u32)> {
    // The pattern is a literal above, so a failure here means the crate was built without
    // `regex-syntax/unicode-gencat` — a build misconfiguration, not an input a caller can recover from. `init`
    // forces every table so that it lands at `require`, where magnus catches the unwind and Ruby reports the
    // message with a backtrace (measured: a `fatal` naming the missing feature). Left to the LAYOUT path it
    // would instead unwind through a V8 `extern "C"` callback, which aborts the process with no Ruby frame.
    let hir = regex_syntax::parse(pattern)
        .unwrap_or_else(|e| panic!("csim_native needs regex-syntax/unicode-gencat: {pattern} → {e}"));
    match hir.into_kind() {
        HirKind::Class(Class::Unicode(cu)) => cu.iter().map(|r| (r.start() as u32, r.end() as u32)).collect(),
        other => panic!("{pattern} is not a unicode class: {other:?}"),
    }
}

// Build them all now, while a panic is still a load-time failure the caller can read. ~4.4µs.
pub(crate) fn init() {
    LazyLock::force(&MARKS);
    LazyLock::force(&SPACING_MARKS);
    LazyLock::force(&LETTERS);
    LazyLock::force(&NUMBERS);
    LazyLock::force(&ID_START);
    LazyLock::force(&ID_CONTINUE);
    LazyLock::force(&UNEMPHASIZED);
}

pub(crate) fn is_combining_mark(cp: u32) -> bool {
    in_ranges(&MARKS, cp)
}
pub(crate) fn is_spacing_mark(cp: u32) -> bool {
    in_ranges(&SPACING_MARKS, cp)
}
// …or an enclosing one (`\p{Me}`), round what it is on.
pub(crate) fn is_enclosing_mark(cp: u32) -> bool {
    use icu_properties::props::GeneralCategory;
    icu_properties::CodePointMapData::<GeneralCategory>::new().get32(cp) == GeneralCategory::EnclosingMark
}
pub(crate) fn is_id_start(cp: u32) -> bool {
    in_ranges(&ID_START, cp)
}
pub(crate) fn is_id_continue(cp: u32) -> bool {
    in_ranges(&ID_CONTINUE, cp)
}
pub(crate) fn is_unemphasized(cp: u32) -> bool {
    in_ranges(&UNEMPHASIZED, cp)
}
pub(crate) fn is_letter(cp: u32) -> bool {
    in_ranges(&LETTERS, cp)
}
pub(crate) fn is_number(cp: u32) -> bool {
    in_ranges(&NUMBERS, cp)
}
// …and whether it is a digit of a decimal system (UAX #14's NU).
pub(crate) fn is_digit(cp: u32) -> bool {
    icu_properties::CodePointMapData::<icu_properties::props::LineBreak>::new().get32(cp) == icu_properties::props::LineBreak::Numeric
}
// Whether a line may break on either side of `cp` as of an ideograph (UAX #14's ID, and the emoji that take a modifier, EB).
pub(crate) fn is_ideographic(cp: u32) -> bool {
    use icu_properties::props::LineBreak as Lb;
    matches!(icu_properties::CodePointMapData::<Lb>::new().get32(cp), Lb::Ideographic | Lb::EBase)
}
// Whether a justified line has room beside `cp` as beside an ideograph (CSS Text 3 §7.3, "auto"): a kana, fullwidth punctuation, and the
// symbols and pictographs Chrome counts among them, whose table this is (159, read off its lines: `a` before each, `b` after it).
// Firefox has fewer, and those in Chinese and Japanese alone.
pub(crate) fn is_spread(cp: u32) -> bool {
    cp >= 0x2C7 && in_ranges(&SPREAD, cp)
}
#[rustfmt::skip]
const SPREAD: [(u32, u32); 133] = [
    (0x2C7, 0x2C7), (0x2CA, 0x2CB), (0x2D9, 0x2D9), (0x2020, 0x2021), (0x2030, 0x2030), (0x203B, 0x203C), (0x2042, 0x2042),
    (0x2047, 0x2049), (0x2051, 0x2051), (0x2100, 0x2100), (0x2103, 0x2103), (0x2105, 0x2105), (0x2109, 0x210A), (0x2113, 0x2113),
    (0x2116, 0x2116), (0x2121, 0x2121), (0x212B, 0x212B), (0x213B, 0x213B), (0x2150, 0x2152), (0x2156, 0x215A), (0x2160, 0x216B),
    (0x2170, 0x217B), (0x217F, 0x217F), (0x2189, 0x2189), (0x2194, 0x2195), (0x2307, 0x2307), (0x2312, 0x2312), (0x231A, 0x231B),
    (0x23BE, 0x23CC), (0x23CE, 0x23CE), (0x23E9, 0x23EC), (0x23F0, 0x23F0), (0x23F3, 0x23F3), (0x2423, 0x2423), (0x2460, 0x2492),
    (0x249C, 0x24FF), (0x25A0, 0x25A2), (0x25AA, 0x25AB), (0x25B1, 0x25B3), (0x25B6, 0x25B7), (0x25BC, 0x25BD), (0x25C0, 0x25C1),
    (0x25C6, 0x25C7), (0x25C9, 0x25C9), (0x25CB, 0x25CC), (0x25CE, 0x25D3), (0x25E2, 0x25E6), (0x25EF, 0x25EF), (0x25FD, 0x25FE),
    (0x2600, 0x2603), (0x2605, 0x2606), (0x260E, 0x260E), (0x2614, 0x2617), (0x261D, 0x261D), (0x2620, 0x2620), (0x2640, 0x2640),
    (0x2642, 0x2642), (0x2648, 0x2653), (0x2660, 0x266F), (0x2672, 0x267D), (0x267F, 0x267F), (0x2693, 0x2693), (0x2695, 0x2696),
    (0x26A0, 0x26A1), (0x26A7, 0x26A7), (0x26AA, 0x26AB), (0x26BD, 0x26BE), (0x26C4, 0x26C5), (0x26CE, 0x26CE), (0x26D3, 0x26D4),
    (0x26EA, 0x26EA), (0x26F2, 0x26F3), (0x26F5, 0x26F5), (0x26F9, 0x26FA), (0x26FD, 0x26FD), (0x2705, 0x2705), (0x2708, 0x2708),
    (0x270A, 0x270D), (0x2713, 0x2713), (0x271A, 0x271A), (0x2728, 0x2728), (0x273F, 0x2740), (0x2744, 0x2744), (0x274C, 0x274C),
    (0x274E, 0x274E), (0x2753, 0x2757), (0x2763, 0x2764), (0x2776, 0x277F), (0x2795, 0x2797), (0x27A1, 0x27A1), (0x27B0, 0x27B0),
    (0x27BF, 0x27BF), (0x2B1A, 0x2B1C), (0x2B50, 0x2B50), (0x2B55, 0x2B55), (0x2E80, 0x2FDF), (0x2FF0, 0x3029), (0x3031, 0x3098),
    (0x309B, 0x312F), (0x3190, 0x31EF), (0x3200, 0x9FFF), (0xF900, 0xFAFF), (0xFE10, 0xFE12), (0xFE19, 0xFE19), (0xFE30, 0xFE6F),
    (0xFF00, 0xFF0C), (0xFF0E, 0xFF1A), (0xFF1D, 0xFF1D), (0xFF1F, 0xFF9D), (0xFFA1, 0xFFEF), (0x1B000, 0x1B12F), (0x1B170, 0x1B2FF),
    (0x1F004, 0x1F004), (0x1F0CF, 0x1F0CF), (0x1F100, 0x1F100), (0x1F110, 0x1F129), (0x1F130, 0x1F149), (0x1F150, 0x1F169),
    (0x1F170, 0x1F189), (0x1F18E, 0x1F18E), (0x1F191, 0x1F19A), (0x1F1E6, 0x1F3FA), (0x1F400, 0x1F6FF), (0x1F7E0, 0x1F7EB),
    (0x1F7F0, 0x1F7F0), (0x1F900, 0x1F9FF), (0x1FA70, 0x1FA7C), (0x1FA80, 0x1FA8A), (0x1FA8E, 0x1FAC6), (0x1FAC8, 0x1FADC),
    (0x1FADF, 0x1FAEA), (0x1FAEF, 0x1FAF8), (0x20000, 0x3FFFF),
];
// The Script of `cp` (UAX #24) — None for Common and Inherited, which every script's text shares: where one script's
// text meets another's, a caret moving by words finds a word's edge (Chrome: `희진DJ` is two words).
pub(crate) fn script(cp: u32) -> Option<icu_properties::props::Script> {
    use icu_properties::props::Script;
    match icu_properties::CodePointMapData::<Script>::new().get32(cp) {
        Script::Common | Script::Inherited => None,
        script => Some(script),
    }
}
// Whether `cp` is of a cursive script: one of those Chrome and Firefox take for one, which leave out some that Unicode gives a
// Joining_Type (Adlam, Sogdian, Manichaean) — or, of no one script, an Arabic-Indic digit or the stroke that prolongs a join
// (U+0640).
pub(crate) fn is_cursive(cp: u32) -> bool {
    use icu_properties::props::Script;
    let cursive = |script| {
        matches!(
            script,
            Script::Arabic | Script::Syriac | Script::Nko | Script::Mandaic | Script::Mongolian | Script::PhagsPa | Script::HanifiRohingya
        )
    };
    cp >= 0x600 && (matches!(cp, 0x640 | 0x660..=0x669) || script(cp).is_some_and(cursive))
}
// `c` in title case (Unicode's Titlecase_Mapping, which the standard library has only for its nightly compilers): its
// uppercase, the first letter of it where that is several — but the digraphs that have a third form (`ǆ` to `ǅ`), a Greek
// letter with an iota subscript, which keeps it, and a Georgian one, which is as it is.
pub(crate) fn titlecase(c: char) -> impl Iterator<Item = char> {
    let one = match c {
        '\u{1C4}'..='\u{1C6}' => Some('\u{1C5}'),
        '\u{1C7}'..='\u{1C9}' => Some('\u{1C8}'),
        '\u{1CA}'..='\u{1CC}' => Some('\u{1CB}'),
        '\u{1F1}'..='\u{1F3}' => Some('\u{1F2}'),
        '\u{10D0}'..='\u{10FF}' => Some(c),
        '\u{1F80}'..='\u{1FAF}' => char::from_u32(c as u32 | 8),
        '\u{1FB3}' | '\u{1FC3}' | '\u{1FF3}' => char::from_u32(c as u32 + 9),
        '\u{1FBC}' | '\u{1FCC}' | '\u{1FFC}' => Some(c),
        _ => None,
    };
    // (…`ŉ` an apostrophe and its letter)
    let capitals = if c == '\u{149}' { 2 } else { 1 };
    let rest = move |(i, u): (usize, char)| match u {
        '\u{399}' if i > 0 => '\u{345}',
        _ if i >= capitals => u.to_lowercase().next().unwrap_or(u),
        _ => u,
    };
    one.into_iter().chain(c.to_uppercase().enumerate().map(rest).filter(move |_| one.is_none()))
}
// Whether `c` stands upright in a vertical line of `text-orientation: mixed` (UAX #50, its Vertical_Orientation U or Tu:
// CSS Writing Modes 4 §5.1).
pub(crate) fn upright_in_vertical(c: char) -> bool {
    use icu_properties::props::VerticalOrientation;
    let orientation = icu_properties::CodePointMapData::<VerticalOrientation>::new().get(c);
    matches!(orientation, VerticalOrientation::Upright | VerticalOrientation::TransformedUpright)
}
// Whether `cp`'s script is written without spaces between its words, which a dictionary finds (ICU4X's segmenter):
// Han, Hiragana, Katakana, Thai, Lao, Khmer, Myanmar.
pub(crate) fn segmented_by_dictionary(cp: u32) -> bool {
    use icu_properties::props::Script;
    matches!(
        icu_properties::CodePointMapData::<Script>::new().get32(cp),
        Script::Han | Script::Hiragana | Script::Katakana | Script::Thai | Script::Lao | Script::Khmer | Script::Myanmar
    )
}
// Extended_Pictographic (UAX #29): what a ZERO WIDTH JOINER joins into one grapheme cluster — an emoji ZWJ sequence
// (GB11) — and nothing else does.
pub(crate) fn is_extended_pictographic(cp: u32) -> bool {
    icu_properties::CodePointSetData::new::<icu_properties::props::ExtendedPictographic>().contains32(cp)
}
// …or a character that has an emoji presentation to ask for: those, and a keycap's (UTS #51 `emoji_keycap_sequence`).
pub(crate) fn is_emoji_base(cp: u32) -> bool {
    matches!(cp, 0x23 | 0x2A | 0x30..=0x39) || is_extended_pictographic(cp)
}

// A currency sign, a percent sign or another that an amount is written with (UAX #14's PR and PO).
pub(crate) fn is_sign(cp: u32) -> bool {
    use icu_properties::props::LineBreak as Lb;
    matches!(icu_properties::CodePointMapData::<Lb>::new().get32(cp), Lb::PrefixNumeric | Lb::PostfixNumeric)
}

// How strict the rules of a text's line breaks are: its `line-break` (CSS Text 3 §5.3), the `normal` and `loose` ones of a text
// in Chinese or Japanese (`Cjk`) apart. `auto`'s are `Usual`, the ones the rest of this file has, and `normal`'s in any other
// language are the same (Firefox 162 and, but in Korean, where it goes by the rules of the two, and for its `auto` in Chinese, which
// goes by `normal`'s, Chrome 159; 2026-12-28).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Strictness {
    Usual,
    Strict,
    Normal,
    NormalCjk,
    Loose,
    LooseCjk,
    Anywhere,
}
impl Strictness {
    pub(crate) const ALL: [Strictness; 7] = {
        use Strictness::*;
        [Usual, Strict, Normal, NormalCjk, Loose, LooseCjk, Anywhere]
    };
    // …of a text in Chinese or Japanese.
    pub(crate) fn in_cjk(self) -> Strictness {
        match self {
            Strictness::Normal => Strictness::NormalCjk,
            Strictness::Loose => Strictness::LooseCjk,
            other => other,
        }
    }
    pub(crate) fn is_loose(self) -> bool {
        matches!(self, Strictness::Loose | Strictness::LooseCjk)
    }
    // The classes `prev` and `next`, of the classes `[p, n]`, are taken for: a character the rules allow a break beside for an
    // ideograph, a small kana or a prolonged sound mark for a nonstarter where they are strict — none where a break is allowed whatever
    // the two are.
    fn classes(self, prev: u32, next: u32, [p, n]: [icu_properties::props::LineBreak; 2]) -> Option<[icu_properties::props::LineBreak; 2]> {
        use icu_properties::props::{EastAsianWidth, LineBreak as Lb};
        let wide = |cp: u32| {
            let width = icu_properties::CodePointMapData::<EastAsianWidth>::new().get32(cp);
            matches!(width, EastAsianWidth::Ambiguous | EastAsianWidth::Fullwidth | EastAsianWidth::Wide)
        };
        let loose = self.is_loose();
        if self == Strictness::Anywhere || loose && p == Lb::Inseparable && n == Lb::Inseparable {
            return None;
        }
        let breaks_before = match next {
            // (…the hyphens of CJK)
            0x301C | 0x30A0 => matches!(self, Strictness::NormalCjk | Strictness::LooseCjk),
            // (…the iteration marks)
            0x3005 | 0x303B | 0x309D | 0x309E | 0x30FD | 0x30FE => loose,
            // (…the centred punctuation)
            0x30FB | 0xFF1A | 0xFF1B | 0xFF65 | 0x203C | 0x2047..=0x2049 | 0xFF01 | 0xFF1F => self == Strictness::LooseCjk,
            // (…and the other hyphens, after an ideograph or a kana alone)
            0x2010 | 0x2013 => self == Strictness::LooseCjk && matches!(p, Lb::Ideographic | Lb::ConditionalJapaneseStarter),
            _ => self == Strictness::LooseCjk && n == Lb::PostfixNumeric && wide(next),
        };
        // (…a sign of an amount before such a character no longer one: `$々`)
        let breaks_after = p == Lb::PrefixNumeric && (breaks_before || self == Strictness::LooseCjk && wide(prev));
        Some([(p, breaks_after), (n, breaks_before)].map(|(class, breaks)| match class {
            _ if breaks => Lb::Ideographic,
            Lb::ConditionalJapaneseStarter if self == Strictness::Strict => Lb::Nonstarter,
            class => class,
        }))
    }
}

// Whether `cp` is a Han character or a kana with no more to it — nothing that joins what is before it (UAX #29), and of the classes
// `Ideographic` and `ConditionalJapaneseStarter` alone (UAX #14), which nothing glues to the other but where `Strict` has the
// second for a nonstarter: what nearly all of a Japanese or a Chinese text is, told by its code point with no table read.
pub(crate) fn is_plain_cjk(cp: u32) -> bool {
    matches!(cp, 0x3041..=0x3096 | 0x30A1..=0x30FA | 0x4E00..=0x9FFF)
}

// Whether UAX #14 forbids a line break between `prev` and `next` even where `word-break: break-all` has made every
// letter breakable (which it does by reading letters and digits as ideographs, CSS Text 3 §5.2 — the PUNCTUATION keeps
// its rules, as it does beside an ideograph anywhere): none BEFORE a closing mark, `!` / `?`, an infix separator or a `/`
// (LB13), a hyphen, another character one breaks after or a `々` / `・` / `〜` (LB21), an ellipsis (LB22), none AFTER an
// opening one (LB14), none on either side of a quotation mark (LB19) or a word joiner (LB11), none before a combining mark
// or on either side of a joiner (LB8a, LB9, which bind one across an element boundary too), none around a no-break space
// (LB12, LB12a — whose break before one survives only after a space, a hyphen or a break-after character), and none after a
// currency sign or before a `%` / `°` beside what an amount is written with, no other sign (LB23a / LB25, with letters read as
// ideographs: `ab$cd` is "ab" / "$cd"), nor between two em dashes (LB17), nor before a Hebrew letter after a slash (LB21b).
// Chrome: `abc.` in 30px under break-all is "ab" / "c.", not "abc" / ".".
pub(crate) fn line_break_glues(prev: u32, next: u32, strictness: Strictness) -> bool {
    use icu_properties::props::LineBreak as Lb;
    if strictness != Strictness::Strict && is_plain_cjk(prev) && is_plain_cjk(next) {
        return false;
    }
    let classes = icu_properties::CodePointMapData::<Lb>::new();
    // (…a mark of a script a dictionary breaks one as any other: LB1)
    let class = |cp: u32| match classes.get32(cp) {
        Lb::ComplexContext if is_combining_mark(cp) => Lb::CombiningMark,
        class => class,
    };
    let (mut p, mut n) = (class(prev), class(next));
    if strictness != Strictness::Usual {
        (p, n) = match strictness.classes(prev, next, [p, n]) {
            Some([p, n]) => (p, n),
            None => return false,
        };
    }
    // (…nothing glues to a zero-width space: LB8)
    if p == Lb::ZWSpace {
        return false;
    }
    let sign = |class: Lb| matches!(class, Lb::PrefixNumeric | Lb::PostfixNumeric);
    let amount = |class: Lb| {
        !sign(class)
            && !matches!(
                class,
                Lb::Space
                    | Lb::BreakAfter
                    | Lb::Hyphen
                    | Lb::UnambiguousHyphen
                    | Lb::BreakBoth
                    | Lb::InfixNumeric
                    | Lb::BreakSymbols
                    | Lb::Exclamation
                    | Lb::Nonstarter
                    | Lb::Inseparable
            )
    };
    matches!(p, Lb::OpenPunctuation | Lb::Quotation | Lb::Glue | Lb::WordJoiner | Lb::ZWJ)
        || (p == Lb::PrefixNumeric && !sign(n) && n != Lb::BreakBoth)
        || (p == Lb::BreakSymbols && n == Lb::HebrewLetter)
        || (p == Lb::BreakBoth && n == Lb::BreakBoth)
        || (n == Lb::PostfixNumeric && amount(p))
        || matches!(
            n,
            Lb::ClosePunctuation
                | Lb::CloseParenthesis
                | Lb::Exclamation
                | Lb::InfixNumeric
                | Lb::BreakSymbols
                | Lb::Hyphen
                | Lb::UnambiguousHyphen
                | Lb::BreakAfter
                | Lb::Nonstarter
                | Lb::Inseparable
                | Lb::Quotation
                | Lb::WordJoiner
                | Lb::CombiningMark
                | Lb::ZWJ
                | Lb::ZWSpace
        )
        || (n == Lb::Glue && !matches!(p, Lb::Space | Lb::BreakAfter | Lb::Hyphen | Lb::UnambiguousHyphen))
}

// …and whether `prev` is a sign of an amount before which a letter or a digit goes on (LB24, LB25), which a full-width one of
// them does not part from it for all it is as wide as an ideograph: `％5`, `￠a`. (Not between the characters of
// `word-break: break-all`, which are ideographs to it.)
pub(crate) fn sign_joins(prev: u32, next: u32) -> bool {
    use icu_properties::props::LineBreak as Lb;
    let classes = icu_properties::CodePointMapData::<Lb>::new();
    classes.get32(prev) == Lb::PostfixNumeric && matches!(classes.get32(next), Lb::Alphabetic | Lb::HebrewLetter | Lb::Numeric)
}

// Whether `word-break: keep-all` allows no line break between `prev` and `next`: two letters or numbers, or two characters of the
// classes of theirs and of the ideographs', an emoji among them, but for those of a script a dictionary breaks (CSS Text 3 §5.2;
// Chrome breaks beside an emoji and a `／`, Firefox after a `々` — and so both between the two).
pub(crate) fn keeps_together(prev: u32, next: u32) -> bool {
    use icu_properties::props::LineBreak as Lb;
    let class = |cp| icu_properties::CodePointMapData::<Lb>::new().get32(cp);
    let pair = [prev, next];
    pair.iter().all(|&cp| (is_letter(cp) || is_number(cp)) && class(cp) != Lb::ComplexContext)
        || pair.iter().all(|&cp| matches!(class(cp), Lb::Numeric | Lb::Alphabetic | Lb::Ambiguous | Lb::Ideographic))
}

// The first STRONG directional character of a text (HTML §3.2.6.4, `dir=auto`): Some(true) for one of Bidi_Class R or AL,
// Some(false) for L, None where there is none. The Unicode Bidi_Class itself — the style engine's `:dir()` asks it here,
// so the answer is the spec's and there is one: an Arabic-Indic
// digit (AN), a Hebrew point (NSM) and a leading LRM (L) are what Chrome and Firefox make of them, where a script
// approximation calls the first two right-to-left and the third nothing.
pub(crate) fn first_strong_direction(units: &[u16]) -> Option<bool> {
    use icu_properties::props::BidiClass;
    let classes = icu_properties::CodePointMapData::<BidiClass>::new();
    char::decode_utf16(units.iter().copied()).find_map(|c| match classes.get(c.ok()?) {
        BidiClass::LeftToRight => Some(false),
        BidiClass::RightToLeft | BidiClass::ArabicLetter => Some(true),
        _ => None,
    })
}

fn in_ranges(table: &[(u32, u32)], cp: u32) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

// The tables themselves, for the drift check: `Capybara::Simulated::Native.unicode_class_ranges('L')` answers
// what regex-syntax compiled in, and the spec compares it to what the JS engine (V8) answers for
// `/^\p{L}$/u`. It hands back the SAME statics the layout path reads, so what the spec proves is what layout
// uses. This is a seam for a production invariant, not a test fixture — nothing else in the driver reads it.
pub(crate) fn class_ranges(ruby: &magnus::Ruby, klass: String) -> Result<Vec<(u32, u32)>, magnus::Error> {
    let table: &[(u32, u32)] = match klass.as_str() {
        "M" => &MARKS,
        "Mc" => &SPACING_MARKS,
        "L" => &LETTERS,
        "N" => &NUMBERS,
        "ID_Start" => &ID_START,
        "ID_Continue" => &ID_CONTINUE,
        other => {
            return Err(magnus::Error::new(
                ruby.exception_arg_error(),
                format!("unknown class {other:?} (M, Mc, L, N, ID_Start or ID_Continue)"),
            ));
        }
    };
    Ok(table.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use icu_properties::CodePointMapData;
    use icu_properties::props::{GraphemeClusterBreak, LineBreak};

    // …and what `is_plain_cjk` says of its characters, by the tables it stands for.
    #[test]
    fn a_plain_cjk_character_joins_and_glues_to_no_other() {
        let mut classes = Vec::new();
        for cp in (0..=0x10FFFF).filter(|&cp| is_plain_cjk(cp)) {
            assert!(!is_combining_mark(cp), "{cp:X}");
            assert_eq!(CodePointMapData::<GraphemeClusterBreak>::new().get32(cp), GraphemeClusterBreak::Other, "{cp:X}");
            let class = CodePointMapData::<LineBreak>::new().get32(cp);
            assert!(matches!(class, LineBreak::Ideographic | LineBreak::ConditionalJapaneseStarter), "{cp:X}");
            if !classes.contains(&class) {
                classes.push(class);
            }
        }
        assert_eq!(classes.len(), 2);
        // (…the ones a table is read for, of the same classes)
        for (prev, next) in [(0x3400, 0x3400), (0x30FC, 0x3400), (0x3400, 0x30FC), (0x30FC, 0x30FC)] {
            for strictness in Strictness::ALL.into_iter().filter(|&strictness| strictness != Strictness::Strict) {
                assert!(!line_break_glues(prev, next, strictness), "{prev:X} {next:X} {strictness:?}");
            }
        }
        assert!(line_break_glues(0x3042, 0x3041, Strictness::Strict));
    }
}
