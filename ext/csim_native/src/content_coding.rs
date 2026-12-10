// Fetch "handle content codings": a response's body as the network gave it, its Content-Encoding undone — what every
// consumer reads (the header stays; Resource Timing's `encodedBodySize` is the size before). The codings decoded here
// (`gzip` and its `x-gzip` alias, `deflate`, `br`; `identity` none) are applied in the order the header lists them, so
// undone last first; a body of any other — `zstd` among them, which Chrome and Firefox decode too — is left as it came
// (Fetch: "if codings are not supported, return bytes"). The spec says no more; Chrome (measured 2026-12-10) is lenient
// past a stream's end and before it: what follows a gzip member or a Brotli stream is ignored (a second gzip member
// too), a stream cut short gives what it decoded so far, and only bytes that are no stream of the coding fail — a
// network error as its body is read (`ERR_CONTENT_DECODING_FAILED`: fetch() rejects).

use std::borrow::Cow;

// The codings `header` lists (a Content-Encoding value, its fields joined by commas), each lowercased — an empty one
// among them too, which is no coding decoded here (Chrome: "gzip, " leaves the body as it came).
fn codings(header: &str) -> Vec<String> {
    header.split(',').map(|c| c.trim().to_ascii_lowercase()).collect()
}

// `bytes` decoded of the codings `header` names — as they came where it names none, or one not decoded here; None for a
// failure: a whole body read through a `Decoder`.
pub(crate) fn decode<'a>(header: &str, bytes: &'a [u8]) -> Option<Cow<'a, [u8]>> {
    let mut decoder = Decoder::new(header);
    if decoder.stages.is_empty() {
        return Some(Cow::Borrowed(bytes));
    }
    let mut body = decoder.feed(bytes)?;
    body.extend(decoder.end()?);
    Some(Cow::Owned(body))
}

