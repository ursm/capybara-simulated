// The Compression Standard's contexts: what a CompressionStream or a DecompressionStream (streams.js) compresses or
// decompresses each of its chunks with, kept between them by realm and id — closed as its stream ends or fails, or as the
// stream is collected; a frame realm's go with it (`drop_realm`).
//
// The formats are DEFLATE's three — raw (RFC 1951), in a zlib stream (RFC 1950) and in a gzip member (RFC 1952) — and
// Brotli's (RFC 7932), which the standard has and Firefox ships, Chrome not. A decompressor is strict where a response's
// content coding (content_coding.rs) is lenient: a member's header, its checksum and its length are checked, a stream cut
// short is an error as it closes, and so is anything after its end, a second gzip member too — once what came before it is
// out. DEFLATE's are zlib's own (zlib-rs), which Chrome and Firefox run: what it refuses, and at which byte, is theirs.

use brotli::enc::encode::{BrotliEncoderOperation, BrotliEncoderStateStruct};
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use rustc_hash::FxHashMap;

use crate::content_coding::{Brotli, HeapAlloc};
use crate::dom::{realm_id, register, u8_array};

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Deflate,
    DeflateRaw,
    Gzip,
    Brotli,
}
impl Format {
    fn named(name: &str) -> Option<Format> {
        match name {
            "deflate" => Some(Format::Deflate),
            "deflate-raw" => Some(Format::DeflateRaw),
            "gzip" => Some(Format::Gzip),
            "brotli" => Some(Format::Brotli),
            _ => None,
        }
    }
}

// What a call left: its output, and whether its input is an error — after that output where it came past the stream's end.
#[derive(Debug, PartialEq)]
enum Outcome {
    Output(Pieces),
    Trailing(Pieces),
    Invalid,
    Truncated,
}

// A call's output, in the pieces the stream gives it in, each filled where it is and handed over as it is: a chunk that
// decompresses to a thousand times its size is in memory once.
#[derive(Debug, Default, PartialEq)]
struct Pieces(Vec<Vec<u8>>);
impl Pieces {
    // The last piece, with room left in it: another begun where it is full.
    fn open(&mut self) -> &mut Vec<u8> {
        if self.0.last().is_none_or(|piece| piece.len() == PIECE) {
            self.0.push(Vec::with_capacity(PIECE));
        }
        self.0.last_mut().expect("a piece was just begun")
    }
    fn extend(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let piece = self.open();
            let (now, rest) = bytes.split_at(bytes.len().min(PIECE - piece.len()));
            piece.extend_from_slice(now);
            bytes = rest;
        }
    }
    // …none of them empty, and the last one's room given back.
    fn closed(mut self) -> Self {
        if let Some(piece) = self.0.last_mut() {
            piece.shrink_to_fit();
        }
        self.0.retain(|piece| !piece.is_empty());
        self
    }
}
// (…both browsers' of a compressed chunk, Firefox's of a decompressed one too: Chrome's of that are 64 KiB)
const PIECE: usize = 16 * 1024;

// zlib's largest window, 32 KiB.
const WINDOW_BITS: u8 = 15;

// A stream of one of DEFLATE's formats, compressed.
struct Deflater(Compress);
impl Deflater {
    fn new(format: Format) -> Self {
        Deflater(match format {
            Format::Gzip => Compress::new_gzip(Compression::default(), WINDOW_BITS),
            _ => Compress::new(Compression::default(), format == Format::Deflate),
        })
    }
    // `input` compressed — and, `last`, the stream finished.
    fn push(&mut self, mut input: &[u8], last: bool) -> Pieces {
        let mut out = Pieces::default();
        let flush = if last { FlushCompress::Finish } else { FlushCompress::None };
        loop {
            let piece = out.open();
            let taken = self.0.total_in();
            let status = self.0.compress_vec(input, piece, flush).expect("a deflate stream not yet finished");
            input = &input[(self.0.total_in() - taken) as usize..];
            if status == Status::StreamEnd || !last && input.is_empty() && piece.len() < PIECE {
                return out.closed();
            }
        }
    }
}

