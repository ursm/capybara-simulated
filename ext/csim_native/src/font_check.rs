// Whether the bytes of a web font are one a browser uses. No specification says how much of a damaged font a user agent
// takes; Chrome and Firefox both hand every web font to the OpenType Sanitizer (OTS), which refuses the whole font for a
// container that doesn't add up or a table every font needs that is missing or doesn't parse, and passes over damage no
// reader trips on (a checksum, the order of the directory, a table twice). What is refused here is what both were seen
// to refuse, a font damaged one field or table at a time (Chrome 159, Firefox 162, 2026-12-28): `load()` rejects with a
// SyntaxError for a buffer's, a NetworkError for a file's, and an `@font-face` goes on to its next source.
//
// A table some fonts have (`GSUB`, `fvar`, `COLR`, …) is not read: OTS drops most of those rather than the font.

use std::collections::{HashMap, HashSet};

use skrifa::raw::ps::cff::dict::{self, Operator, Token};
use skrifa::raw::ps::cff::stack::Number;

type Tag = [u8; 4];

// The numbers of a table in their order, None past its end.
#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn u8(&mut self) -> Option<u8> {
        self.array().map(|[b]| b)
    }
    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }
    fn i16(&mut self) -> Option<i16> {
        self.array().map(i16::from_be_bytes)
    }
    fn u24(&mut self) -> Option<u32> {
        self.array().map(|[a, b, c]| u32::from_be_bytes([0, a, b, c]))
    }
    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }
    fn u16s(&mut self, n: usize) -> Option<Vec<u16>> {
        Some(self.take(2 * n)?.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect())
    }
}

fn known_flavor(flavor: Tag) -> bool {
    matches!(&flavor, [0, 1, 0, 0] | b"OTTO" | b"true")
}
const fn padded(n: u64) -> u64 {
    n.next_multiple_of(4)
}

// The SFNT the WOFF 1.0 file `bytes` holds (WOFF 1.0 §3 to §5), None where its header and its table directory don't agree
// with it, or a table a browser reads is no whole zlib stream; one it doesn't read is left out.
pub(crate) fn woff1(bytes: &[u8]) -> Option<Vec<u8>> {
    struct Table<'a> {
        tag: Tag,
        checksum: &'a [u8],
        offset: u32,
        compressed: u32,
        original: u32,
    }
    let mut r = Reader(bytes.get(4..)?);
    let flavor: Tag = r.array()?;
    let length = r.u32()?;
    let (count, reserved, total) = (r.u16()?, r.u16()?, r.u32()?);
    r.take(4)?; // …the font's version, which nothing reads
    let (metadata, _, private) = ((r.u32()?, r.u32()?), r.u32()?, (r.u32()?, r.u32()?));
    if !known_flavor(flavor) || length as usize != bytes.len() || count == 0 || reserved != 0 {
        return None;
    }
    let mut tables = Vec::with_capacity(count.into());
    for _ in 0..count {
        tables.push(Table { tag: r.array()?, offset: r.u32()?, compressed: r.u32()?, original: r.u32()?, checksum: r.take(4)? });
    }
    let directory = bytes.len() - r.0.len();
    let size = 12 + 16 * u64::from(count) + tables.iter().map(|table| padded(table.original.into())).sum::<u64>();
    let first = tables.iter().map(|table| table.offset as usize).min();
    if size != u64::from(total) || first != Some(directory) || tables.iter().any(|table| table.compressed > table.original) {
        return None;
    }
    // The tables, then the metadata, then the private data, each where what is before it ends, padded to four bytes, and
    // nothing after them (§3: there "must be no extraneous data").
    let file = bytes.len() as u64;
    let spans: Vec<_> = tables.iter().map(|table| (table.offset, table.compressed)).collect();
    let mut end = padded(laid_out(&spans, directory)?);
    if end > file {
        return None;
    }
    for (offset, length) in [metadata, private].map(|(offset, length)| (u64::from(offset), u64::from(length))) {
        if offset != 0 {
            if offset != end || offset + length > file {
                return None;
            }
            end = padded(offset + length);
        }
    }
    if end != padded(file) {
        return None;
    }

    let mut held = Vec::with_capacity(tables.len());
    for table in &tables {
        let data = &bytes[table.offset as usize..][..table.compressed as usize];
        let data = if table.compressed < table.original { inflated(data, table.original as usize) } else { Some(data.to_vec()) };
        match data {
            Some(data) => held.push((table, data)),
            None if READ.contains(&&table.tag) => return None,
            None => {}
        }
    }
    Some(sfnt_of(flavor, held.iter().map(|(table, data)| (table.tag, table.checksum, &data[..])).collect()))
}
// The tables a browser reads, or hands on to what does (Chrome 159 and Firefox 162 both, 2026-12-28; each has a few more of its
// own, the bitmaps', Graphite's and SVG's among them).
const READ: [&Tag; 38] = [
    b"maxp", b"head", b"OS/2", b"cmap", b"hhea", b"hmtx", b"name", b"post", b"loca", b"glyf", b"CFF ", b"CFF2", b"VDMX", b"hdmx", b"gasp", b"cvt ", b"fpgm", b"prep",
    b"LTSH", b"VORG", b"kern", b"fvar", b"avar", b"cvar", b"gvar", b"HVAR", b"MVAR", b"STAT", b"VVAR", b"CPAL", b"COLR", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"vhea",
    b"vmtx", b"MATH",
];
// A zlib stream of `size` bytes, whole: its end reached, its checksum the data's.
fn inflated(stream: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut data = Vec::with_capacity(size);
    let status = flate2::Decompress::new(true).decompress_vec(stream, &mut data, flate2::FlushDecompress::Finish).ok()?;
    (status == flate2::Status::StreamEnd && data.len() == size).then_some(data)
}
fn sfnt_of(flavor: Tag, tables: Vec<(Tag, &[u8], &[u8])>) -> Vec<u8> {
    let count = tables.len() as u16;
    let selector = count.checked_ilog2().unwrap_or(0) as u16;
    let range = 16u16.wrapping_shl(selector.into());
    let mut sfnt = flavor.to_vec();
    for field in [count, range, selector, (16 * count).wrapping_sub(range)] {
        sfnt.extend(field.to_be_bytes());
    }
    let mut at = 12 + 16 * tables.len();
    for &(tag, checksum, data) in &tables {
        sfnt.extend([&tag[..], checksum, &(at as u32).to_be_bytes(), &(data.len() as u32).to_be_bytes()].concat());
        at += data.len().next_multiple_of(4);
    }
    for (_, _, data) in tables {
        sfnt.extend(data);
        sfnt.resize(sfnt.len().next_multiple_of(4), 0);
    }
    sfnt
}

