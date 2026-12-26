// The counter styles (CSS Counter Styles 3) — what a counter's value is written as, in a list item's marker and in a
// `counter()` / `counters()`: the predefined ones (§6 and §7, "Simple Predefined Counter Styles"), those an author's
// `@counter-style` rules define (`CounterStyles`), and the anonymous ones `symbols()` makes (§5). Each is a SYSTEM over a
// list of symbols (§3.1), with ranges outside which the value is written in the fallback style, a negative sign for the
// systems that take one, and the prefix and suffix a marker writes round the representation.
//
// A name that names no style is `decimal` (§3.1.1). The complex predefined styles of §7.1 (the Japanese, Korean
// and Chinese longhand forms, `ethiopic-numeric`) are not modeled yet: they write their values as `cjk-decimal` does
// (their fallback outside their range), with their own suffixes.
use std::borrow::Cow;

use rustc_hash::FxHashMap;
use style::counter_style::{CounterBound, CounterStyle, CounterStyleRule, Symbol, SymbolsType};
use style::Atom;

use crate::dom::{NodeId, RealmArena};

#[derive(Clone, Copy, PartialEq)]
enum System {
    Cyclic,
    // (…the value its first symbol is of)
    Fixed(i64),
    Symbolic,
    Alphabetic,
    Numeric,
    Additive,
}

// A style's symbols (for `Additive`, each `weight:symbol`): a predefined style's or a `symbols()`'s, or a rule's own.
#[derive(Clone, PartialEq)]
enum Symbols<'s> {
    Listed(&'s [&'s str]),
    Own(Vec<String>),
}
impl Symbols<'_> {
    fn len(&self) -> usize {
        match self {
            Symbols::Listed(list) => list.len(),
            Symbols::Own(list) => list.len(),
        }
    }
    fn get(&self, i: usize) -> Option<&str> {
        match self {
            Symbols::Listed(list) => list.get(i).copied(),
            Symbols::Own(list) => list.get(i).map(String::as_str),
        }
    }
}