// …and decompressed, `ended` once its end has come.
struct Inflater {
    inflate: Decompress,
    ended: bool,
}
impl Inflater {
    fn new(format: Format) -> Self {
        let inflate = match format {
            Format::Gzip => Decompress::new_gzip(WINDOW_BITS),
            _ => Decompress::new(format == Format::Deflate),
        };
        Inflater { inflate, ended: false }
    }
    fn push(&mut self, mut input: &[u8], last: bool) -> Outcome {
        let mut out = Pieces::default();
        while !self.ended {
            let piece = out.open();
            let taken = self.inflate.total_in();
            let Ok(status) = self.inflate.decompress_vec(input, piece, FlushDecompress::None) else { return Outcome::Invalid };
            input = &input[(self.inflate.total_in() - taken) as usize..];
            self.ended = status == Status::StreamEnd;
            // (…all taken, and room left it did not need: nothing more to give)
            if input.is_empty() && piece.len() < PIECE {
                break;
            }
        }
        decompressed(out, self.ended.then_some(input.len()), last)
    }
}
// What a decompressor's call comes to: its output, and the bytes left past the stream's end — None where that has not come.
fn decompressed(out: Pieces, left: Option<usize>, last: bool) -> Outcome {
    match left {
        Some(1..) => Outcome::Trailing(out.closed()),
        None if last => Outcome::Truncated,
        _ => Outcome::Output(out.closed()),
    }
}

// A Brotli stream compressed, with the encoder's own defaults — quality 11, a window of 4 MiB: Firefox's.
struct BrotliCompressor(BrotliEncoderStateStruct<HeapAlloc>);
impl brotli::enc::BrotliAlloc for HeapAlloc {}
impl BrotliCompressor {
    fn push(&mut self, input: &[u8], last: bool) -> Pieces {
        let op = if last { BrotliEncoderOperation::BROTLI_OPERATION_FINISH } else { BrotliEncoderOperation::BROTLI_OPERATION_PROCESS };
        let (mut available_in, mut taken, mut out) = (input.len(), 0, Pieces::default());
        let mut buf = vec![0; PIECE];
        loop {
            let (mut room, mut given) = (PIECE, 0);
            let went = self.0.compress_stream(op, &mut available_in, input, &mut taken, &mut room, &mut buf, &mut given, &mut None, &mut |_, _, _, _| ());
            assert!(went, "a Brotli stream not yet finished");
            out.extend(&buf[..given]);
            if available_in == 0 && !self.0.has_more_output() && (!last || self.0.is_finished()) {
                return out.closed();
            }
        }
    }
}

// …and decompressed, `ended` once its end has come.
#[derive(Default)]
struct BrotliDecompressor {
    stream: Brotli,
    ended: bool,
}
impl BrotliDecompressor {
    fn push(&mut self, input: &[u8], last: bool) -> Outcome {
        let mut out = Pieces::default();
        let left = if self.ended {
            Some(input.len())
        } else {
            match self.stream.feed(input, |bytes| out.extend(bytes)) {
                Some(left) => left,
                None => return Outcome::Invalid,
            }
        };
        self.ended = left.is_some();
        decompressed(out, left, last)
    }
}

enum Context {
    Deflate(Box<Deflater>),
    Inflate(Box<Inflater>),
    BrotliCompress(Box<BrotliCompressor>),
    BrotliDecompress(Box<BrotliDecompressor>),
}
impl Context {
    fn new(format: Format, decompress: bool) -> Self {
        match (format, decompress) {
            (Format::Brotli, false) => Context::BrotliCompress(Box::new(BrotliCompressor(BrotliEncoderStateStruct::new(HeapAlloc)))),
            (Format::Brotli, true) => Context::BrotliDecompress(Box::default()),
            (_, false) => Context::Deflate(Box::new(Deflater::new(format))),
            (_, true) => Context::Inflate(Box::new(Inflater::new(format))),
        }
    }
    fn push(&mut self, input: &[u8], last: bool) -> Outcome {
        match self {
            Context::Deflate(c) => Outcome::Output(c.push(input, last)),
            Context::Inflate(d) => d.push(input, last),
            Context::BrotliCompress(c) => Outcome::Output(c.push(input, last)),
            Context::BrotliDecompress(d) => d.push(input, last),
        }
    }
}