// A body decoded as it comes, chunk by chunk — an event stream's, whose events are dispatched as its bytes arrive: each
// coding a stage, the last one the header names first, each stage's output the next one's input. None of them where the
// header names a coding not decoded here — the body then as it came.
pub(crate) struct Decoder {
    stages: Vec<Stage>,
}
// A coding's stage: its first two bytes awaited where they decide what it is (a gzip member's magic number, a zlib
// header or raw DEFLATE), then its decoder; one whose stream ended takes nothing more (what follows a gzip member or a
// Brotli stream is ignored — a second gzip member too: Chrome's). A gzip member's CRC and length are not checked,
// as Chrome checks neither: a footer cut short or wrong leaves what decoded.
enum Stage {
    Sniff(Sniffed, Vec<u8>),
    Gzip(flate2::write::GzDecoder<Vec<u8>>),
    Zlib(flate2::write::ZlibDecoder<Vec<u8>>),
    Deflate(flate2::write::DeflateDecoder<Vec<u8>>),
    Brotli(Box<Brotli>),
    Ended,
}
#[derive(Clone, Copy)]
enum Sniffed {
    Gzip,
    Deflate,
}
impl Decoder {
    pub(crate) fn new(header: &str) -> Self {
        let codings = codings(header);
        if !codings.iter().all(|c| matches!(c.as_str(), "gzip" | "x-gzip" | "deflate" | "br" | "identity")) {
            return Decoder { stages: Vec::new() };
        }
        let stages = codings
            .iter()
            .rev()
            .filter_map(|c| match c.as_str() {
                "gzip" | "x-gzip" => Some(Stage::Sniff(Sniffed::Gzip, Vec::new())),
                "deflate" => Some(Stage::Sniff(Sniffed::Deflate, Vec::new())),
                "br" => Some(Stage::Brotli(Box::default())),
                _ => None,
            })
            .collect();
        Decoder { stages }
    }
    // What the body's next `bytes` decode to so far; None where they are no stream of a coding (a network error).
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        let mut data = bytes.to_vec();
        for stage in &mut self.stages {
            data = stage.feed(&data)?;
        }
        Some(data)
    }
    // …and what is left at the body's end: none, but where a stage that still awaits its first two bytes has one — a
    // body too short to be a gzip member, a failure; a single byte of DEFLATE decoded as raw.
    pub(crate) fn end(&mut self) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        for stage in &mut self.stages {
            let mut out = stage.feed(&data)?;
            out.extend(stage.end()?);
            data = out;
        }
        Some(data)
    }
}
impl Stage {
    fn feed(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        if bytes.is_empty() {
            return Some(Vec::new());
        }
        if let Stage::Sniff(kind, head) = self {
            head.extend_from_slice(bytes);
            if head.len() < 2 {
                return Some(Vec::new());
            }
            let (kind, head) = (*kind, std::mem::take(head));
            *self = match kind {
                // (…a body that does not begin as a gzip member does is none)
                Sniffed::Gzip if !head.starts_with(&[0x1f, 0x8b]) => return None,
                Sniffed::Gzip => Stage::Gzip(flate2::write::GzDecoder::new(Vec::new())),
                // (…a zlib stream, as RFC 9110 names it — or the raw DEFLATE some servers send instead, which browsers
                // take too: a zlib header's method 8 and its check bits)
                Sniffed::Deflate if head[0] & 0x0f == 8 && (u16::from(head[0]) << 8 | u16::from(head[1])) % 31 == 0 => Stage::Zlib(flate2::write::ZlibDecoder::new(Vec::new())),
                Sniffed::Deflate => Stage::Deflate(flate2::write::DeflateDecoder::new(Vec::new())),
            };
            return self.feed(&head);
        }
        let out = match self {
            Stage::Gzip(d) => written(d, bytes, |d| d.get_mut()),
            Stage::Zlib(d) => written(d, bytes, |d| d.get_mut()),
            Stage::Deflate(d) => written(d, bytes, |d| d.get_mut()),
            Stage::Brotli(b) => b.feed(bytes),
            Stage::Sniff(..) | Stage::Ended => return Some(Vec::new()),
        };
        let (out, ended) = out?;
        if ended {
            *self = Stage::Ended;
        }
        Some(out)
    }
    fn end(&mut self) -> Option<Vec<u8>> {
        match std::mem::replace(self, Stage::Ended) {
            Stage::Sniff(Sniffed::Gzip, head) if !head.is_empty() => None,
            Stage::Sniff(Sniffed::Deflate, head) => {
                *self = Stage::Deflate(flate2::write::DeflateDecoder::new(Vec::new()));
                self.feed(&head)
            }
            _ => Some(Vec::new()),
        }
    }
}
// `bytes` written to a decoder, what it decoded of them taken out of it (`inner`) — and whether its stream ended, after
// which nothing more is written; None where they are no stream.
fn written<W: std::io::Write>(decoder: &mut W, mut bytes: &[u8], inner: impl Fn(&mut W) -> &mut Vec<u8>) -> Option<(Vec<u8>, bool)> {
    let mut ended = false;
    while !bytes.is_empty() {
        match decoder.write(bytes) {
            Ok(0) => {
                ended = true;
                break;
            }
            Ok(n) => bytes = &bytes[n..],
            Err(_) => return None,
        }
    }
    decoder.flush().ok()?;
    Some((std::mem::take(inner(decoder)), ended))
}