// Where the last of a file's tables ends, each an `(offset, length)` — None unless every one is aligned to four bytes, holds
// something, and lies clear of the others and of the `directory`, which ends there.
fn laid_out(spans: &[(u32, u32)], directory: usize) -> Option<u64> {
    let mut spans = spans.to_vec();
    spans.sort_unstable();
    spans.into_iter().map(|(offset, length)| (u64::from(offset), u64::from(length))).try_fold(directory as u64, |end, (offset, length)| {
        (offset % 4 == 0 && length > 0 && offset >= end).then_some(offset + length)
    })
}

// Whether the SFNT `bytes` is a font, or a collection of them (OpenType "Organization of an OpenType Font").
pub(crate) fn is_font(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"ttcf") { collection(bytes) } else { font(bytes, 0) }.is_some()
}
fn collection(bytes: &[u8]) -> Option<()> {
    let mut r = Reader(&bytes[4..]);
    if !matches!(r.u32()?, 0x0001_0000 | 0x0002_0000) {
        return None;
    }
    let count = r.u32().filter(|count| (1..=0x1_0000).contains(count))?;
    let fonts = (0..count).map(|_| r.u32()).collect::<Option<HashSet<u32>>>()?;
    fonts.into_iter().try_for_each(|at| font(bytes, at as usize))
}