#[derive(Default)]
struct Contexts {
    next: u32,
    live: FxHashMap<(i32, u32), Context>,
}
fn contexts<'s>(scope: &'s mut v8::PinScope<'_, '_>) -> &'s mut Contexts {
    if scope.get_slot::<Contexts>().is_none() {
        scope.set_slot(Contexts::default());
    }
    scope.get_slot_mut::<Contexts>().expect("Contexts slot was just set")
}

// Every context realm `realm` left open (it is being disposed).
pub(crate) fn drop_realm(scope: &mut v8::PinScope<'_, '_>, realm: i32) {
    if let Some(all) = scope.get_slot_mut::<Contexts>() {
        all.live.retain(|&(owner, _), _| owner != realm);
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "compressionOpen", open_op);
    register(scope, ns, "compressionPush", push_op);
    register(scope, ns, "compressionClose", close_op);
}

// __dom.compressionOpen(format, decompress) -> a context's id, 0 for a format there is none of.
fn open_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(format) = Format::named(&args.get(0).to_rust_string_lossy(scope)) else { return rv.set_uint32(0) };
    let context = Context::new(format, args.get(1).is_true());
    let realm = realm_id(scope);
    let all = contexts(scope);
    all.next += 1;
    let id = all.next;
    all.live.insert((realm, id), context);
    rv.set_uint32(id);
}

// What `compressionPush` answers beside the output: the error the input is.
const TRAILING: u32 = 1;
const INVALID: u32 = 2;
const TRUNCATED: u32 = 3;

// __dom.compressionPush(id, bytes, last) -> [output, error]: a chunk's bytes (none where undefined) through the context —
// and, `last`, its end — as Uint8Arrays, and the error (0 for none) that ends the stream once they are enqueued. The
// context is spent after `last` and after an error.
fn push_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = (realm_id(scope), args.get(0).uint32_value(scope).unwrap_or(0));
    let Some(bytes) = crate::text_codec::bytes_arg(scope, args.get(1)) else { return };
    let last = args.get(2).is_true();
    let all = contexts(scope);
    let outcome = all.live.get_mut(&key).map_or(Outcome::Invalid, |context| context.push(&bytes, last));
    let (output, error) = match outcome {
        Outcome::Output(output) => (output, 0),
        Outcome::Trailing(output) => (output, TRAILING),
        Outcome::Invalid => (Pieces::default(), INVALID),
        Outcome::Truncated => (Pieces::default(), TRUNCATED),
    };
    if last || error != 0 {
        all.live.remove(&key);
    }
    let pieces: Vec<v8::Local<v8::Value>> = output.0.into_iter().map(|piece| u8_array(scope, piece)).collect();
    let pieces = v8::Array::new_with_elements(scope, &pieces);
    let error = v8::Integer::new_from_unsigned(scope, error);
    rv.set(v8::Array::new_with_elements(scope, &[pieces.into(), error.into()]).into());
}

