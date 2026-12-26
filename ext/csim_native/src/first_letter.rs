// The `::first-letter` text of a block (CSS Pseudo-Elements 4 §2.2.1): which characters of a text node it takes. Which text
// node holds it, and the box it is in, are the walk's (walk.rs `place_letter`).
use crate::layout::code_point;
use icu_properties::props::GeneralCategory;
use std::ops::Range;

// What a text node has for the first letter of the line it is on.
#[derive(Debug, PartialEq)]
pub(crate) enum Letter {
    // Its characters, among them a letter, a number or a symbol.
    Found(Range<usize>),
    // Punctuation and the spaces after it, and the text ends: the first letter where one follows on the line.
    Punctuation(Range<usize>),
    // Nothing yet: white space, or what is passed over.
    Passed,
    // None, whatever follows.
    Ends,
}

// How the text the letter is looked for in is written: whether its white space is preserved, whether a newline in it ends the
// line, and whether it is Dutch, whose `ij` is one letter.
#[derive(Clone, Copy)]
pub(crate) struct Written {
    pub(crate) preserved: bool,
    pub(crate) breaks: bool,
    pub(crate) dutch: bool,
}

const IDEOGRAPHIC_SPACE: u32 = 0x3000;
fn category(cp: u32) -> GeneralCategory {
    icu_properties::CodePointMapData::<GeneralCategory>::new().get32(cp)
}
fn is_punctuation(gc: GeneralCategory) -> bool {
    use GeneralCategory::*;
    matches!(gc, ConnectorPunctuation | DashPunctuation | OpenPunctuation | ClosePunctuation | InitialPunctuation | FinalPunctuation | OtherPunctuation)
}
// …a typographic letter unit's: a letter, a number or a symbol.
fn is_unit(gc: GeneralCategory) -> bool {
    use GeneralCategory::*;
    matches!(
        gc,
        UppercaseLetter
            | LowercaseLetter
            | TitlecaseLetter
            | ModifierLetter
            | OtherLetter
            | DecimalNumber
            | LetterNumber
            | OtherNumber
            | MathSymbol
            | CurrencySymbol
            | ModifierSymbol
            | OtherSymbol
    )
}

pub(crate) fn first_letter(data: &[u16], written: Written) -> Letter {
    // Where the first letter starts, before the letter itself, and where the punctuation there does.
    let (mut start, mut opened) = (None, false);
    let mut end = 0;
    let mut clusters = Clusters { data, at: 0 };
    while let Some((cluster, cp)) = clusters.next() {
        let gc = category(cp);
        match cp {
            // (…past the punctuation a tab or a line break is no space of the first letter's, though it collapses to one: Chrome
            // and Firefox)
            0x09 | 0x0A | 0x0C | 0x0D | IDEOGRAPHIC_SPACE if opened => return Letter::Ends,
            0x0A | 0x0D if written.breaks => return Letter::Ends,
            0x09 | 0x0A | 0x0C | 0x0D | 0x20 if !(opened || written.preserved) => {}
            _ if is_unit(gc) => {
                let end = if written.dutch { digraph_end(data, &cluster) } else { cluster.end };
                return Letter::Found(start.unwrap_or(cluster.start)..punctuation_end(data, end));
            }
            _ if is_punctuation(gc) || cp == 0x09 || gc == GeneralCategory::SpaceSeparator && cp != IDEOGRAPHIC_SPACE => {
                start = start.or(Some(cluster.start));
                opened |= is_punctuation(gc);
                end = cluster.end;
            }
            // (…an ideographic space, or past punctuation a control, a format character or a mark with nothing to go on, which the
            // first letter starts again after — none where one of those comes first: Chrome, whose first letter it is, and
            // Firefox show no other)
            _ if opened || gc == GeneralCategory::SpaceSeparator => (start, opened) = (None, false),
            _ => return Letter::Ends,
        }
    }
    start.filter(|_| opened).map_or(Letter::Passed, |start| Letter::Punctuation(start..end))
}
// Where the punctuation after the letter that ends at `end` does, the spaces in it included but for those that separate words:
// none that opens a bracket or a dash.
fn punctuation_end(data: &[u16], mut end: usize) -> usize {
    for (cluster, cp) in (Clusters { data, at: end }) {
        match category(cp) {
            GeneralCategory::OpenPunctuation | GeneralCategory::DashPunctuation => break,
            gc if is_punctuation(gc) => end = cluster.end,
            GeneralCategory::SpaceSeparator if !matches!(cp, 0x20 | 0xA0 | IDEOGRAPHIC_SPACE) => {}
            _ => break,
        }
    }
    end
}
// Where the letter `letter` ends in Dutch: past the `j` of an `ij`, of one case.
fn digraph_end(data: &[u16], letter: &Range<usize>) -> usize {
    let pair = |i: char, j: char| data[letter.clone()] == [i as u16] && data.get(letter.end) == Some(&(j as u16));
    let ends = Clusters { data, at: letter.end }.next().map_or(letter.end, |(next, _)| next.end);
    if pair('i', 'j') || pair('I', 'J') { ends } else { letter.end }
}

