// The case `text-transform` puts text in (CSS Text 3 §2.1): Unicode's full case mappings, `capitalize` the title case of the
// first letter of each word, and what a language has of its own — Turkish and Azeri their dotted and dotless i, Lithuanian the
// dot an i keeps under an accent, Greek its capitals without accents, Dutch its `IJ` — as Chrome, by ICU's rules, has them.
// Firefox alike but where the examples of spec/text_transform_language_spec.rb say otherwise.

use std::rc::Rc;

use icu_properties::props::{CanonicalCombiningClass, CaseIgnorable, Cased as CasedLetter, SoftDotted, WordBreak};
use icu_properties::{CodePointMapData, CodePointSetData};
use style::values::computed::text::TextTransform;

use crate::dom::{NodeId, RealmArena};

// The languages with case mappings of their own.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Language {
    Other,
    Turkic,
    Lithuanian,
    Greek,
    Dutch,
}
impl Language {
    // …by a language tag's primary subtag.
    fn of_tag(tag: &str) -> Language {
        let primary = tag.split('-').next().unwrap_or_default();
        let is = |code: &str| primary.eq_ignore_ascii_case(code);
        if is("tr") || is("az") {
            Language::Turkic
        } else if is("lt") {
            Language::Lithuanian
        } else if is("el") {
            Language::Greek
        } else if is("nl") {
            Language::Dutch
        } else {
            Language::Other
        }
    }
    // The language of what is in `id`: an element, or a generated box of one.
    pub(crate) fn of(arena: &RealmArena, id: NodeId) -> Language {
        arena.language_of(crate::geometry::originating_element(arena, id)).map_or(Language::Other, Language::of_tag)
    }
}

// Text in the case it is laid out in, and where in what it was made from each of its units is from — then where that ends —
// none where one is in the place of one.
pub(crate) struct Cased {
    pub(crate) text: Vec<u16>,
    pub(crate) from: Option<Rc<[u32]>>,
}

pub(crate) fn changes_case(transform: TextTransform) -> bool {
    transform.intersects(TextTransform::CASE_TRANSFORMS)
}
// `text` as `transform` has it in `language`, `at_word` whether it starts a word: none where that changes nothing.
pub(crate) fn cased(text: &[u16], transform: TextTransform, language: impl FnOnce() -> Language, at_word: bool) -> Option<Cased> {
    mapped(text, transform, language, at_word, false)
}
// …but what takes another number of units for its other case (`ß`) left as it is, for a text laid out beside another of the same
// length.
pub(crate) fn cased_in_place(text: &[u16], transform: TextTransform, language: impl FnOnce() -> Language, at_word: bool) -> Option<Vec<u16>> {
    mapped(text, transform, language, at_word, true).map(|cased| cased.text)
}
// …and the text alone, itself where nothing changes.
pub(crate) fn cased_text(text: Vec<u16>, transform: TextTransform, language: impl FnOnce() -> Language, at_word: bool) -> Vec<u16> {
    cased(&text, transform, language, at_word).map_or(text, |cased| cased.text)
}