// A counter style: its system and symbols, the values it represents, the sign round a negative one, what a marker writes
// round the representation, the length that is padded to and with what (§3.6 `pad`), and the style of the values it does
// not represent (`decimal` where None).
#[derive(Clone, PartialEq)]
struct Style<'s> {
    system: System,
    symbols: Symbols<'s>,
    ranges: Cow<'s, [(i64, i64)]>,
    negative: [Cow<'s, str>; 2],
    prefix: Cow<'s, str>,
    suffix: Cow<'s, str>,
    pad: (usize, Cow<'s, str>),
    fallback: Option<Atom>,
}

const ANY: &[(i64, i64)] = &[(i64::MIN, i64::MAX)];
const FROM_ZERO: &[(i64, i64)] = &[(0, i64::MAX)];
const POSITIVE: &[(i64, i64)] = &[(1, i64::MAX)];
// The longest representation, in symbols, past which the value is the fallback's: §3.1 lets a UA limit one to no fewer than
// 60, and an unlimited one is a gigabyte for a counter near 2³¹. (Chrome's; Firefox's is longer.)
const LONGEST: usize = 120;
const DOT: &str = ". ";
const COMMA: &str = "\u{3001}";

// The ten digits of each numeric style, `0` to `9`.
const DECIMAL: &[&str] = &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
const ARABIC_INDIC: &[&str] = &["\u{660}", "\u{661}", "\u{662}", "\u{663}", "\u{664}", "\u{665}", "\u{666}", "\u{667}", "\u{668}", "\u{669}"];
const BENGALI: &[&str] = &["\u{9E6}", "\u{9E7}", "\u{9E8}", "\u{9E9}", "\u{9EA}", "\u{9EB}", "\u{9EC}", "\u{9ED}", "\u{9EE}", "\u{9EF}"];
const KHMER: &[&str] = &["\u{17E0}", "\u{17E1}", "\u{17E2}", "\u{17E3}", "\u{17E4}", "\u{17E5}", "\u{17E6}", "\u{17E7}", "\u{17E8}", "\u{17E9}"];
const CJK_DECIMAL: &[&str] = &["\u{3007}", "\u{4E00}", "\u{4E8C}", "\u{4E09}", "\u{56DB}", "\u{4E94}", "\u{516D}", "\u{4E03}", "\u{516B}", "\u{4E5D}"];
const DEVANAGARI: &[&str] = &["\u{966}", "\u{967}", "\u{968}", "\u{969}", "\u{96A}", "\u{96B}", "\u{96C}", "\u{96D}", "\u{96E}", "\u{96F}"];
const GUJARATI: &[&str] = &["\u{AE6}", "\u{AE7}", "\u{AE8}", "\u{AE9}", "\u{AEA}", "\u{AEB}", "\u{AEC}", "\u{AED}", "\u{AEE}", "\u{AEF}"];
const GURMUKHI: &[&str] = &["\u{A66}", "\u{A67}", "\u{A68}", "\u{A69}", "\u{A6A}", "\u{A6B}", "\u{A6C}", "\u{A6D}", "\u{A6E}", "\u{A6F}"];
const KANNADA: &[&str] = &["\u{CE6}", "\u{CE7}", "\u{CE8}", "\u{CE9}", "\u{CEA}", "\u{CEB}", "\u{CEC}", "\u{CED}", "\u{CEE}", "\u{CEF}"];
const LAO: &[&str] = &["\u{ED0}", "\u{ED1}", "\u{ED2}", "\u{ED3}", "\u{ED4}", "\u{ED5}", "\u{ED6}", "\u{ED7}", "\u{ED8}", "\u{ED9}"];
const MALAYALAM: &[&str] = &["\u{D66}", "\u{D67}", "\u{D68}", "\u{D69}", "\u{D6A}", "\u{D6B}", "\u{D6C}", "\u{D6D}", "\u{D6E}", "\u{D6F}"];
const MONGOLIAN: &[&str] = &["\u{1810}", "\u{1811}", "\u{1812}", "\u{1813}", "\u{1814}", "\u{1815}", "\u{1816}", "\u{1817}", "\u{1818}", "\u{1819}"];
const MYANMAR: &[&str] = &["\u{1040}", "\u{1041}", "\u{1042}", "\u{1043}", "\u{1044}", "\u{1045}", "\u{1046}", "\u{1047}", "\u{1048}", "\u{1049}"];
const ORIYA: &[&str] = &["\u{B66}", "\u{B67}", "\u{B68}", "\u{B69}", "\u{B6A}", "\u{B6B}", "\u{B6C}", "\u{B6D}", "\u{B6E}", "\u{B6F}"];
const PERSIAN: &[&str] = &["\u{6F0}", "\u{6F1}", "\u{6F2}", "\u{6F3}", "\u{6F4}", "\u{6F5}", "\u{6F6}", "\u{6F7}", "\u{6F8}", "\u{6F9}"];
const TAMIL: &[&str] = &["\u{BE6}", "\u{BE7}", "\u{BE8}", "\u{BE9}", "\u{BEA}", "\u{BEB}", "\u{BEC}", "\u{BED}", "\u{BEE}", "\u{BEF}"];
const TELUGU: &[&str] = &["\u{C66}", "\u{C67}", "\u{C68}", "\u{C69}", "\u{C6A}", "\u{C6B}", "\u{C6C}", "\u{C6D}", "\u{C6E}", "\u{C6F}"];
const THAI: &[&str] = &["\u{E50}", "\u{E51}", "\u{E52}", "\u{E53}", "\u{E54}", "\u{E55}", "\u{E56}", "\u{E57}", "\u{E58}", "\u{E59}"];
const TIBETAN: &[&str] = &["\u{F20}", "\u{F21}", "\u{F22}", "\u{F23}", "\u{F24}", "\u{F25}", "\u{F26}", "\u{F27}", "\u{F28}", "\u{F29}"];

const LOWER_LATIN: &[&str] = &[
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
];
const UPPER_LATIN: &[&str] = &[
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
];
const LOWER_GREEK: &[&str] = &[
    "\u{3B1}", "\u{3B2}", "\u{3B3}", "\u{3B4}", "\u{3B5}", "\u{3B6}", "\u{3B7}", "\u{3B8}", "\u{3B9}", "\u{3BA}", "\u{3BB}", "\u{3BC}",
    "\u{3BD}", "\u{3BE}", "\u{3BF}", "\u{3C0}", "\u{3C1}", "\u{3C3}", "\u{3C4}", "\u{3C5}", "\u{3C6}", "\u{3C7}", "\u{3C8}", "\u{3C9}",
];
const HIRAGANA: &[&str] = &[
    "あ", "い", "う", "え", "お", "か", "き", "く", "け", "こ", "さ", "し", "す", "せ", "そ", "た", "ち", "つ", "て", "と", "な", "に", "ぬ", "ね",
    "の", "は", "ひ", "ふ", "へ", "ほ", "ま", "み", "む", "め", "も", "や", "ゆ", "よ", "ら", "り", "る", "れ", "ろ", "わ", "ゐ", "ゑ", "を", "ん",
];
const HIRAGANA_IROHA: &[&str] = &[
    "い", "ろ", "は", "に", "ほ", "へ", "と", "ち", "り", "ぬ", "る", "を", "わ", "か", "よ", "た", "れ", "そ", "つ", "ね", "な", "ら", "む", "う",
    "ゐ", "の", "お", "く", "や", "ま", "け", "ふ", "こ", "え", "て", "あ", "さ", "き", "ゆ", "め", "み", "し", "ゑ", "ひ", "も", "せ", "す",
];
const KATAKANA: &[&str] = &[
    "ア", "イ", "ウ", "エ", "オ", "カ", "キ", "ク", "ケ", "コ", "サ", "シ", "ス", "セ", "ソ", "タ", "チ", "ツ", "テ", "ト", "ナ", "ニ", "ヌ", "ネ",
    "ノ", "ハ", "ヒ", "フ", "ヘ", "ホ", "マ", "ミ", "ム", "メ", "モ", "ヤ", "ユ", "ヨ", "ラ", "リ", "ル", "レ", "ロ", "ワ", "ヰ", "ヱ", "ヲ", "ン",
];
const KATAKANA_IROHA: &[&str] = &[
    "イ", "ロ", "ハ", "ニ", "ホ", "ヘ", "ト", "チ", "リ", "ヌ", "ル", "ヲ", "ワ", "カ", "ヨ", "タ", "レ", "ソ", "ツ", "ネ", "ナ", "ラ", "ム", "ウ",
    "ヰ", "ノ", "オ", "ク", "ヤ", "マ", "ケ", "フ", "コ", "エ", "テ", "ア", "サ", "キ", "ユ", "メ", "ミ", "シ", "ヱ", "ヒ", "モ", "セ", "ス",
];
const EARTHLY_BRANCH: &[&str] = &["子", "丑", "寅", "卯", "辰", "巳", "午", "未", "申", "酉", "戌", "亥"];
const HEAVENLY_STEM: &[&str] = &["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸"];

const UPPER_ROMAN: &[&str] = &[
    "1000:M", "900:CM", "500:D", "400:CD", "100:C", "90:XC", "50:L", "40:XL", "10:X", "9:IX", "5:V", "4:IV", "1:I",
];
const LOWER_ROMAN: &[&str] = &[
    "1000:m", "900:cm", "500:d", "400:cd", "100:c", "90:xc", "50:l", "40:xl", "10:x", "9:ix", "5:v", "4:iv", "1:i",
];
const UPPER_ARMENIAN: &[&str] = &[
    "9000:Ք", "8000:Փ", "7000:Ւ", "6000:Ց", "5000:Ր", "4000:Տ", "3000:Վ", "2000:Ս", "1000:Ռ", "900:Ջ", "800:Պ", "700:Չ", "600:Ո",
    "500:Շ", "400:Ն", "300:Յ", "200:Մ", "100:Ճ", "90:Ղ", "80:Ձ", "70:Հ", "60:Կ", "50:Ծ", "40:Խ", "30:Լ", "20:Ի", "10:Ժ", "9:Թ",
    "8:Ը", "7:Է", "6:Զ", "5:Ե", "4:Դ", "3:Գ", "2:Բ", "1:Ա",
];
const LOWER_ARMENIAN: &[&str] = &[
    "9000:ք", "8000:փ", "7000:ւ", "6000:ց", "5000:ր", "4000:տ", "3000:վ", "2000:ս", "1000:ռ", "900:ջ", "800:պ", "700:չ", "600:ո",
    "500:շ", "400:ն", "300:յ", "200:մ", "100:ճ", "90:ղ", "80:ձ", "70:հ", "60:կ", "50:ծ", "40:խ", "30:լ", "20:ի", "10:ժ", "9:թ",
    "8:ը", "7:է", "6:զ", "5:ե", "4:դ", "3:գ", "2:բ", "1:ա",
];
const GEORGIAN: &[&str] = &[
    "10000:ჵ", "9000:ჰ", "8000:ჯ", "7000:ჴ", "6000:ხ", "5000:ჭ", "4000:წ", "3000:ძ", "2000:ც", "1000:ჩ", "900:შ", "800:ყ", "700:ღ",
    "600:ქ", "500:ფ", "400:ჳ", "300:ტ", "200:ს", "100:რ", "90:ჟ", "80:პ", "70:ო", "60:ჲ", "50:ნ", "40:მ", "30:ლ", "20:კ", "10:ი",
    "9:თ", "8:ჱ", "7:ზ", "6:ვ", "5:ე", "4:დ", "3:გ", "2:ბ", "1:ა",
];
const HEBREW: &[&str] = &[
    "10000:י׳", "9000:ט׳", "8000:ח׳", "7000:ז׳", "6000:ו׳", "5000:ה׳", "4000:ד׳", "3000:ג׳", "2000:ב׳", "1000:א׳", "400:ת", "300:ש",
    "200:ר", "100:ק", "90:צ", "80:פ", "70:ע", "60:ס", "50:נ", "40:מ", "30:ל", "20:כ", "19:יט", "18:יח", "17:יז", "16:טז", "15:טו",
    "10:י", "9:ט", "8:ח", "7:ז", "6:ו", "5:ה", "4:ד", "3:ג", "2:ב", "1:א",
];
const DISCLOSURE_CLOSED: &[&str] = &["\u{25B8}"];

impl System {
    // The values a system represents where its `range` is `auto` (§3.5).
    fn ranges(self) -> &'static [(i64, i64)] {
        match self {
            System::Cyclic | System::Fixed(_) | System::Numeric => ANY,
            System::Symbolic | System::Alphabetic => POSITIVE,
            System::Additive => FROM_ZERO,
        }
    }
    // Whether it writes a negative value with a sign (§3.2 "uses a negative sign").
    fn negates(self) -> bool {
        matches!(self, System::Symbolic | System::Alphabetic | System::Numeric | System::Additive)
    }
}
impl<'s> Style<'s> {
    // A style of a system over its symbols, all else as a rule that says no more has it (§3) but the suffix.
    fn of(system: System, symbols: Symbols<'s>, suffix: &'s str) -> Style<'s> {
        Style {
            system,
            symbols,
            ranges: system.ranges().into(),
            negative: ["-".into(), "".into()],
            prefix: "".into(),
            suffix: suffix.into(),
            pad: (0, "".into()),
            fallback: None,
        }
    }
}
fn numeric(symbols: &'static [&'static str]) -> Style<'static> {
    Style::of(System::Numeric, Symbols::Listed(symbols), DOT)
}