// The grapheme clusters of `data` from `at` on, each with its first character.
struct Clusters<'a> {
    data: &'a [u16],
    at: usize,
}
impl Iterator for Clusters<'_> {
    type Item = (Range<usize>, u32);
    fn next(&mut self) -> Option<Self::Item> {
        let (data, at) = (self.data, self.at);
        if at >= data.len() {
            return None;
        }
        // (…nothing below the combining marks goes with an ASCII character but a mark after it, asked of no segmenter: a
        // carriage return and its line feed are one break either way)
        let alone = data[at] < 0x80 && data.get(at + 1).is_none_or(|&u| u < 0x300);
        let len = if alone { 1 } else { icu_segmenter::GraphemeClusterSegmenter::new().segment_utf16(&data[at..]).nth(1).unwrap_or(data.len() - at) };
        self.at = at + len;
        Some((at..self.at, code_point(data, at, data.len())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str, written: Written) -> (Letter, Option<String>) {
        let data: Vec<u16> = text.encode_utf16().collect();
        let letter = first_letter(&data, written);
        let taken = match &letter {
            Letter::Found(r) | Letter::Punctuation(r) => Some(String::from_utf16(&data[r.clone()]).unwrap()),
            _ => None,
        };
        (letter, taken)
    }
    const NORMAL: Written = Written { preserved: false, breaks: false, dutch: false };
    fn found(text: &str, written: Written) -> Option<String> {
        let (letter, taken) = of(text, written);
        taken.filter(|_| matches!(letter, Letter::Found(_)))
    }

    #[test]
    fn a_letter_takes_the_punctuation_round_it() {
        for (text, want) in [
            ("ab", "a"),
            (" \n ab", "a"),
            ("(a) b", "(a)"),
            ("“ a”b", "“ a”"),
            ("a(b", "a"),
            ("a-b", "a"),
            ("a )", "a"),
            ("a\u{2009})b", "a\u{2009})"),
            ("\u{3000}ab", "a"),
            ("(\u{200B}ab", "a"),
            ("1.2", "1."),
            ("$5", "$"),
            ("e\u{301}!x", "e\u{301}!"),
            ("👩‍👩‍👧x", "👩‍👩‍👧"),
            ("ijs", "i"),
        ] {
            assert_eq!(found(text, NORMAL).as_deref(), Some(want), "{text:?}");
        }
    }
    #[test]
    fn dutch_has_ij_for_one_letter() {
        let dutch = Written { dutch: true, ..NORMAL };
        assert_eq!(found("ijs", dutch).as_deref(), Some("ij"));
        assert_eq!(found("IJs", dutch).as_deref(), Some("IJ"));
        assert_eq!(found("Ijs", dutch).as_deref(), Some("I"));
    }
    #[test]
    fn text_with_no_letter_has_none() {
        assert_eq!(of(" \n", NORMAL).0, Letter::Passed);
        assert_eq!(of("(\u{3000}a", NORMAL).0, Letter::Ends);
        assert_eq!(of("(\nab", NORMAL).0, Letter::Ends);
        assert_eq!(of("\u{200E}ab", NORMAL).0, Letter::Ends);
        assert_eq!(of("\u{301} ab", NORMAL).0, Letter::Ends);
        assert_eq!(of(" (. ", NORMAL).1.as_deref(), Some("(. "));
        assert_eq!(of("\nab", Written { breaks: true, ..NORMAL }).0, Letter::Ends);
        assert_eq!(found("  ab", Written { preserved: true, breaks: true, dutch: false }).as_deref(), Some("  a"));
    }
}