// A Brotli stream decoded as it comes: its decoder's state kept from chunk to chunk, its output grown as the decoder asks
// for more; None where it is no stream.
struct Brotli {
    state: brotli_decompressor::BrotliState<HeapAlloc, HeapAlloc, HeapAlloc>,
    total_out: usize,
}
impl Default for Brotli {
    fn default() -> Self {
        Brotli { state: brotli_decompressor::BrotliState::new(HeapAlloc, HeapAlloc, HeapAlloc), total_out: 0 }
    }
}
impl Brotli {
    fn feed(&mut self, input: &[u8]) -> Option<(Vec<u8>, bool)> {
        use brotli_decompressor::{BrotliDecompressStream, BrotliResult};
        let (mut available_in, mut input_offset) = (input.len(), 0);
        let mut out = vec![0u8; (input.len() * 4).max(1024)];
        let mut output_offset = 0;
        loop {
            let mut available_out = out.len() - output_offset;
            match BrotliDecompressStream(&mut available_in, &mut input_offset, input, &mut available_out, &mut output_offset, &mut out, &mut self.total_out, &mut self.state) {
                BrotliResult::ResultSuccess => {
                    out.truncate(output_offset);
                    return Some((out, true));
                }
                BrotliResult::NeedsMoreOutput => out.resize(out.len() * 2, 0),
                BrotliResult::NeedsMoreInput => {
                    out.truncate(output_offset);
                    return Some((out, false));
                }
                BrotliResult::ResultFailure => return None,
            }
        }
    }
}
// (…the decoder's memory from the global allocator: brotli-decompressor's `std` allocator is behind a feature no other
// user of the crate here turns on — wuff decodes WOFF2's Brotli the same way)
struct Cell<T>(Box<[T]>);
impl<T> Default for Cell<T> {
    fn default() -> Self {
        Cell(Vec::new().into_boxed_slice())
    }
}
impl<T> brotli_decompressor::SliceWrapper<T> for Cell<T> {
    fn slice(&self) -> &[T] {
        &self.0
    }
}
impl<T> brotli_decompressor::SliceWrapperMut<T> for Cell<T> {
    fn slice_mut(&mut self) -> &mut [T] {
        &mut self.0
    }
}
struct HeapAlloc;
impl<T: Clone + Default> brotli_decompressor::Allocator<T> for HeapAlloc {
    type AllocatedMemory = Cell<T>;
    fn alloc_cell(&mut self, len: usize) -> Cell<T> {
        Cell(vec![T::default(); len].into_boxed_slice())
    }
    fn free_cell(&mut self, _data: Cell<T>) {}
}