// The predefined style `name` names — none for a name §6 does not define.
fn predefined(name: &str) -> Option<Style<'static>> {
    let additive = |symbols, ranges: &'static [(i64, i64)]| Style { ranges: ranges.into(), ..Style::of(System::Additive, Symbols::Listed(symbols), DOT) };
    let alphabetic = |symbols, suffix| Style::of(System::Alphabetic, Symbols::Listed(symbols), suffix);
    let cyclic = |symbol| Style::of(System::Cyclic, Symbols::Listed(symbol), " ");
    Some(match name {
        "decimal" => numeric(DECIMAL),
        "decimal-leading-zero" => Style { pad: (2, "0".into()), ..numeric(DECIMAL) },
        "arabic-indic" => numeric(ARABIC_INDIC),
        "bengali" => numeric(BENGALI),
        "cambodian" | "khmer" => numeric(KHMER),
        "cjk-decimal" => Style { suffix: COMMA.into(), ranges: FROM_ZERO.into(), ..numeric(CJK_DECIMAL) },
        "devanagari" => numeric(DEVANAGARI),
        "gujarati" => numeric(GUJARATI),
        "gurmukhi" => numeric(GURMUKHI),
        "kannada" => numeric(KANNADA),
        "lao" => numeric(LAO),
        "malayalam" => numeric(MALAYALAM),
        "mongolian" => numeric(MONGOLIAN),
        "myanmar" => numeric(MYANMAR),
        "oriya" => numeric(ORIYA),
        "persian" => numeric(PERSIAN),
        "tamil" => numeric(TAMIL),
        "telugu" => numeric(TELUGU),
        "thai" => numeric(THAI),
        "tibetan" => numeric(TIBETAN),
        "lower-roman" => additive(LOWER_ROMAN, &[(1, 3999)]),
        "upper-roman" => additive(UPPER_ROMAN, &[(1, 3999)]),
        "armenian" | "upper-armenian" => additive(UPPER_ARMENIAN, &[(1, 9999)]),
        "lower-armenian" => additive(LOWER_ARMENIAN, &[(1, 9999)]),
        "georgian" => additive(GEORGIAN, &[(1, 19999)]),
        "hebrew" => additive(HEBREW, &[(1, 10999)]),
        "lower-alpha" | "lower-latin" => alphabetic(LOWER_LATIN, DOT),
        "upper-alpha" | "upper-latin" => alphabetic(UPPER_LATIN, DOT),
        "lower-greek" => alphabetic(LOWER_GREEK, DOT),
        "hiragana" => alphabetic(HIRAGANA, COMMA),
        "hiragana-iroha" => alphabetic(HIRAGANA_IROHA, COMMA),
        "katakana" => alphabetic(KATAKANA, COMMA),
        "katakana-iroha" => alphabetic(KATAKANA_IROHA, COMMA),
        "cjk-earthly-branch" => alphabetic(EARTHLY_BRANCH, COMMA),
        "cjk-heavenly-stem" => alphabetic(HEAVENLY_STEM, COMMA),
        "disc" => cyclic(&["\u{2022}"]),
        "circle" => cyclic(&["\u{25E6}"]),
        "square" => cyclic(&["\u{25AA}"]),
        "disclosure-open" => cyclic(&["\u{25BE}"]),
        "disclosure-closed" => cyclic(DISCLOSURE_CLOSED),
        // (…§7.1's complex styles, written as their fallback)
        "japanese-informal" | "japanese-formal" | "simp-chinese-informal" | "simp-chinese-formal" | "trad-chinese-informal"
        | "trad-chinese-formal" | "cjk-ideographic" => return predefined("cjk-decimal"),
        "korean-hangul-formal" | "korean-hanja-informal" | "korean-hanja-formal" => Style { suffix: ", ".into(), ..predefined("cjk-decimal")? },
        "ethiopic-numeric" => Style { suffix: "/ ".into(), ..predefined("cjk-decimal")? },
        _ => return None,
    })
}