fn mapped(text: &[u16], transform: TextTransform, language: impl FnOnce() -> Language, mut at_word: bool, in_place: bool) -> Option<Cased> {
    if text.is_empty() || !changes_case(transform) {
        return None;
    }
    let case = transform & TextTransform::CASE_TRANSFORMS;
    let language = language();
    let mut out = Vec::with_capacity(text.len());
    // (…from the first unit that is not in the place of one)
    let mut from: Option<Vec<u32>> = None;
    let mut changed = false;
    let mut after = Accent::None;
    let mut at = 0;
    while at < text.len() {
        let Some(c) = char_at(text, at) else {
            // (…half a surrogate pair is no letter)
            if let Some(from) = &mut from {
                from.push(at as u32);
            }
            out.push(text[at]);
            (at_word, after) = (false, Accent::None);
            at += 1;
            continue;
        };
        let mut taken = c.len_utf16();
        let mut to = Mapping::new();
        if case == TextTransform::UPPERCASE {
            match language {
                Language::Greek => (taken, after) = greek_upper(text, at, c, after, &mut to),
                Language::Turkic if c == 'i' => to.push('İ'),
                Language::Lithuanian if c == '\u{307}' && after_soft_dotted(text, at) => {}
                _ => to.extend(c.to_uppercase()),
            }
        } else if case == TextTransform::LOWERCASE {
            taken = lower(text, at, c, language, &mut to);
        } else if at_word && is_letter_unit(c) {
            match language {
                Language::Turkic if c == 'i' => to.push('İ'),
                Language::Dutch => taken = dutch_title(text, at, c, &mut to),
                _ => to.extend(crate::unicode::titlecase(c)),
            }
        } else {
            to.push(c);
        }
        let source = &text[at..at + taken];
        at_word = !text_ends_in_word(source).unwrap_or(!at_word);
        let start = out.len();
        let mut pair = [0u16; 2];
        to.iter().for_each(|m| out.extend_from_slice(m.encode_utf16(&mut pair)));
        if out[start..] != *source {
            if out.len() - start == taken {
                changed = true;
            } else if in_place {
                out.truncate(start);
                out.extend_from_slice(source);
            } else {
                changed = true;
                from.get_or_insert_with(|| (0..start as u32).collect());
            }
        }
        if let Some(from) = &mut from {
            let units = out.len() - start;
            from.extend((0..units).map(|k| if units == taken { at + k } else { at } as u32));
        }
        at += taken;
    }
    changed.then(|| Cased {
        text: out,
        from: from.map(|mut from| {
            from.push(text.len() as u32);
            from.into()
        }),
    })
}
type Mapping = smallvec::SmallVec<[char; 4]>;

fn char_at(text: &[u16], at: usize) -> Option<char> {
    char::decode_utf16(text.get(at..)?.iter().copied()).next()?.ok()
}
fn chars_from(text: &[u16], at: usize) -> impl Iterator<Item = char> + '_ {
    char::decode_utf16(text[at..].iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
}
fn chars_before(text: &[u16], at: usize) -> impl Iterator<Item = char> + '_ {
    let mut end = at;
    std::iter::from_fn(move || {
        let from = if end > 1 && (0xDC00..0xE000).contains(&text[end - 1]) && (0xD800..0xDC00).contains(&text[end - 2]) { end - 2 } else { end.checked_sub(1)? };
        end = from;
        Some(char_at(text, from).unwrap_or(char::REPLACEMENT_CHARACTER))
    })
}
fn is_cased(c: char) -> bool {
    CodePointSetData::new::<CasedLetter>().contains(c)
}
// Whether the nearest of `chars` a case goes by is a cased letter (Unicode's Final_Sigma).
fn cased_next(mut chars: impl Iterator<Item = char>) -> bool {
    chars.find(|&c| !CodePointSetData::new::<CaseIgnorable>().contains(c)).is_some_and(is_cased)
}
// Whether a mark after it is above it, none that starts another character before that (More_Above), and one before is on a
// soft-dotted letter (After_Soft_Dotted).
const NOT_REORDERED: CanonicalCombiningClass = CanonicalCombiningClass::NotReordered;
const ABOVE: CanonicalCombiningClass = CanonicalCombiningClass::Above;
fn combining(c: char) -> CanonicalCombiningClass {
    CodePointMapData::<CanonicalCombiningClass>::new().get(c)
}
// Whether `c` starts another character, or is a mark above one.
fn is_base_or_above(c: &char) -> bool {
    matches!(combining(*c), NOT_REORDERED | ABOVE)
}
fn more_above(text: &[u16], at: usize) -> bool {
    chars_from(text, at).find(is_base_or_above).is_some_and(|c| combining(c) == ABOVE)
}
fn after_soft_dotted(text: &[u16], at: usize) -> bool {
    chars_before(text, at).find(is_base_or_above).is_some_and(|c| CodePointSetData::new::<SoftDotted>().contains(c))
}

