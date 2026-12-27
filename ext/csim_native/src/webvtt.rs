// WebVTT (https://w3c.github.io/webvtt/): a file parsed to its cues and regions (§6.1-6.3), and a cue's text to the nodes
// `getCueAsHTML()` makes a fragment of (§6.4-6.5). A STYLE block is read past: no cue is drawn, so nothing asks its
// rules. The text tracks these are the cues of are text_tracks.rs's.

use html5ever::data::{C1_REPLACEMENTS, NAMED_ENTITIES};

// The keywords of a cue's settings, as VTTCue's enumerations have them; a setting is kept as its place in its list.
pub(crate) const VERTICAL: [&str; 3] = ["", "rl", "lr"];
pub(crate) const LINE_ALIGN: [&str; 3] = ["start", "center", "end"];
pub(crate) const POSITION_ALIGN: [&str; 4] = ["auto", "line-left", "center", "line-right"];
pub(crate) const ALIGN: [&str; 5] = ["center", "start", "end", "left", "right"];

// A cue's settings, their initial values the default: a line or a position of none is `auto`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    pub(crate) vertical: usize,
    pub(crate) snap_to_lines: bool,
    pub(crate) line: Option<f64>,
    pub(crate) line_align: usize,
    pub(crate) position: Option<f64>,
    pub(crate) position_align: usize,
    pub(crate) size: f64,
    pub(crate) align: usize,
}
impl Default for Settings {
    fn default() -> Settings {
        Settings { vertical: 0, snap_to_lines: true, line: None, line_align: 0, position: None, position_align: 0, size: 100.0, align: 0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Region {
    pub(crate) id: String,
    pub(crate) width: f64,
    pub(crate) lines: u32,
    pub(crate) anchor: [f64; 2],
    pub(crate) viewport_anchor: [f64; 2],
    pub(crate) scroll_up: bool,
}
impl Default for Region {
    fn default() -> Region {
        Region { id: String::new(), width: 100.0, lines: 3, anchor: [0.0, 100.0], viewport_anchor: [0.0, 100.0], scroll_up: false }
    }
}

// A cue as a file gives it: its times in seconds, its region the place of one in the file's list.
#[derive(Debug, Default)]
pub(crate) struct Cue {
    pub(crate) id: String,
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) settings: Settings,
    pub(crate) region: Option<usize>,
    pub(crate) text: String,
}

#[derive(Debug, Default)]
pub(crate) struct File {
    pub(crate) cues: Vec<Cue>,
    pub(crate) regions: Vec<Region>,
}

// The WebVTT parser algorithm over a file's bytes: none for one without the signature.
pub(crate) fn parse(bytes: &[u8]) -> Option<File> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let text = text.replace('\0', "\u{fffd}").replace("\r\n", "\n").replace('\r', "\n");
    if !text.strip_prefix("WEBVTT").is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '\n'])) {
        return None;
    }
    let mut parser = Parser { rest: &text, seen_cue: false, file: File::default() };
    parser.line();
    if parser.rest.starts_with('\n') {
        parser.rest = &parser.rest[1..];
    } else if !parser.rest.is_empty() {
        parser.block(true);
    }
    loop {
        parser.rest = parser.rest.trim_start_matches('\n');
        if parser.rest.is_empty() {
            return Some(parser.file);
        }
        parser.block(false);
    }
}

// What a block has turned out to be, so far.
enum Block {
    Unknown,
    Cue(Cue),
    Style,
    Region,
}