// The representation of `value` in a system over `symbols` (§3.1.1–3.1.6), none where the system cannot represent it —
// for the caller to write it in the fallback style. `value` is never negative here but for the cyclic, fixed and symbolic
// systems, which take one as it is.
fn represent(system: System, symbols: &Symbols, value: i64) -> Option<String> {
    let n = symbols.len() as i64;
    let symbol = |i: i64| symbols.get(usize::try_from(i).ok()?);
    // (…digits found last to first)
    let written = |digits: Vec<i64>| digits.into_iter().rev().map(symbol).collect::<Option<String>>();
    match system {
        System::Cyclic => symbol((value - 1).checked_rem_euclid(n)?).map(str::to_owned),
        System::Fixed(first) => symbol(value - first).map(str::to_owned),
        System::Symbolic => {
            let i = value.checked_sub(1).filter(|&i| i >= 0 && n > 0)?;
            let (symbol, times) = (symbol(i % n)?, (i / n + 1) as usize);
            (times <= LONGEST).then(|| symbol.repeat(times))
        }
        System::Alphabetic => {
            if value < 1 || n < 2 {
                return None;
            }
            let mut v = value;
            let mut digits = Vec::new();
            while v != 0 {
                v -= 1;
                digits.push(v % n);
                v /= n;
            }
            written(digits)
        }
        System::Numeric => {
            if n < 2 {
                return None;
            }
            let mut v = value;
            let mut digits = vec![v % n];
            v /= n;
            while v != 0 {
                digits.push(v % n);
                v /= n;
            }
            written(digits)
        }
        System::Additive => {
            let mut tuples = (0..symbols.len()).filter_map(|i| symbols.get(i)?.split_once(':')).filter_map(|(w, s)| Some((w.parse::<i64>().ok()?, s)));
            if value == 0 {
                return tuples.find(|&(w, _)| w == 0).map(|(_, s)| s.to_owned());
            }
            let mut v = value;
            let (mut out, mut length) = (String::new(), 0);
            for (w, s) in tuples.filter(|&(w, _)| w != 0) {
                let times = (v / w) as usize;
                length += times;
                if length > LONGEST {
                    return None;
                }
                out.push_str(&s.repeat(times));
                v %= w;
                if v == 0 {
                    return Some(out);
                }
            }
            None
        }
    }
}