// `c`, at `at`, in lower case, and how many units that takes the place of.
fn lower(text: &[u16], at: usize, c: char, language: Language, to: &mut Mapping) -> usize {
    let len = c.len_utf16();
    match (language, c) {
        (_, 'Σ') if cased_next(chars_before(text, at)) && !cased_next(chars_from(text, at + len)) => to.push('ς'),
        (Language::Turkic, 'İ') => to.push('i'),
        // (…with a dot of its own, one that is no mark after another above it, the dotted one)
        (Language::Turkic, 'I') if dot_above(text, at + len) => to.push('i'),
        (Language::Turkic, 'I') => to.push('ı'),
        (Language::Turkic, '\u{307}') if chars_before(text, at).find(is_base_or_above) == Some('I') => {}
        (Language::Lithuanian, 'I' | 'J' | 'Į') if more_above(text, at + len) => {
            to.extend(c.to_lowercase());
            to.push('\u{307}');
        }
        (Language::Lithuanian, 'Ì') => to.extend(['i', '\u{307}', '\u{300}']),
        (Language::Lithuanian, 'Í') => to.extend(['i', '\u{307}', '\u{301}']),
        (Language::Lithuanian, 'Ĩ') => to.extend(['i', '\u{307}', '\u{303}']),
        _ => to.extend(c.to_lowercase()),
    }
    len
}
// Whether the letter before `at` has a dot above, none of another mark above it before that (Before_Dot).
fn dot_above(text: &[u16], at: usize) -> bool {
    chars_from(text, at).find(is_base_or_above) == Some('\u{307}')
}

// `c`, the first letter of a word, in Dutch title case: `ij` is one letter, where neither has an acute accent or both do.
fn dutch_title(text: &[u16], at: usize, c: char, to: &mut Mapping) -> usize {
    const ACUTE: u16 = 0x301;
    let mut end = at + c.len_utf16();
    if matches!(c, 'i' | 'I' | 'í' | 'Í') {
        let own = matches!(c, 'í' | 'Í');
        let marked = !own && text.get(end) == Some(&ACUTE);
        end += usize::from(marked);
        let j = text.get(end).is_some_and(|&u| u == u16::from(b'j') || u == u16::from(b'J'));
        if j && (own || marked) == (text.get(end + 1) == Some(&ACUTE)) {
            to.push(if own { 'Í' } else { 'I' });
            to.extend(marked.then_some('\u{301}'));
            to.push('J');
            return end + 1 - at;
        }
    }
    to.extend(crate::unicode::titlecase(c));
    c.len_utf16()
}