fn font(bytes: &[u8], at: usize) -> Option<()> {
    let mut r = Reader(bytes.get(at..)?);
    let flavor = r.array()?;
    let count = r.u16()?;
    r.take(6)?; // …the search fields, which a quarter of the fonts there are get wrong
    if !known_flavor(flavor) || count == 0 {
        return None;
    }
    let mut tables = HashMap::new();
    let mut spans = Vec::with_capacity(count.into());
    for _ in 0..count {
        let tag: Tag = r.array()?;
        r.take(4)?;
        let (offset, length) = (r.u32()?, r.u32()?);
        spans.push((offset, length));
        // (…of a table there twice, the last: what is overlaid is laid out all the same)
        tables.insert(tag, bytes.get(offset as usize..)?.get(..length as usize)?);
    }
    laid_out(&spans, bytes.len() - r.0.len())?;

    let table = |tag: &Tag| tables.get(tag).map(|bytes| Reader(bytes));
    let (glyphs, outlines) = maxp(table(b"maxp")?)?;
    let long_offsets = head(table(b"head")?)?;
    os2(table(b"OS/2")?)?;
    cmap(tables.get(b"cmap")?, glyphs)?;
    metrics(table(b"hhea")?, table(b"hmtx")?, glyphs)?;
    match (table(b"vhea"), table(b"vmtx")) {
        (Some(header), advances) => {
            if !matches!(header.clone().u32()?, 0x0001_0000 | 0x0001_1000) {
                return None;
            }
            match advances {
                Some(advances) => metrics(header, advances, glyphs)?,
                None => drop(metric_count(header, glyphs)?),
            }
        }
        (None, advances) => advances.is_none().then_some(())?,
    }
    name(tables.get(b"name")?)?;
    post(table(b"post")?, glyphs)?;
    if let Some(ranges) = table(b"gasp") {
        gasp(ranges)?;
    }
    if let Some(mut origins) = table(b"VORG") {
        let (version, _, count) = (origins.u32()?, origins.u16()?, origins.u16()?);
        // (…of another version, the table is dropped)
        if version == 0x0001_0000 {
            origins.take(4 * usize::from(count))?;
        }
    }
    // The programs of TrueType hinting, and the 16-bit values they read
    const LONGEST: usize = 128 * 1024;
    let hinting = [b"fpgm", b"prep", b"cvt "].map(|tag| tables.get(tag).map_or(0, |bytes| bytes.len()));
    if hinting.iter().any(|&length| length >= LONGEST) || hinting[2] % 2 != 0 {
        return None;
    }
    let bitmaps = |data, index| tables.contains_key(data) && tables.contains_key(index);
    // The outlines, of either kind or both: each table there is has to be sound, whichever the font is drawn with
    let cff = tables.get(b"CFF ");
    if let Some(cff) = cff {
        cff_table(cff, glyphs)?;
    }
    let offsets = match table(b"loca") {
        Some(offsets) => Some(loca(offsets, glyphs, long_offsets)?),
        None => None,
    };
    let glyf = tables.get(b"glyf");
    if let Some(glyf) = glyf {
        // …which the points of a TrueType outline are counted for in `maxp` 1.0
        glyf_table(glyf, offsets.as_ref()?).filter(|()| outlines)?;
    }
    (glyf.is_some() || cff.is_some() || tables.contains_key(b"CFF2") || bitmaps(b"CBDT", b"CBLC") || bitmaps(b"EBDT", b"EBLC")).then_some(())
}

// The number of glyphs, and whether the table is one of TrueType outlines: a 1.0, whole.
fn maxp(mut r: Reader) -> Option<(u16, bool)> {
    let version = r.u32()?;
    let glyphs = r.u16()?;
    (version >> 16 <= 1 && glyphs > 0).then_some((glyphs, version != 0x5000 && r.take(26).is_some()))
}

// Whether `loca` holds its offsets in 32 bits.
fn head(mut r: Reader) -> Option<bool> {
    let major = r.u16()?;
    r.take(10)?;
    let magic = r.u32()?;
    r.take(2)?;
    let units_per_em = r.u16()?;
    r.take(16)?;
    let (x_min, y_min, x_max, y_max) = (r.i16()?, r.i16()?, r.i16()?, r.i16()?);
    r.take(6)?;
    let (offsets, glyph_data) = (r.i16()?, r.i16()?);
    let sound = major == 1 && magic == 0x5f0f_3cf5 && (16..=16384).contains(&units_per_em) && x_min <= x_max && y_min <= y_max;
    (sound && matches!(offsets, 0 | 1) && glyph_data == 0).then_some(offsets == 1)
}

fn os2(mut r: Reader) -> Option<()> {
    let length = r.0.len();
    // (…a table that ends before the fields its version adds is read as an older one)
    let whole = match r.u16()? {
        0 => 78,
        1..=5 if length < 84 => 78,
        1 => 86,
        2..=5 if length < 96 => 86,
        2..=4 => 96,
        5 => 100,
        _ => return None,
    };
    (length >= whole).then_some(())
}

// The metrics of one axis (`hhea` and `hmtx`, `vhea` and `vmtx`): an advance and a side bearing for as many glyphs as the
// header counts, and a side bearing for each past them.
fn metrics(header: Reader, mut advances: Reader, glyphs: u16) -> Option<()> {
    let count = metric_count(header, glyphs).filter(|&count| count > 0)?;
    advances.take(4 * count + 2 * (usize::from(glyphs) - count)).map(|_| ())
}
fn metric_count(mut r: Reader, glyphs: u16) -> Option<usize> {
    let major = r.u16()?;
    r.take(30)?;
    let (format, count) = (r.i16()?, r.u16()?);
    (major == 1 && format == 0 && count <= glyphs).then_some(count.into())
}