// The counter styles the `@counter-style` rules of the document and of each shadow tree define, by name, each with what it
// extends taken in (§3.1.7): `None` the document's.
#[derive(Default, PartialEq)]
pub(crate) struct CounterStyles(FxHashMap<Option<NodeId>, Defined>);
type Defined = FxHashMap<Atom, Style<'static>>;
impl CounterStyles {
    // …those of the rules each tree has: the document's first, which a shadow tree's rules can extend.
    pub(crate) fn new<'r>(arena: &RealmArena, trees: impl Iterator<Item = (Option<NodeId>, FxHashMap<Atom, &'r CounterStyleRule>)>) -> CounterStyles {
        let mut rules: Vec<_> = trees.filter(|(_, rules)| !rules.is_empty()).collect();
        // (…a tree after those round it)
        rules.sort_by_cached_key(|&(root, _)| std::iter::successors(root, |&root| tree_round(arena, root)).count());
        let mut styles = CounterStyles::default();
        for (root, rules) in rules {
            let round = styles.names(arena, root);
            let mut defined = Defined::default();
            for name in rules.keys() {
                define(name, &rules, &round, &mut defined);
            }
            styles.0.insert(root, defined);
        }
        styles
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    // The styles names find in the tree of the shadow root `root`, or the document's where None.
    pub(crate) fn names(&self, arena: &RealmArena, root: Option<NodeId>) -> Names<'_> {
        let trees = std::iter::successors(Some(root), |&root| root.map(|root| tree_round(arena, root)));
        Names(trees.filter_map(|root| self.0.get(&root)).collect())
    }
}
// The shadow root whose tree the host of `root` is in, none for the document's.
fn tree_round(arena: &RealmArena, root: NodeId) -> Option<NodeId> {
    crate::slots::enclosing_shadow_root(arena, arena.get(root)?.host?)
}