// The accent a vowel had that its capital has not: one of the character's own, or a mark after it.
#[derive(Clone, Copy, PartialEq)]
enum Accent {
    None,
    Own,
    Mark,
}
// `c` in Greek capitals, with the marks after it: without its accents and breathings, but for the tonos of an eta that is a word
// by itself (`ή`, "or"), an iota or an upsilon after a vowel whose accent went with a dialytika, as it is no diphthong with it,
// and an iota subscript a letter of its own (ICU's `GreekUpper`). How many units that takes the place of, and the accent that
// went from it.
fn greek_upper(text: &[u16], at: usize, c: char, after: Accent, to: &mut Mapping) -> (usize, Accent) {
    let greek = matches!(c, '\u{370}'..='\u{3FF}' | '\u{1F00}'..='\u{1FFF}' | '\u{2126}');
    let normalizer = icu_normalizer::DecomposingNormalizerBorrowed::new_nfd();
    let mut parts = normalizer.normalize_iter(std::iter::once(c));
    let base = parts.next().filter(|b| greek && b.is_alphabetic());
    let mut upper = base.map(char::to_uppercase).into_iter().flatten();
    let (Some(upper), None) = (upper.next(), upper.next()) else {
        to.extend(c.to_uppercase());
        return (c.len_utf16(), Accent::None);
    };
    let mut own = GreekMarks::default();
    parts.for_each(|m| _ = own.take(m));
    let (mut end, mut marks) = (at + c.len_utf16(), GreekMarks::default());
    while let Some(m) = char_at(text, end).filter(|&m| marks.take(m)) {
        end += m.len_utf16();
    }
    let iota = matches!(upper, 'Ι' | 'Υ');
    own.dialytika |= iota && after == Accent::Own;
    marks.dialytika |= iota && after == Accent::Mark;
    let subscripts = own.subscripts + marks.subscripts;
    let alone = || !cased_next(chars_before(text, at)) && !cased_next(chars_from(text, end));
    match upper {
        'Η' if (own.accent || marks.accent) && subscripts == 0 && alone() => to.extend(if own.accent { "Ή" } else { "Η\u{301}" }.chars()),
        // (…a letter with its dialytika where it had one, or a letter and a mark where that was one)
        'Ι' if own.dialytika => to.push('Ϊ'),
        'Υ' if own.dialytika => to.push('Ϋ'),
        _ => {
            to.push(upper);
            to.extend((own.dialytika || marks.dialytika).then_some('\u{308}'));
        }
    }
    to.extend(std::iter::repeat_n('Ι', subscripts));
    let vowel = matches!(upper, 'Α' | 'Ε' | 'Η' | 'Ι' | 'Ο' | 'Υ' | 'Ω') && !own.dialytika && !marks.dialytika;
    let went = match (own.accent, marks.accent) {
        (true, _) if vowel => Accent::Own,
        (_, true) if vowel => Accent::Mark,
        _ => Accent::None,
    };
    (end - at, went)
}
// The marks a Greek letter has.
#[derive(Default)]
struct GreekMarks {
    accent: bool,
    dialytika: bool,
    subscripts: usize,
}
impl GreekMarks {
    // …with `m`: whether it is one.
    fn take(&mut self, m: char) -> bool {
        match m {
            '\u{300}'..='\u{303}' | '\u{311}' | '\u{342}' => self.accent = true,
            '\u{308}' => self.dialytika = true,
            '\u{344}' => (self.accent, self.dialytika) = (true, true),
            '\u{345}' => self.subscripts += 1,
            '\u{304}' | '\u{306}' | '\u{313}' | '\u{314}' | '\u{343}' => {}
            _ => return false,
        }
        true
    }
}

// Whether `c` is a letter or a digit, what `capitalize` puts in title case as the first of a word (CSS Text 3's typographic
// letter unit: the general categories L and N) — which a circled letter is not (Firefox; Chrome has `ⓐ` as `Ⓐ`).
fn is_letter_unit(c: char) -> bool {
    if c.is_ascii() { c.is_ascii_alphanumeric() } else { crate::unicode::is_letter(c as u32) || crate::unicode::is_number(c as u32) }
}
// Whether what comes after `c` goes on with a word — None where that is as it was before `c`: after a mark, a soft hyphen or
// another format control, a circled letter, an apostrophe, a low line or a middle dot (`don't`, `'Tis`, `l·l`), as Chrome and
// Firefox have them.
fn ends_in_word(c: char) -> Option<bool> {
    let continues = is_letter_unit(c);
    let transparent = || {
        let word_break = CodePointMapData::<WordBreak>::new().get(c);
        matches!(c, '\'' | '\u{2019}' | '_' | '\u{B7}')
            || matches!(word_break, WordBreak::ALetter | WordBreak::Extend | WordBreak::Format | WordBreak::ZWJ)
    };
    (continues || !transparent()).then_some(continues)
}
// …and what comes after `text`, None where all of it leaves that as it was.
pub(crate) fn text_ends_in_word(text: &[u16]) -> Option<bool> {
    let mut end = text.len();
    while end > 0 {
        let from = if end > 1 && (0xDC00..0xE000).contains(&text[end - 1]) { end - 2 } else { end - 1 };
        // (…half a surrogate pair ends a word)
        let ends = char::decode_utf16(text[from..end].iter().copied()).last()?.map_or(Some(false), ends_in_word);
        if ends.is_some() {
            return ends;
        }
        end = from;
    }
    None
}