fn name(bytes: &[u8]) -> Option<()> {
    let mut r = Reader(bytes);
    let (format, count, strings) = (r.u16()?, r.u16()?, usize::from(r.u16()?));
    // (…a record of a string that is not there is passed over)
    r.take(12 * usize::from(count))?;
    if format == 1 {
        for _ in 0..r.u16()? {
            let (length, offset) = (usize::from(r.u16()?), usize::from(r.u16()?));
            if length > 200 || strings + offset + length > bytes.len() {
                return None;
            }
        }
    }
    (format <= 1 && strings <= bytes.len() && bytes.len() - r.0.len() <= strings).then_some(())
}

fn post(mut r: Reader, glyphs: u16) -> Option<()> {
    let version = r.u32()?;
    r.take(28)?;
    match version {
        0x0001_0000 | 0x0003_0000 => return Some(()),
        0x0002_0000 => {}
        _ => return None,
    }
    // The names Macintosh gave its glyphs, by an index below this, then the table's own.
    const STANDARD: u16 = 258;
    let named = r.u16()?;
    if named == 0 {
        return (glyphs <= STANDARD).then_some(());
    }
    let indices = r.u16s(named.into())?;
    let mut names = 0usize;
    while let Some(length) = r.u8() {
        if r.take(length.into())?.contains(&0) {
            return None;
        }
        names += 1;
    }
    let held = |&index: &u16| index < STANDARD || usize::from(index - STANDARD) < names;
    (named == glyphs && indices.iter().all(held)).then_some(())
}

fn gasp(mut r: Reader) -> Option<()> {
    let (version, ranges) = (r.u16()?, r.u16()?);
    // (…of a version there is none of, or ranges out of their order, the table is dropped, not the font)
    if version > 1 {
        return Some(());
    }
    let mut last = None;
    for _ in 0..ranges {
        let (most, _) = (r.u16()?, r.u16()?);
        if last >= Some(most) {
            break;
        }
        last = Some(most);
    }
    Some(())
}

// The offset of each glyph in `glyf`, and of the end of the last.
fn loca(mut r: Reader, glyphs: u16, long: bool) -> Option<Vec<usize>> {
    let offsets: Vec<usize> = (0..=glyphs).map(|_| if long { r.u32().map(|o| o as usize) } else { r.u16().map(|o| 2 * usize::from(o)) }).collect::<Option<_>>()?;
    offsets.is_sorted().then_some(offsets)
}