// __dom.compressionClose(id): a context the page side is done with.
fn close_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let key = (realm_id(scope), args.get(0).uint32_value(scope).unwrap_or(0));
    contexts(scope).live.remove(&key);
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMATS: [Format; 4] = [Format::Deflate, Format::DeflateRaw, Format::Gzip, Format::Brotli];

    // (…a whole stream's outcome, its output in one)
    #[derive(Debug, PartialEq)]
    enum Whole {
        Output(Vec<u8>),
        Trailing(Vec<u8>),
        Invalid,
        Truncated,
    }

    fn compressed(format: Format, chunks: &[&[u8]]) -> Vec<u8> {
        let mut c = Context::new(format, false);
        let mut push = |chunk: &[u8], last| match c.push(chunk, last) {
            Outcome::Output(out) => out.0.concat(),
            error => panic!("{error:?}"),
        };
        let mut out: Vec<u8> = chunks.iter().flat_map(|chunk| push(chunk, false)).collect();
        out.extend(push(&[], true));
        out
    }
    fn decompressed(format: Format, chunks: &[&[u8]]) -> Whole {
        let mut d = Context::new(format, true);
        let mut out = Vec::new();
        for (chunk, last) in chunks.iter().map(|chunk| (*chunk, false)).chain([(&[][..], true)]) {
            match d.push(chunk, last) {
                Outcome::Output(more) => out.extend(more.0.concat()),
                Outcome::Trailing(more) => {
                    out.extend(more.0.concat());
                    return Whole::Trailing(out);
                }
                Outcome::Invalid => return Whole::Invalid,
                Outcome::Truncated => return Whole::Truncated,
            }
        }
        Whole::Output(out)
    }
    // (…bytes that compress little, past every buffer)
    fn noise(len: u32) -> Vec<u8> {
        (0..len).map(|i| (i.wrapping_mul(2_654_435_761) >> 7) as u8).collect()
    }

    #[test]
    fn what_is_compressed_decompresses_whole_or_byte_by_byte() {
        for format in FORMATS {
            for data in [Vec::new(), b"hello hello hello".to_vec(), noise(300_000), vec![0; 1_000_000]] {
                let stream = compressed(format, &data.chunks(77_777).collect::<Vec<_>>());
                assert_eq!(decompressed(format, &[&stream]), Whole::Output(data.clone()));
                assert_eq!(decompressed(format, &stream.chunks(1).collect::<Vec<_>>()), Whole::Output(data));
            }
        }
    }

    // A gzip member's header as zlib writes it: no name, no time, by a Unix system.
    const GZIP_HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];

    // (…Chrome's and Firefox's bytes of the same text; a header as the first chunk is written, an empty one too)
    #[test]
    fn a_stream_is_framed_as_zlib_frames_it() {
        let text = b"hello hello hello";
        assert!(compressed(Format::Deflate, &[text]).starts_with(&[0x78, 0x9c]));
        assert_eq!(compressed(Format::Gzip, &[text])[..10], GZIP_HEADER);
        assert_eq!(compressed(Format::Gzip, &[]), [&GZIP_HEADER[..], &[3, 0, 0, 0, 0, 0, 0, 0, 0, 0]].concat());
        for (format, header) in [(Format::Deflate, &[0x78, 0x9c][..]), (Format::Gzip, &GZIP_HEADER)] {
            assert_eq!(Context::new(format, false).push(&[], false), Outcome::Output(Pieces(vec![header.to_vec()])));
        }
        assert_eq!(Context::new(Format::DeflateRaw, false).push(text, false), Outcome::Output(Pieces::default()));
    }

    // (…a distance past the output's start, whose bytes there are none of: a decoder that gives zeros for them makes
    // a stream of anything)
    #[test]
    fn a_reference_before_the_start_is_an_error() {
        assert_eq!(decompressed(Format::DeflateRaw, &[&[0x4b, 0x04, 0xa2, 0, 0]]), Whole::Invalid);
        assert_eq!(decompressed(Format::DeflateRaw, &[&[0x4b, 0x04, 0x03, 0]]), Whole::Output(b"aaaaaa".to_vec()));
    }

    // (…zlib's reading of a header two bytes at a time)
    #[test]
    fn a_header_is_judged_as_zlib_reads_it() {
        for (format, cut, whole) in [
            (Format::Gzip, &[1][..], &[1, 0][..]),
            (Format::Gzip, &[0x1f, 0x8b, 7], &[0x1f, 0x8b, 7, 0]),
            (Format::Deflate, &[0x79], &[0x79, 0x9c]),
            (Format::Deflate, &[0x78, 0xbb, 0, 0, 0], &[0x78, 0xbb, 0, 0, 0, 0]),
        ] {
            assert_eq!(Context::new(format, true).push(cut, false), Outcome::Output(Pieces::default()));
            assert_eq!(Context::new(format, true).push(whole, false), Outcome::Invalid);
        }
    }

    #[test]
    fn output_comes_in_pieces() {
        let sizes = |outcome: Outcome| match outcome {
            Outcome::Output(out) => out.0.iter().map(Vec::len).collect::<Vec<_>>(),
            error => panic!("{error:?}"),
        };
        for format in FORMATS {
            let stream = compressed(format, &[&[0; 40_000]]);
            assert_eq!(sizes(Context::new(format, true).push(&stream, true)), [PIECE, PIECE, 40_000 - 2 * PIECE]);
            let whole = compressed(format, &[&[0; 2 * PIECE]]);
            assert_eq!(sizes(Context::new(format, true).push(&whole, true)), [PIECE, PIECE]);
        }
    }

    #[test]
    fn a_stream_cut_short_or_followed_by_more_is_an_error() {
        for format in FORMATS {
            let stream = compressed(format, &[b"hello"]);
            for cut in 0..stream.len() {
                assert_eq!(decompressed(format, &[&stream[..cut]]), Whole::Truncated, "{cut}");
            }
            assert_eq!(decompressed(format, &[&stream, &[]]), Whole::Output(b"hello".to_vec()));
            assert_eq!(decompressed(format, &[&stream, &[0]]), Whole::Trailing(b"hello".to_vec()));
            assert_eq!(decompressed(format, &[&[&stream[..], &stream].concat()]), Whole::Trailing(b"hello".to_vec()));
        }
    }

    // (…all of it there is, though the output fills a buffer on the way)
    #[test]
    fn a_stream_cut_short_gives_what_it_holds() {
        for format in FORMATS {
            let stream = compressed(format, &[&noise(100_000)]);
            let half = &stream[..stream.len() / 2];
            let given = |chunks: std::slice::Chunks<u8>| {
                let mut d = Context::new(format, true);
                let sizes = chunks.map(|chunk| match d.push(chunk, false) {
                    Outcome::Output(out) => out.0.concat().len(),
                    error => panic!("{error:?}"),
                });
                sizes.sum::<usize>()
            };
            assert_eq!(given(half.chunks(half.len())), given(half.chunks(1)));
        }
    }

    #[test]
    fn a_gzip_member_s_header_is_read_and_checked() {
        let body = &compressed(Format::Gzip, &[b"hello"])[10..];
        let member = |flags: u8, fields: &[u8]| {
            let mut header = GZIP_HEADER.to_vec();
            header[3] = flags;
            [&header[..], fields, body].concat()
        };
        // (…its extra field, its name and its comment)
        let named = member(0b1_1100, &[2, 0, 9, 9, b'a', 0, b'b', 0]);
        assert_eq!(decompressed(Format::Gzip, &[&named]), Whole::Output(b"hello".to_vec()));
        assert_eq!(decompressed(Format::Gzip, &named.chunks(1).collect::<Vec<_>>()), Whole::Output(b"hello".to_vec()));
        let mut crc = flate2::Crc::new();
        crc.update(&member(0b10, &[])[..10]);
        let own = (crc.sum() as u16).to_le_bytes();
        assert_eq!(decompressed(Format::Gzip, &[&member(0b10, &own)]), Whole::Output(b"hello".to_vec()));
        assert_eq!(decompressed(Format::Gzip, &[&member(0b10, &[own[0], own[1] ^ 1])]), Whole::Invalid);
        assert_eq!(decompressed(Format::Gzip, &[&member(0b10_0000, &[])]), Whole::Invalid);
        assert_eq!(decompressed(Format::Gzip, &[b"\x1f\x8c"]), Whole::Invalid);
    }

    #[test]
    fn a_wrong_checksum_is_an_error() {
        for (format, trailer) in [(Format::Deflate, 4), (Format::Gzip, 8)] {
            for i in 0..trailer {
                let mut stream = compressed(format, &[b"hello"]);
                let at = stream.len() - trailer + i;
                stream[at] ^= 1;
                assert_eq!(decompressed(format, &[&stream]), Whole::Invalid);
            }
        }
    }
}