struct Parser<'t> {
    rest: &'t str,
    seen_cue: bool,
    file: File,
}
impl<'t> Parser<'t> {
    // The line `rest` starts with, `rest` past its line feed — and whether the input ended with it.
    fn line(&mut self) -> (&'t str, bool) {
        let (line, rest, ended) = match self.rest.split_once('\n') {
            Some((line, rest)) => (line, rest, false),
            None => (self.rest, "", true),
        };
        self.rest = rest;
        (line, ended)
    }
    // "Collect a WebVTT block", and what it is added to the file.
    fn block(&mut self, in_header: bool) {
        let (mut block, mut buffer) = (Block::Unknown, String::new());
        let mut seen_arrow = false;
        for count in 1.. {
            let from = self.rest;
            let (line, ended) = self.line();
            if line.contains("-->") {
                if in_header || !(count == 1 || (count == 2 && !seen_arrow)) {
                    self.rest = from;
                    break;
                }
                seen_arrow = true;
                block = match self.timings(line) {
                    Some(cue) => {
                        self.seen_cue = true;
                        Block::Cue(Cue { id: std::mem::take(&mut buffer), ..cue })
                    }
                    None => Block::Unknown,
                };
            } else if line.is_empty() {
                break;
            } else {
                if !in_header && count == 2 && !self.seen_cue {
                    let named = |name: &str| buffer.strip_prefix(name).is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_whitespace()));
                    if named("STYLE") {
                        block = Block::Style;
                        buffer.clear();
                    } else if named("REGION") {
                        block = Block::Region;
                        buffer.clear();
                    }
                }
                if !buffer.is_empty() {
                    buffer.push('\n');
                }
                buffer.push_str(line);
            }
            if ended {
                break;
            }
        }
        match block {
            Block::Cue(cue) => self.file.cues.push(Cue { text: buffer, ..cue }),
            Block::Region => self.file.regions.push(region(&buffer)),
            Block::Style | Block::Unknown => {}
        }
    }
    // "Collect WebVTT cue timings and settings": none where the line's timings are none.
    fn timings(&self, line: &str) -> Option<Cue> {
        let (start, rest) = timestamp(line.trim_start_matches(ASCII_WHITESPACE))?;
        let rest = rest.trim_start_matches(ASCII_WHITESPACE).strip_prefix("-->")?;
        let (end, rest) = timestamp(rest.trim_start_matches(ASCII_WHITESPACE))?;
        let mut cue = Cue { start, end, ..Cue::default() };
        for (name, value) in settings(rest) {
            self.setting(&mut cue, name, value);
        }
        Some(cue)
    }
    // …one of its settings: one of no such value changes nothing.
    fn setting(&self, cue: &mut Cue, name: &str, value: &str) -> Option<()> {
        let s = &mut cue.settings;
        let named = |keywords: &[&str], value: &str| keywords.iter().position(|k| *k == value);
        match name {
            "region" => cue.region = self.file.regions.iter().rposition(|r| r.id == value),
            "vertical" => {
                s.vertical = named(&VERTICAL, value)?;
                cue.region = None;
            }
            "line" => {
                let (line, align) = pair(value);
                let number = line_position(line)?;
                if let Some(align) = align {
                    s.line_align = named(&LINE_ALIGN, align)?;
                }
                s.line = Some(number);
                s.snap_to_lines = !line.ends_with('%');
                cue.region = None;
            }
            "position" => {
                let (position, align) = pair(value);
                let number = percentage(position)?;
                if let Some(align) = align {
                    s.position_align = named(&POSITION_ALIGN[1..], align)? + 1;
                }
                s.position = Some(number);
            }
            "size" => {
                s.size = percentage(value)?;
                if s.size != 100.0 {
                    cue.region = None;
                }
            }
            "align" => s.align = named(&ALIGN, value)?,
            _ => {}
        }
        Some(())
    }
}

const ASCII_WHITESPACE: [char; 5] = [' ', '\t', '\n', '\u{c}', '\r'];

// The settings of a cue or a region: `name:value` each, of neither part empty.
fn settings(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let parts = text.split(ASCII_WHITESPACE).filter_map(|setting| setting.split_once(':'));
    parts.filter(|(name, value)| !name.is_empty() && !value.is_empty())
}
fn pair(value: &str) -> (&str, Option<&str>) {
    value.split_once(',').map_or((value, None), |(a, b)| (a, Some(b)))
}

// "Collect WebVTT region settings".
fn region(text: &str) -> Region {
    let mut region = Region::default();
    let point = |value: &str| {
        let (x, y) = value.split_once(',')?;
        Some([percentage(x)?, percentage(y)?])
    };
    for (name, value) in settings(text) {
        match name {
            "id" => region.id = value.to_owned(),
            "width" => region.width = percentage(value).unwrap_or(region.width),
            // (…a number past what its `unsigned long` holds the greatest it does: the draft bounds none)
            "lines" if value.bytes().all(|b| b.is_ascii_digit()) => region.lines = value.parse().unwrap_or(u32::MAX),
            "regionanchor" => region.anchor = point(value).unwrap_or(region.anchor),
            "viewportanchor" => region.viewport_anchor = point(value).unwrap_or(region.viewport_anchor),
            "scroll" if value == "up" => region.scroll_up = true,
            _ => {}
        }
    }
    region
}