fn glyf_table(bytes: &[u8], offsets: &[usize]) -> Option<()> {
    let mut components = Vec::with_capacity(offsets.len() - 1);
    for span in offsets.windows(2) {
        components.push(if span[0] == span[1] { Vec::new() } else { glyph(Reader(bytes.get(span[0]..span[1])?), offsets.len() - 1)? });
    }
    acyclic(&components).then_some(())
}
// The components of a glyph, none for one drawn by its own points.
fn glyph(mut r: Reader, glyphs: usize) -> Option<Vec<u16>> {
    let whole = r.0.len();
    let contours = r.i16()?;
    let (x_min, y_min, x_max, y_max) = (r.i16()?, r.i16()?, r.i16()?, r.i16()?);
    let inside_out = x_min > x_max || y_min > y_max;
    if contours < -1 || (inside_out && (x_min, y_min, x_max, y_max) != (32767, 32767, -32767, -32767)) {
        return None;
    }
    match contours {
        -1 => composite(r, glyphs),
        0 => Some(Vec::new()),
        _ => simple(r, whole, contours as usize).map(|()| Vec::new()),
    }
}
fn simple(mut r: Reader, whole: usize, contours: usize) -> Option<()> {
    const X_SHORT: u8 = 2;
    const Y_SHORT: u8 = 4;
    const REPEAT: u8 = 8;
    const X_SAME: u8 = 16;
    const Y_SAME: u8 = 32;
    const OVERLAP: u8 = 64;
    const RESERVED: u8 = 128;
    let ends = r.u16s(contours)?;
    let points = usize::from(*ends.last()?) + 1;
    if points > 0xffff || !ends.is_sorted_by(|a, b| a < b) {
        return None;
    }
    let instructions = r.u16()?;
    r.take(instructions.into())?;
    let (mut point, mut coordinates) = (0, 0);
    while point < points {
        let flag = r.u8()?;
        let size = |short, same| if flag & short != 0 { 1 } else if flag & same != 0 { 0 } else { 2 };
        let repeat = if flag & REPEAT != 0 { usize::from(r.u8().filter(|&n| n > 0)?) } else { 0 };
        if flag & RESERVED != 0 || (flag & OVERLAP != 0 && point > 0) {
            return None;
        }
        point += 1 + repeat;
        coordinates += (size(X_SHORT, X_SAME) + size(Y_SHORT, Y_SAME)) * (1 + repeat);
    }
    (point == points && coordinates <= whole).then(|| r.take(coordinates))??;
    Some(())
}
fn composite(mut r: Reader, glyphs: usize) -> Option<Vec<u16>> {
    const WORDS: u16 = 1;
    const SCALE: u16 = 8;
    const MORE: u16 = 32;
    const TWO_SCALES: u16 = 64;
    const MATRIX: u16 = 128;
    const INSTRUCTIONS: u16 = 256;
    let (mut components, mut instructed) = (Vec::new(), false);
    loop {
        let (flags, component) = (r.u16()?, r.u16()?);
        let arguments = if flags & WORDS != 0 { 4 } else { 2 };
        let transform = if flags & SCALE != 0 { 2 } else if flags & TWO_SCALES != 0 { 4 } else if flags & MATRIX != 0 { 8 } else { 0 };
        r.take(arguments + transform)?;
        if usize::from(component) >= glyphs {
            return None;
        }
        components.push(component);
        instructed |= flags & INSTRUCTIONS != 0;
        if flags & MORE == 0 {
            break;
        }
    }
    if instructed {
        let length = r.u16()?;
        r.take(length.into())?;
    }
    Some(components)
}
// Whether no glyph is made of itself: each seen through once, its components before it.
fn acyclic(components: &[Vec<u16>]) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum Seen {
        No,
        Within,
        Done,
    }
    let mut seen = vec![Seen::No; components.len()];
    for glyph in 0..components.len() {
        let mut stack = vec![(glyph, 0)];
        while let Some((at, next)) = stack.pop() {
            if seen[at] == Seen::Done {
                continue;
            }
            seen[at] = Seen::Within;
            match components[at].get(next) {
                Some(&component) => {
                    stack.push((at, next + 1));
                    match seen[usize::from(component)] {
                        Seen::Within => return false,
                        Seen::No => stack.push((component.into(), 0)),
                        Seen::Done => {}
                    }
                }
                None => seen[at] = Seen::Done,
            }
        }
    }
    true
}

// A CFF table's own structure, with an outline for each glyph `maxp` counts.
fn cff_table(bytes: &[u8], glyphs: u16) -> Option<()> {
    let mut r = Reader(bytes);
    let (version, header, offset_size) = (r.u16()?, r.u8()?, r.u8()?);
    if version != 0x0100 || header != 4 || !(1..=4).contains(&offset_size) {
        return None;
    }
    let (names, dicts) = (index(&mut r)?, index(&mut r)?);
    let (strings, _subroutines) = (index(&mut r)?, index(&mut r)?);
    let ([name], [top]) = (&names[..], &dicts[..]) else { return None };
    // (…a first byte of 0 marks a font deleted from a set)
    let legal = |(i, &byte): (usize, &u8)| i == 0 && byte == 0 || byte.is_ascii_graphic() && !b"[](){}<>/%".contains(&byte);
    if name.len() > 127 || !name.iter().enumerate().all(legal) {
        return None;
    }
    let mut cff = Cff { bytes, glyphs, strings: STANDARD_STRINGS + strings.len(), read: HashSet::new() };
    let top = cff.font_dict(top)?;
    for font in top.fonts.iter().flatten() {
        let font = cff.font_dict(font)?;
        if font.charstrings.is_some() || font.fonts.is_some() || font.selected.is_some() {
            return None;
        }
    }
    // (…one glyph is too few, `.notdef` alone, and an outline has its `endchar` at the least)
    let outlines = top.charstrings.filter(|outlines| glyphs > 1 && outlines.len() == usize::from(glyphs))?;
    let fonts = top.fonts.map_or(0, |fonts| fonts.len());
    (outlines.iter().all(|outline| !outline.is_empty()) && top.selected.is_none_or(|last| usize::from(last) < fonts)).then_some(())
}
// (…the names every CFF has without a String INDEX of its own: TN5176 appendix A)
const STANDARD_STRINGS: usize = 391;