// Capybara::Simulated::Native.content_decoded(body, header) -> `body` decoded of the codings its Content-Encoding `header`
// names (`decode`) — a UTF-8 String of the bytes, as a body the host reads is — `body` itself where there is nothing to
// undo, nil for a failure.
pub(crate) fn decoded_for_ruby(ruby: &magnus::Ruby, body: magnus::RString, header: String) -> Option<magnus::RString> {
    // SAFETY: the bytes are read here, no Ruby code running meanwhile to move or free them.
    let decoded = match decode(&header, unsafe { body.as_slice() })? {
        Cow::Borrowed(_) => return Some(body),
        Cow::Owned(bytes) => bytes,
    };
    // (…tagged as the host's text is: the bytes re-enter its UTF-8 pipeline as an undecoded body does)
    Some(ruby.enc_str_new(&decoded, ruby.utf8_encoding()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(bytes).unwrap();
        e.finish().unwrap()
    }
    fn deflate(bytes: &[u8], zlib: bool) -> Vec<u8> {
        if zlib {
            let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(bytes).unwrap();
            e.finish().unwrap()
        } else {
            let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(bytes).unwrap();
            e.finish().unwrap()
        }
    }

    #[test]
    fn each_coding_is_undone_last_first() {
        let text = b"hello, hello, hello";
        assert_eq!(decode("gzip", &gzip(text)).unwrap().as_ref(), text);
        assert_eq!(decode(" X-GZIP ", &gzip(text)).unwrap().as_ref(), text);
        assert_eq!(decode("deflate", &deflate(text, true)).unwrap().as_ref(), text);
        assert_eq!(decode("deflate", &deflate(text, false)).unwrap().as_ref(), text);
        assert_eq!(decode("deflate, gzip", &gzip(&deflate(text, true))).unwrap().as_ref(), text);
        assert_eq!(decode("identity,gzip", &gzip(text)).unwrap().as_ref(), text);
        // (…`br` of "hello": a Brotli stream as the reference encoder writes it at quality 11)
        assert_eq!(decode("br", &[0x0b, 0x02, 0x80, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x03]).unwrap().as_ref(), b"hello");
    }

    // (…the shapes Chrome measured: a stream's trailing bytes and a second gzip member ignored, one cut short what it
    // decoded)
    #[test]
    fn what_follows_a_stream_is_ignored_and_one_cut_short_gives_what_it_decoded() {
        let one = gzip(b"one");
        assert_eq!(decode("gzip", &[&one[..], b"garbage"].concat()).unwrap().as_ref(), b"one");
        assert_eq!(decode("gzip", &[&one[..], &gzip(b"two")[..]].concat()).unwrap().as_ref(), b"one");
        let hello = gzip(b"hello world");
        assert_eq!(decode("gzip", &hello[..hello.len() - 8]).unwrap().as_ref(), b"hello world");
        assert!(b"hello world".starts_with(&decode("gzip", &hello[..hello.len() - 12]).unwrap()));
        let zlib = deflate(b"hello world", true);
        assert_eq!(decode("deflate", &zlib[..zlib.len() - 4]).unwrap().as_ref(), b"hello world");
        let br = [0x0b, 0x02, 0x80, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x03];
        assert_eq!(decode("br", &[&br[..], b"xx"].concat()).unwrap().as_ref(), b"hello");
        assert!(b"hello".starts_with(&decode("br", &br[..br.len() - 2]).unwrap()));
    }

    #[test]
    fn a_body_of_a_coding_not_decoded_is_as_it_came_and_one_that_is_no_stream_is_none() {
        assert!(matches!(decode("", b"x"), Some(Cow::Borrowed(b"x"))));
        assert!(matches!(decode("zstd", b"x"), Some(Cow::Borrowed(b"x"))));
        assert!(matches!(decode("gzip, compress", b"x"), Some(Cow::Borrowed(b"x"))));
        assert!(matches!(decode("gzip, ", b"x"), Some(Cow::Borrowed(b"x"))));
        assert!(decode("gzip", b"not gzip").is_none());
        assert!(decode("br", b"\xff\xff").is_none());
    }

    // (…a body decoded as it comes gives, chunk by chunk, what it gives whole — each chunk's output as far as it decodes)
    #[test]
    fn a_body_decoded_as_it_comes_gives_what_it_gives_whole() {
        let text: Vec<u8> = (0..4000u32).flat_map(|i| format!("data: {i}\n\n").into_bytes()).collect();
        let br = [0x0b, 0x02, 0x80, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x03];
        let cases: [(&str, Vec<u8>, &[u8]); 5] = [
            ("gzip", gzip(&text), &text),
            ("deflate", deflate(&text, true), &text),
            ("deflate", deflate(&text, false), &text),
            ("deflate, gzip", gzip(&deflate(&text, true)), &text),
            ("br", [&br[..], b"xx"].concat(), b"hello"),
        ];
        for (header, body, want) in cases {
            for size in [1, 7, 4096] {
                let mut d = Decoder::new(header);
                let mut out = Vec::new();
                for chunk in body.chunks(size) {
                    out.extend(d.feed(chunk).unwrap());
                }
                out.extend(d.end().unwrap());
                assert_eq!(out, want, "{header} by {size}");
            }
        }
        // (…the first events of a gzip stream out before its end comes)
        let body = gzip(&text);
        let mut d = Decoder::new("gzip");
        assert!(d.feed(&body[..body.len() / 2]).unwrap().starts_with(b"data: 0\n\n"));
        // (…bytes that are no stream fail as they come)
        assert!(Decoder::new("gzip").feed(b"no").is_none());
        assert!(Decoder::new("gzip").end().unwrap().is_empty());
        let mut short = Decoder::new("gzip");
        assert_eq!(short.feed(b"\x1f"), Some(Vec::new()));
        assert!(short.end().is_none());
    }
}