// "Parse a percentage string": digits, a fraction where there is one, and `%`, from 0 to 100.
fn percentage(text: &str) -> Option<f64> {
    let number = text.strip_suffix('%')?;
    decimal(number).filter(|n| (0.0..=100.0).contains(n))
}
// …digits, with a fraction or none.
fn decimal(text: &str) -> Option<f64> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let valid = match text.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(text),
    };
    text.parse().ok().filter(|n: &f64| valid && n.is_finite())
}
// A cue's line: a percentage, or a number, which may be negative.
fn line_position(text: &str) -> Option<f64> {
    if text.ends_with('%') {
        return percentage(text);
    }
    match text.strip_prefix('-') {
        // (…`-0` a zero: Chrome, Firefox)
        Some(number) => decimal(number).map(|n| 0.0 - n),
        None => decimal(text),
    }
}

// "Collect a WebVTT timestamp" at the start of `text`: its seconds, and what follows it.
fn timestamp(text: &str) -> Option<(f64, &str)> {
    fn digits(text: &str) -> (&str, &str) {
        text.split_at(text.bytes().take_while(u8::is_ascii_digit).count())
    }
    let two = |text| -> Option<(f64, &str)> {
        let (digits, rest) = digits(text);
        Some((digits.parse().ok().filter(|_| digits.len() == 2)?, rest))
    };
    let (first, rest) = digits(text);
    let units: f64 = first.parse().ok()?;
    let hours = first.len() != 2 || units > 59.0;
    let (second, rest) = two(rest.strip_prefix(':')?)?;
    let (hours, minutes, seconds, rest) = match rest.strip_prefix(':') {
        Some(rest) => {
            let (third, rest) = two(rest)?;
            (units, second, third, rest)
        }
        None if hours => return None,
        None => (0.0, units, second, rest),
    };
    let (thousandths, rest) = digits(rest.strip_prefix('.')?);
    if thousandths.len() != 3 || minutes > 59.0 || seconds > 59.0 {
        return None;
    }
    let thousandths: f64 = thousandths.parse().ok()?;
    Some((hours * 3600.0 + minutes * 60.0 + seconds + thousandths / 1000.0, rest))
}

// What a cue's text is parsed to, in tree order: a text, a timestamp as its processing instruction's data, an element —
// its name, its classes, and the attribute a voice's `title` or a language's `lang` is — and the end of one.
#[derive(Debug, PartialEq)]
pub(crate) enum Node {
    Text(String),
    Timestamp(String),
    Open { name: &'static str, classes: String, attribute: Option<(&'static str, String)> },
    Close,
}

// The tag names of a cue's text, each with the element it is.
const TAGS: [(&str, &str); 8] = [("c", "span"), ("i", "i"), ("b", "b"), ("u", "u"), ("ruby", "ruby"), ("rt", "rt"), ("v", "span"), ("lang", "span")];

// The WebVTT cue text parsing rules, and its DOM construction rules.
pub(crate) fn cue_nodes(text: &str) -> Vec<Node> {
    // (…an empty text an empty node, as Chrome and Firefox have it)
    if text.is_empty() {
        return vec![Node::Text(String::new())];
    }
    let (mut nodes, mut open): (Vec<Node>, Vec<&str>) = (Vec::new(), Vec::new());
    let mut rest = text;
    while !rest.is_empty() {
        let Some(tag) = rest.strip_prefix('<') else {
            let (text, after) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
            nodes.push(Node::Text(with_references(text)));
            rest = after;
            continue;
        };
        let (tag, after) = tag.split_once('>').unwrap_or((tag, ""));
        rest = after;
        if let Some(name) = tag.strip_prefix('/') {
            // (…a `</ruby>` closes the `<rt>` open in it too)
            if name == "ruby" && open.ends_with(&["ruby", "rt"]) {
                open.pop();
                nodes.push(Node::Close);
            }
            if open.last() == Some(&name) {
                open.pop();
                nodes.push(Node::Close);
            }
        } else if tag.starts_with(|c: char| c.is_ascii_digit()) {
            if let Some((seconds, _)) = timestamp(tag).filter(|(_, after)| after.is_empty()) {
                nodes.push(Node::Timestamp(timestamp_text(seconds)));
            }
        } else {
            let (names, annotation) = tag.split_once(ASCII_WHITESPACE).unwrap_or((tag, ""));
            let mut names = names.split('.');
            let tag = names.next().unwrap_or_default();
            let Some(&(tag, name)) = TAGS.iter().find(|(t, _)| *t == tag) else { continue };
            if tag == "rt" && open.last() != Some(&"ruby") {
                continue;
            }
            let classes: Vec<&str> = names.filter(|class| !class.is_empty()).collect();
            let annotation = || {
                let words = with_references(annotation);
                words.split(ASCII_WHITESPACE).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
            };
            let attribute = match tag {
                "v" => Some(("title", annotation())),
                "lang" => Some(("lang", annotation())),
                _ => None,
            };
            open.push(tag);
            nodes.push(Node::Open { name, classes: classes.join(" "), attribute });
        }
    }
    nodes.extend(open.iter().map(|_| Node::Close));
    nodes
}
fn timestamp_text(seconds: f64) -> String {
    let ms = (seconds * 1000.0).round();
    let (whole, ms) = ((ms / 1000.0).floor(), ms % 1000.0);
    format!("{:02}:{:02}:{:02}.{ms:03}", (whole / 3600.0).floor(), (whole / 60.0).floor() % 60.0, whole % 60.0)
}