struct Cff<'a> {
    bytes: &'a [u8],
    glyphs: u16,
    strings: usize,
    // What has been read, by the operator that points to it and where: as many DICTs as there are may share it
    read: HashSet<(Operator, i32, i32)>,
}
// What a font's DICT points to that the rest of the table is held to.
#[derive(Default)]
struct FontDict<'a> {
    charstrings: Option<Vec<&'a [u8]>>,
    fonts: Option<Vec<&'a [u8]>>,
    selected: Option<u8>,
}
impl<'a> Cff<'a> {
    fn at(&self, offset: i32) -> Option<Reader<'a>> {
        self.bytes.get(usize::try_from(offset).ok()?..).filter(|rest| !rest.is_empty()).map(Reader)
    }
    // A Top DICT, or a Font DICT of a CID-keyed font's: each operator with the operands both browsers take of it, a real
    // number (None) where they do, and none twice that points to a table but a Private DICT's. (…FDSelect twice is Firefox's
    // to refuse, Chrome taking it.)
    fn font_dict(&mut self, dict: &'a [u8]) -> Option<FontDict<'a>> {
        use Operator::*;
        let mut found = FontDict::default();
        let (mut cid_keyed, mut names) = (false, None);
        for (n, (operator, operands)) in dict_entries(dict)?.into_iter().enumerate() {
            let named = |id: i32| usize::try_from(id).is_ok_and(|id| id < self.strings);
            match (operator, &operands[..]) {
                (Ros, &[Some(registry), Some(ordering), _]) if n == 0 && named(registry) && named(ordering) => cid_keyed = true,
                (Version | Notice | Copyright | FullName | FamilyName | Weight | PostScript | BaseFontName | FontName, &[Some(id)]) if named(id) => {}
                (FontBbox | Xuid | FontMatrix | BaseFontBlend, [_, ..]) => {}
                (UniqueId | ItalicAngle | UnderlinePosition | UnderlineThickness | PaintType | StrokeWidth | SyntheticBase, [_]) => {}
                (CidFontVersion | CidFontRevision | CidFontType | CidCount | UidBase, [_]) if cid_keyed => {}
                (CharstringType, [Some(2)]) | (IsFixedPitch, [Some(0 | 1)]) => {}
                // (…one of those predefined, by its number)
                (Charset, [Some(0..=2)]) | (Encoding, [Some(0 | 1)]) => {}
                (Charset, &[Some(offset)]) if names.is_none() => names = Some(offset),
                // (…a supplement to an encoding is refused)
                (Encoding, &[Some(offset)]) if self.at(offset)?.u8()? & 0x80 == 0 => {}
                (CharstringsOffset, &[Some(offset)]) if found.charstrings.is_none() => found.charstrings = Some(index(&mut self.at(offset)?)?),
                (FdArrayOffset, &[Some(offset)]) if found.fonts.is_none() => found.fonts = Some(index(&mut self.at(offset)?)?),
                (FdSelectOffset, &[Some(offset)]) if found.selected.is_none() => found.selected = Some(font_select(self.at(offset)?, self.glyphs)?),
                (PrivateDictRange, &[Some(length), Some(offset)]) => {
                    if self.read.insert((operator, offset, length)) {
                        self.private_dict(offset, length)?;
                    }
                }
                _ => return None,
            }
        }
        if let Some(offset) = names.filter(|&offset| self.read.insert((Charset, offset, cid_keyed.into()))) {
            // (…a CID-keyed font's are no names but numbers)
            charset(self.at(offset)?, self.glyphs, if cid_keyed { usize::MAX } else { self.strings })?;
        }
        Some(found)
    }
    // A font's Private DICT, and the subroutines it says where to find from its own start.
    fn private_dict(&mut self, offset: i32, length: i32) -> Option<()> {
        use Operator::*;
        let dict = self.bytes.get(usize::try_from(offset).ok()?..)?.get(..usize::try_from(length).ok()?)?;
        for (operator, operands) in dict_entries(dict)? {
            match (operator, &operands[..]) {
                (BlueValues | OtherBlues | FamilyBlues | FamilyOtherBlues, blues) if blues.len() % 2 == 0 => {}
                (StemSnapH | StemSnapV, [_, ..]) | (ForceBold, [Some(0 | 1)]) => {}
                (StdHw | StdVw | DefaultWidthX | NominalWidthX | BlueScale | BlueShift | BlueFuzz | LanguageGroup | ExpansionFactor | InitialRandomSeed, [_]) => {}
                (SubrsOffset, &[Some(subroutines @ 0..)]) => {
                    let at = offset.checked_add(subroutines)?;
                    if self.read.insert((operator, at, 0)) {
                        index(&mut self.at(at)?)?;
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }
}
// The operators of a DICT, each with its operands: an integer, None for a real number. (…48 of them and it is refused, as
// browsers count the operator among the 48 a DICT may stack)
fn dict_entries(dict: &[u8]) -> Option<Vec<(Operator, Vec<Option<i32>>)>> {
    let (mut entries, mut operands) = (Vec::new(), Vec::new());
    for token in dict::tokens(dict) {
        match token.ok()? {
            Token::Operator(operator) => entries.push((operator, std::mem::take(&mut operands))),
            Token::Operand(Number::I32(integer), None) => operands.push(Some(integer)),
            Token::Operand(..) => operands.push(None),
        }
        if operands.len() >= 48 {
            return None;
        }
    }
    Some(entries)
}
// The names of a CFF's glyphs past the first.
fn charset(mut r: Reader, glyphs: u16, names: usize) -> Option<()> {
    let format = r.u8()?;
    let mut named = 1;
    while named < u32::from(glyphs) {
        r.u16().filter(|&name| usize::from(name) < names)?;
        named += match format {
            0 => 1,
            1 => 1 + u32::from(r.u8()?),
            2 => 1 + u32::from(r.u16()?),
            _ => return None,
        };
    }
    (format <= 2).then_some(())
}
// Which font of a CID-keyed CFF's each glyph is of: the last there is.
fn font_select(mut r: Reader, glyphs: u16) -> Option<u8> {
    match r.u8()? {
        0 => r.take(glyphs.into())?.iter().copied().max(),
        3 => {
            let ranges = r.u16()?;
            let (mut last, mut most) = (None, None);
            for _ in 0..ranges {
                let (first, font) = (r.u16()?, r.u8()?);
                if first >= glyphs || if last.is_none() { first != 0 } else { last >= Some(first) } {
                    return None;
                }
                (last, most) = (Some(first), most.max(Some(font)));
            }
            let end = r.u16()?;
            most.filter(|_| last < Some(end) && end <= glyphs)
        }
        _ => None,
    }
}
// A CFF INDEX, read past: the objects it holds.
fn index<'a>(r: &mut Reader<'a>) -> Option<Vec<&'a [u8]>> {
    let count = usize::from(r.u16()?);
    if count == 0 {
        return Some(Vec::new());
    }
    let size = r.u8().filter(|size| (1..=4).contains(size))?;
    let offsets = r.take((count + 1) * usize::from(size))?.chunks(size.into());
    let offsets: Vec<usize> = offsets.map(|offset| offset.iter().fold(0, |sum, &byte| sum << 8 | usize::from(byte))).collect();
    // (…counted from the byte before the objects)
    if offsets[0] != 1 || !offsets.is_sorted() {
        return None;
    }
    let objects = r.take(offsets[count] - 1)?;
    Some(offsets.windows(2).map(|span| &objects[span[0] - 1..span[1] - 1]).collect())
}

// The character maps: the bounds of every one, and what the ones a browser reads say — one of Unicode's characters or a
// symbol font's among them.
fn cmap(bytes: &[u8], glyphs: u16) -> Option<()> {
    let mut r = Reader(bytes);
    let (version, count) = (r.u16()?, r.u16()?);
    if version != 0 || count == 0 {
        return None;
    }
    let maps: Vec<(u16, u16, usize)> = (0..count).map(|_| Some((r.u16()?, r.u16()?, r.u32()? as usize))).collect::<Option<_>>()?;
    let directory = bytes.len() - r.0.len();
    let mut read = HashSet::new();
    let mut mapped = false;
    for (platform, encoding, offset) in maps {
        let mut r = Reader(bytes.get(offset..).filter(|_| offset >= directory)?);
        let format = r.u16()?;
        let length = match format {
            0 | 4 => r.u16()?.into(),
            12 | 13 => {
                r.take(2)?;
                r.u32()? as usize
            }
            14 => r.u32()? as usize,
            _ => 0,
        };
        if !read.insert((offset, length, platform, encoding)) {
            continue;
        }
        let map = &bytes[offset..].get(..length)?;
        mapped |= matches!((platform, encoding, format), (0, 0 | 1 | 3, 4) | (0, 3 | 4, 12) | (3, 0 | 1, 4) | (3, 10, 12 | 13));
        match (platform, encoding, format) {
            (0, 0 | 1 | 3, 4) | (3, 0 | 1, 4) => segments(map, glyphs)?,
            (0, 3 | 4, 12) | (3, 10, 12) => groups(map, |characters, first| first + characters < u32::from(glyphs))?,
            (3, 10, 13) => groups(map, |_, first| first < u32::from(glyphs))?,
            (0, 5, 14) => variations(map)?,
            // (…the glyphs of a Macintosh map unchecked: Chrome 159 and Firefox 162)
            (1, 0, 0) => map.get(6..262).map(|_| ())?,
            _ => {}
        }
    }
    // (…of maps that are one another's, the same bytes; no others share any — one of another format than these is as good as
    // empty)
    let mut spans: Vec<_> = read.into_iter().filter(|&(_, length, ..)| length > 0).map(|(offset, length, ..)| (offset, offset + length)).collect();
    spans.sort_unstable();
    spans.dedup();
    (mapped && spans.is_sorted_by(|a, b| a.1 <= b.0)).then_some(())
}
// Format 4, "segment mapping to delta values": sorted segments that end at U+FFFF, every character's glyph one there is.
fn segments(map: &[u8], glyphs: u16) -> Option<()> {
    let mut r = Reader(map);
    r.take(4)?;
    let (language, doubled, search, selector, shift) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?, r.u16()?);
    let count = usize::from(doubled / 2);
    let log = count.checked_ilog2()?;
    let expected = 2u32 << log;
    if language != 0 || doubled % 2 != 0 || u32::from(search) != expected || u32::from(selector) != log || shift != doubled - search {
        return None;
    }
    let ends = r.u16s(count)?;
    if r.u16()? != 0 {
        return None;
    }
    let (starts, deltas) = (r.u16s(count)?, r.u16s(count)?);
    let offsets_at = map.len() - r.0.len();
    let offsets = r.u16s(count)?;
    const LAST: (u16, u16) = (0xffff, 0xffff);
    if (starts[count - 1], ends[count - 1]) != LAST {
        return None;
    }
    for i in 0..count {
        let last = i == count - 1;
        // (…U+FFFF twice over at the end, which some fonts have)
        if i > 0 && !(last && (starts[i - 1], ends[i - 1]) == LAST) && (ends[i] <= ends[i - 1] || starts[i] <= ends[i - 1]) {
            return None;
        }
        let offset = match offsets[i] {
            // (…or an offset of 65535 for that segment)
            odd if odd % 2 != 0 => if last { 0 } else { return None },
            even => usize::from(even),
        };
        for character in starts[i]..=ends[i] {
            let glyph = if offset == 0 {
                character.wrapping_add(deltas[i])
            } else {
                Reader(map.get(offsets_at + 2 * i + offset + 2 * usize::from(character - starts[i])..)?).u16()?
            };
            if glyph >= glyphs {
                return None;
            }
        }
    }
    Some(())
}
// Formats 12 and 13: sorted groups of characters, `held` being whether the font has the glyphs of one — of how many
// characters it has past its first, and its glyph.
fn groups(map: &[u8], held: impl Fn(u32, u32) -> bool) -> Option<()> {
    let mut r = Reader(map);
    r.take(8)?;
    let (language, count) = (r.u32()?, r.u32()?);
    if language != 0 || count == 0 {
        return None;
    }
    let mut last = None;
    for _ in 0..count {
        let (start, end, glyph) = (r.u32()?, r.u32()?, r.u32()?);
        if Some(start) <= last || end < start || end > 0x10ffff || glyph > 0xffff || !held(end - start, glyph) {
            return None;
        }
        last = Some(end);
    }
    Some(())
}
// Format 14: for each variation selector, sorted, the characters it leaves to the font's own map and those it gives a glyph —
// one the font has or not (Chrome and Firefox) — with nothing after the last of them.
fn variations(map: &[u8]) -> Option<()> {
    let mut r = Reader(map);
    r.take(6)?;
    let count = r.u32()?;
    if count == 0 {
        return None;
    }
    let (mut last, mut end) = (None, 0);
    for _ in 0..count {
        let (selector, defaults, mapped) = (r.u24()?, r.u32()? as usize, r.u32()? as usize);
        let known = matches!(selector, 0x180b..=0x180d | 0xfe00..=0xfe0f | 0xe0100..=0xe01ef);
        if !known || last >= Some(selector) || (defaults, mapped) == (0, 0) {
            return None;
        }
        last = Some(selector);
        if defaults != 0 {
            let mut r = Reader(map.get(defaults..)?);
            let mut last = 0;
            for _ in 0..r.u32().filter(|&n| n > 0)? {
                let (character, more) = (r.u24()?, r.u8()?);
                if character <= last || character > 0x10ffff {
                    return None;
                }
                last = character + u32::from(more);
            }
            end = end.max(map.len() - r.0.len());
        }
        if mapped != 0 {
            let mut r = Reader(map.get(mapped..)?);
            let mut last = 0;
            for _ in 0..r.u32().filter(|&n| n > 0)? {
                let (character, glyph) = (r.u24()?, r.u16()?);
                if character <= last || character > 0x10ffff || glyph == 0 {
                    return None;
                }
                last = character;
            }
            end = end.max(map.len() - r.0.len());
        }
    }
    (end == map.len()).then_some(())
}