// What a counter style's name names in a tree: a style defined in it, or in the trees round it, innermost first, else a
// predefined one.
#[derive(Clone, Default)]
pub(crate) struct Names<'a>(Vec<&'a Defined>);
impl Names<'_> {
    fn find(&self, name: &Atom) -> Option<Cow<'_, Style<'static>>> {
        self.0.iter().find_map(|defined| defined.get(name)).map(Cow::Borrowed).or_else(|| predefined(name).map(Cow::Owned))
    }
}

// The style the rule `name` of `rules` defines, put in `defined` — and the ones it extends before it: one extending itself, however
// far round, extends `decimal` (§3.1.7), as one extending a name that names none does.
fn define(name: &Atom, rules: &FxHashMap<Atom, &CounterStyleRule>, round: &Names, defined: &mut Defined) {
    use style::counter_style::System as Declared;
    let extended = |name: &Atom| match rules.get(name)?.resolved_system() {
        Declared::Extends(other) => Some(other.0.clone()),
        _ => None,
    };
    // (…from `name` to the first that extends none of the rules here not defined yet)
    let mut chain = vec![name.clone()];
    while let Some(next) = extended(&chain[chain.len() - 1]).filter(|next| rules.contains_key(next) && !defined.contains_key(next)) {
        if let Some(from) = chain.iter().position(|name| *name == next) {
            for name in chain.drain(from..) {
                defined.insert(name.clone(), of_rule(rules[&name], || numeric(DECIMAL)));
            }
            break;
        }
        chain.push(next);
    }
    for name in chain.into_iter().rev() {
        if !defined.contains_key(&name) {
            let base = || {
                let other = extended(&name);
                let found = other.and_then(|other| defined.get(&other).cloned().or_else(|| round.find(&other).map(Cow::into_owned)));
                found.unwrap_or_else(|| numeric(DECIMAL))
            };
            let style = of_rule(rules[&name], base);
            defined.insert(name, style);
        }
    }
}
// A rule's style, over the one it extends (`base`).
fn of_rule(rule: &CounterStyleRule, base: impl FnOnce() -> Style<'static>) -> Style<'static> {
    use style::counter_style::System as Declared;
    let text = |symbol: &Symbol| match symbol {
        Symbol::String(s) => s.to_string(),
        Symbol::Ident(ident) => ident.0.to_string(),
    };
    // (…one the parser resolved, but for the first value of a `fixed` system)
    let integer = |i: &style::values::specified::Integer| i.get().map(i64::from);
    let d = rule.descriptors();
    let system = match rule.resolved_system() {
        Declared::Cyclic => Some(System::Cyclic),
        Declared::Numeric => Some(System::Numeric),
        Declared::Alphabetic => Some(System::Alphabetic),
        Declared::Symbolic => Some(System::Symbolic),
        Declared::Additive => Some(System::Additive),
        Declared::Fixed { first_symbol_value } => Some(System::Fixed(first_symbol_value.as_ref().and_then(integer).unwrap_or(1))),
        Declared::Extends(_) => None,
    };
    let mut style = match system {
        Some(System::Additive) => {
            let tuples = d.additive_symbols.iter().flat_map(|tuples| tuples.0.iter());
            Style::of(System::Additive, Symbols::Own(tuples.map(|t| format!("{}:{}", integer(&t.weight).unwrap_or(0), text(&t.symbol))).collect()), DOT)
        }
        Some(system) => Style::of(system, Symbols::Own(d.symbols.iter().flat_map(|symbols| symbols.0.iter()).map(text).collect()), DOT),
        None => base(),
    };
    if let Some(ranges) = &d.range {
        let bound = |bound: &CounterBound, infinite| match bound {
            CounterBound::Integer(at) => integer(at).unwrap_or(infinite),
            CounterBound::Infinite => infinite,
        };
        // (…none of them `auto`)
        style.ranges = match &ranges.0[..] {
            [] => style.system.ranges().into(),
            ranges => ranges.iter().map(|r| (bound(&r.start, i64::MIN), bound(&r.end, i64::MAX))).collect(),
        };
    }
    if let Some(negative) = &d.negative {
        style.negative = [text(&negative.0).into(), negative.1.as_ref().map_or_else(String::new, text).into()];
    }
    if let Some(prefix) = &d.prefix {
        style.prefix = text(prefix).into();
    }
    if let Some(suffix) = &d.suffix {
        style.suffix = text(suffix).into();
    }
    if let Some(pad) = &d.pad {
        style.pad = (integer(&pad.0).map_or(0, |length| length as usize), text(&pad.1).into());
    }
    if let Some(fallback) = &d.fallback {
        style.fallback = Some(fallback.0.0.clone());
    }
    style
}

// `value` written in a style's way, its ranges, negative sign and pad honoured — and outside those ranges, or where its system
// has none for it, in its fallback's, a chain of them that comes back to one of its own ending in `decimal` (§3.7).
fn generate(style: &Style, value: i64, names: &Names) -> String {
    if let Some(text) = written(style, value) {
        return text;
    }
    let mut tried: Vec<Atom> = Vec::new();
    let mut next = style.fallback.clone();
    while let Some(name) = next.filter(|name| !tried.contains(name)) {
        let Some(style) = names.find(&name) else { break };
        if let Some(text) = written(&style, value) {
            return text;
        }
        next = style.fallback.clone();
        tried.push(name);
    }
    value.to_string()
}
// …None where it is the fallback's to write.
fn written(style: &Style, value: i64) -> Option<String> {
    if !style.ranges.iter().any(|&(from, to)| (from..=to).contains(&value)) {
        return None;
    }
    let negative = value < 0 && style.system.negates();
    let text = represent(style.system, &style.symbols, if negative { value.saturating_neg() } else { value })?;
    let (length, with) = &style.pad;
    if *length == 0 && !negative {
        return Some(text);
    }
    let clusters = |text: &str| {
        let text: Vec<u16> = text.encode_utf16().collect();
        crate::text_selection::cluster_edges(&text, 0, text.len() as u32).filter(|&edge| edge > 0).count()
    };
    let [before, after] = if negative { style.negative.each_ref().map(|sign| &**sign) } else { [""; 2] };
    let missing = length.saturating_sub(clusters(&text) + clusters(before) + clusters(after));
    (missing <= LONGEST).then(|| format!("{before}{}{text}{after}", with.repeat(missing)))
}

// The strings of the anonymous style `symbols()` makes (§5)…
fn anonymous_symbols(symbols: &[Symbol]) -> Vec<&str> {
    symbols
        .iter()
        .filter_map(|s| match s {
            Symbol::String(s) => Some(&**s),
            Symbol::Ident(_) => None,
        })
        .collect()
}
// …and the style itself: its system over them, a space its suffix.
fn anonymous<'s>(ty: SymbolsType, symbols: &'s [&'s str]) -> Style<'s> {
    let system = match ty {
        SymbolsType::Cyclic => System::Cyclic,
        SymbolsType::Numeric => System::Numeric,
        SymbolsType::Alphabetic => System::Alphabetic,
        SymbolsType::Symbolic => System::Symbolic,
        SymbolsType::Fixed => System::Fixed(1),
    };
    Style::of(system, Symbols::Listed(symbols), " ")
}

// What `value` is written as in `style`, its name one of `names` — the representation a `counter()` writes (none for `none`, a
// string the string itself).
pub(crate) fn counter_text(style: &CounterStyle, value: i64, names: &Names) -> String {
    match style {
        CounterStyle::None => String::new(),
        CounterStyle::String(s) => s.to_string(),
        CounterStyle::Name(name) => names.find(&name.0).map_or_else(|| value.to_string(), |style| generate(&style, value, names)),
        CounterStyle::Symbols { ty, symbols } => generate(&anonymous(*ty, &anonymous_symbols(&symbols.0)), value, names),
    }
}

// …and the marker a list item's `list-style-type` makes of its `list-item` counter: the representation between the style's
// prefix and suffix (§3.3, §3.4) — `rtl` an item whose `disclosure-closed` points the other way (§6.1).
pub(crate) fn marker_text(style: &CounterStyle, value: i64, rtl: bool, names: &Names) -> String {
    let marker = |style: &Style| {
        let turned = rtl && style.symbols == Symbols::Listed(DISCLOSURE_CLOSED);
        let text = if turned { "\u{25C2}".to_owned() } else { generate(style, value, names) };
        format!("{}{text}{}", style.prefix, style.suffix)
    };
    match style {
        CounterStyle::Name(name) => marker(&names.find(&name.0).unwrap_or_else(|| Cow::Owned(numeric(DECIMAL)))),
        CounterStyle::Symbols { ty, symbols } => marker(&anonymous(*ty, &anonymous_symbols(&symbols.0))),
        _ => counter_text(style, value, names),
    }
}

// Whether a style's text depends on the value at all: a cyclic style of one symbol does not, so the marker it makes
// needs no counter to be resolved (a `disc` list's).
pub(crate) fn depends_on_value(style: &CounterStyle, names: &Names) -> bool {
    match style {
        CounterStyle::None | CounterStyle::String(_) => false,
        CounterStyle::Name(name) => names.find(&name.0).is_none_or(|s| s.system != System::Cyclic || s.symbols.len() > 1 || s.ranges != ANY),
        CounterStyle::Symbols { ty, symbols } => !(matches!(ty, SymbolsType::Cyclic) && symbols.0.len() <= 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: &str) -> CounterStyle {
        CounterStyle::Name(style::values::CustomIdent(n.into()))
    }

    #[test]
    fn writes_the_predefined_styles() {
        let t = |s: &str, v| counter_text(&name(s), v, &Names::default());
        assert_eq!(t("decimal", 0), "0");
        assert_eq!(t("decimal", -12), "-12");
        assert_eq!(t("decimal-leading-zero", 7), "07");
        assert_eq!(t("decimal-leading-zero", -7), "-7");
        assert_eq!(t("lower-alpha", 1), "a");
        assert_eq!(t("lower-alpha", 27), "aa");
        assert_eq!(t("upper-alpha", 52), "AZ");
        assert_eq!(t("lower-alpha", 0), "0");
        assert_eq!(t("lower-roman", 1994), "mcmxciv");
        assert_eq!(t("upper-roman", 4000), "4000");
        assert_eq!(t("lower-greek", 25), "\u{3B1}\u{3B1}");
        assert_eq!(t("hebrew", 15), "טו");
        assert_eq!(t("armenian", 1), "Ա");
        assert_eq!(t("cjk-decimal", 10), "一〇");
        assert_eq!(t("arabic-indic", 42), "\u{664}\u{662}");
        assert_eq!(t("disc", 5), "\u{2022}");
        assert_eq!(t("no-such-style", 3), "3");
        assert_eq!(marker_text(&name("decimal"), 3, false, &Names::default()), "3. ");
        assert_eq!(marker_text(&name("disc"), 3, false, &Names::default()), "\u{2022} ");
        assert_eq!(marker_text(&name("hiragana"), 2, false, &Names::default()), "い\u{3001}");
        assert_eq!(marker_text(&name("disclosure-closed"), 1, true, &Names::default()), "\u{25C2} ");
        assert_eq!(marker_text(&name("korean-hanja-formal"), 3, false, &Names::default()), "三, ");
        let symbols = |ty, list: &[&str], v| generate(&anonymous(ty, list), v, &Names::default());
        assert_eq!(symbols(SymbolsType::Alphabetic, &["a", "b"], 3), "aa");
        assert_eq!(symbols(SymbolsType::Alphabetic, &["a", "b"], -1), "-1");
        assert_eq!(symbols(SymbolsType::Symbolic, &["*"], 3), "***");
        assert_eq!(symbols(SymbolsType::Symbolic, &["*"], 2_147_483_647), "2147483647");
        assert!(!depends_on_value(&name("disc"), &Names::default()));
        assert!(depends_on_value(&name("decimal"), &Names::default()));
    }
}