// `text`, its character references replaced by what they are (HTML "consume a character reference", in no attribute): the
// longest name there is, with its semicolon or — where it is one of those that may go without — not; an ampersand that
// begins none is itself.
fn with_references(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match numeric_reference(rest).or_else(|| named_reference(rest)) {
            Some((is, after)) => {
                out.push_str(&is);
                rest = after;
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}
// The longest name of the table's, `CounterClockwiseContourIntegral;`.
const LONGEST_NAME: usize = 32;
fn named_reference(text: &str) -> Option<(String, &str)> {
    let name = text.bytes().take_while(u8::is_ascii_alphanumeric).count();
    let longest = name + usize::from(text.as_bytes().get(name) == Some(&b';'));
    // (…the table holds the names' beginnings too, as no character)
    (1..=longest.min(LONGEST_NAME)).rev().find_map(|end| {
        let &(first, second) = NAMED_ENTITIES.get(&text[..end]).filter(|(first, _)| *first != 0)?;
        let is = [first, second].into_iter().filter(|&c| c != 0).filter_map(char::from_u32).collect();
        Some((is, &text[end..]))
    })
}
fn numeric_reference(text: &str) -> Option<(String, &str)> {
    let text = text.strip_prefix('#')?;
    let (text, radix) = text.strip_prefix(['x', 'X']).map_or((text, 10), |text| (text, 16));
    let (digits, after) = text.split_at(text.bytes().take_while(|b| (*b as char).is_digit(radix)).count());
    if digits.is_empty() {
        return None;
    }
    // (…a number past every character's: no character)
    let code = u32::from_str_radix(digits, radix).unwrap_or(u32::MAX);
    let replaced = code.checked_sub(0x80).and_then(|i| C1_REPLACEMENTS.get(i as usize).copied().flatten());
    let is = replaced.or_else(|| char::from_u32(code).filter(|&c| c != '\0')).unwrap_or('\u{fffd}');
    Some((is.to_string(), after.strip_prefix(';').unwrap_or(after)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(text: &str) -> File {
        parse(text.as_bytes()).expect("a WebVTT file")
    }

    #[test]
    fn a_file_is_one_by_its_signature() {
        for text in ["WEBVTT", "WEBVTT\n", "WEBVTT - a comment\r\rx", "\u{feff}WEBVTT\tx"] {
            assert!(parse(text.as_bytes()).is_some(), "{text:?}");
        }
        for text in ["", "WEBVT", "WEBVTTx", "webvtt", " WEBVTT", "\nWEBVTT", "\u{feff}\u{feff}WEBVTT"] {
            assert!(parse(text.as_bytes()).is_none(), "{text:?}");
        }
    }

    #[test]
    fn blocks_make_cues() {
        let f = file("WEBVTT\nheader: 1\n00:00.000 --> 00:01.000\nin the header's block\n\nid\r\n00:01.500 --> 01:00:02.250\r\na\r\nb\n\nNOTE x\nno cue\n\nid\nother\n00:03.000 --> 00:04.000\nno cue\n\n00:05.000 --> 00:06.000\nc\n00:07.000 --> 00:08.000\nd");
        let cues: Vec<_> = f.cues.iter().map(|c| (c.id.as_str(), c.start, c.end, c.text.as_str())).collect();
        assert_eq!(cues, [
            ("", 0.0, 1.0, "in the header's block"),
            ("id", 1.5, 3602.25, "a\nb"),
            ("", 3.0, 4.0, "no cue"),
            ("", 5.0, 6.0, "c"),
            ("", 7.0, 8.0, "d")
        ]);
    }

    #[test]
    fn timestamps() {
        for (text, seconds) in [("00:01.000", 1.0), ("59:59.999", 3599.999), ("1:00:00.000", 3600.0), ("60:00:00.000", 216_000.0), ("123456:00:00.001", 444_441_600.001)] {
            assert_eq!(timestamp(text), Some((seconds, "")), "{text}");
        }
        for text in ["", "1:00.000", "60:00.000", "00:60.000", "00:00:60.000", "00:00", "00:00.00", "00:00.0000", "00:0.000", ":00.000", "00:00,000"] {
            assert_eq!(timestamp(text), None, "{text}");
        }
    }

    #[test]
    fn settings_of_a_cue() {
        let settings = |text: &str| file(&format!("WEBVTT\n\n00:00.000-->00:01.000{text}\nx")).cues.remove(0).settings;
        let initial = Settings::default();
        assert_eq!(settings(" vertical:rl line:-1,end position:12.5%,line-left size:50% align:left"), Settings {
            vertical: 1, line: Some(-1.0), line_align: 2, position: Some(12.5), position_align: 1, size: 50.0, align: 3, ..initial.clone()
        });
        assert_eq!(settings("\tline:10%"), Settings { line: Some(10.0), snap_to_lines: false, ..initial.clone() });
        for text in [" line:1.%", " line:101%", " line:1-", " line:1,middle", " line:.5", " position:5", " position:5%,start", " size:-1%", " size:100.5%", " align:middle", " vertical:", " :rl", " vertical :rl", " VERTICAL:rl", " vertical:RL"] {
            assert_eq!(settings(text), initial, "{text}");
        }
    }

    #[test]
    fn regions() {
        let f = file("WEBVTT\n\nREGION \nid:a width:40% lines:2\nregionanchor:1%,2% viewportanchor:3%,4% scroll:up\n\nREGION\nid:a lines:x\n\nSTYLE\n::cue {}\n\n00:00.000 --> 00:01.000 region:a\nx\n\n00:00.000 --> 00:01.000 region:a size:50%\nx\n\n00:00.000 --> 00:01.000 region:b\nx\n\nREGION\nid:c");
        assert_eq!(f.regions, [
            Region { id: "a".into(), width: 40.0, lines: 2, anchor: [1.0, 2.0], viewport_anchor: [3.0, 4.0], scroll_up: true },
            Region { id: "a".into(), ..Region::default() }
        ]);
        assert_eq!(f.cues.iter().map(|c| c.region).collect::<Vec<_>>(), [Some(1), None, None]);
    }

    // The nodes of a cue's text, as markup.
    fn markup(text: &str) -> String {
        let mut open = Vec::new();
        cue_nodes(text).into_iter().fold(String::new(), |out, node| match node {
            Node::Text(text) => out + &text,
            Node::Timestamp(at) => format!("{out}<?{at}>"),
            Node::Open { name, classes, attribute } => {
                open.push(name);
                let class = if classes.is_empty() { classes } else { format!(" class='{classes}'") };
                let attribute = attribute.map_or_else(String::new, |(name, value)| format!(" {name}='{value}'"));
                format!("{out}<{name}{class}{attribute}>")
            }
            Node::Close => format!("{out}</{}>", open.pop().expect("an open element")),
        })
    }

    #[test]
    fn a_cues_text() {
        for (text, is) in [
            ("a <b>b</b> c", "a <b>b</b> c"),
            ("<b>a<i>b</b>c", "<b>a<i>bc</i></b>"),
            ("<c.x..y.z>a", "<span class='x y z'>a</span>"),
            ("<v  A\n B&amp;C >a</v>", "<span title='A B&C'>a</span>"),
            ("<v.loud Ann>a", "<span class='loud' title='Ann'>a</span>"),
            ("<lang en>a<lang>b</lang>", "<span lang='en'>a<span lang=''>b</span></span>"),
            ("<ruby>a<rt>b</ruby>c", "<ruby>a<rt>b</rt></ruby>c"),
            ("<ruby>a<rt>b</rt>c</ruby><rt>d", "<ruby>a<rt>b</rt>c</ruby>d"),
            ("a<00:01.5>b<00:01.500>c<1:00:00.000x>", "ab<?00:00:01.500>c"),
            ("<>a<b/>b<B>c</b", "abc"),
            ("&lt;&ampx&notit;&foo;&#65;&#x42&#0;&#x80;& &#;", "<&x\u{ac}it;&foo;AB\u{fffd}\u{20ac}& &#;"),
            ("<b", "<b></b>"),
        ] {
            assert_eq!(markup(text), is, "{text}");
        }
    }
}
