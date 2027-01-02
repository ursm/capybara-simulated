// Fetch "handle content codings": a response's body as the network gave it, its Content-Encoding undone — what every
// consumer reads (the header stays; Resource Timing's `encodedBodySize` is the size before). The codings decoded here
// (`gzip` and its `x-gzip` alias, `deflate`, `br`, `zstd`; `identity` none) are applied in the order the header lists
// them, so undone last first; a body of any other is left as it came (Fetch: "if codings are not supported, return
// bytes"). The spec says no more; Chrome and Firefox (159 and 162 measured 2026-12-28) are lenient past a stream's end and
// before it: what follows a gzip member, a zlib stream or a Brotli one is ignored (a second gzip member too), a stream cut
// short gives what it decoded so far — one cut in a gzip member's header, or before it, nothing — and only bytes that are
// no stream of the coding fail, as they come: a network error as its body is read (`ERR_CONTENT_DECODING_FAILED`: fetch()
// rejects). Zstandard (RFC 8878, its content coding RFC 9659) is stricter in
// both, Chrome and Firefox alike (measured 2026-12-11): its frames one after another, skippable ones among them, decode
// in turn, but bytes after a frame that begin none fail, as a frame's wrong checksum does, and one whose window is
// above the 8 MB RFC 9659 has decoders support — while one cut short still gives what it decoded.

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
    decoder.feed(bytes).map(Cow::Owned)
}

// Whether a body of the codings `header` names is another than the one that came.
pub(crate) fn is_undone(header: &str) -> bool {
    !Decoder::new(header).stages.is_empty()
}

// A body decoded as it comes, chunk by chunk — an event stream's, whose events are dispatched as its bytes arrive: each
// coding a stage, the last one the header names first, each stage's output the next one's input. None of them where the
// header names a coding not decoded here — the body then as it came.
pub(crate) struct Decoder {
    stages: Vec<Stage>,
}
// A coding's stage: the bytes that decide what it is awaited (a gzip member's header, the first two of a DEFLATE body),
// then its decoder; one whose stream ended takes nothing more. A gzip member's CRC and length are not checked, nor its
// header's CRC, as neither browser checks them: a footer cut short or wrong leaves what decoded.
enum Stage {
    GzipHeader(Vec<u8>),
    DeflateHeader(Vec<u8>),
    Deflate(flate2::write::DeflateDecoder<Vec<u8>>),
    Zlib(flate2::write::ZlibDecoder<Vec<u8>>),
    Brotli(Box<Brotli>),
    Zstd(Box<Zstd>),
    Ended,
}
impl Decoder {
    pub(crate) fn new(header: &str) -> Self {
        let codings = codings(header);
        if !codings.iter().all(|c| matches!(c.as_str(), "gzip" | "x-gzip" | "deflate" | "br" | "zstd" | "identity")) {
            return Decoder { stages: Vec::new() };
        }
        let stages = codings
            .iter()
            .rev()
            .filter_map(|c| match c.as_str() {
                "gzip" | "x-gzip" => Some(Stage::GzipHeader(Vec::new())),
                "deflate" => Some(Stage::DeflateHeader(Vec::new())),
                "br" => Some(Stage::Brotli(Box::default())),
                "zstd" => Some(Stage::Zstd(Box::default())),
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
}
impl Stage {
    fn feed(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        if bytes.is_empty() {
            return Some(Vec::new());
        }
        match self {
            Stage::GzipHeader(head) => {
                head.extend_from_slice(bytes);
                let Some(end) = gzip_header_end(head)? else { return Some(Vec::new()) };
                let body = head.split_off(end);
                *self = Stage::Deflate(flate2::write::DeflateDecoder::new(Vec::new()));
                return self.feed(&body);
            }
            Stage::DeflateHeader(head) => {
                head.extend_from_slice(bytes);
                let &[first, second, ..] = &head[..] else { return Some(Vec::new()) };
                let mut body = std::mem::take(head);
                // (…a zlib stream, as RFC 9110 names it: its header's method 8 and its check bits — or the raw DEFLATE some
                // servers send instead, which both browsers read by giving it the header it lacks: the four bytes after it,
                // where that many come, are its checksum then, and fail it)
                if first & 0x0f != 8 || u16::from_be_bytes([first, second]) % 31 != 0 {
                    body.splice(..0, [0x78, 0x01]);
                }
                *self = Stage::Zlib(flate2::write::ZlibDecoder::new(Vec::new()));
                return self.feed(&body);
            }
            _ => {}
        }
        let out = match self {
            Stage::Deflate(d) => written(d, bytes, |d| d.get_mut()),
            Stage::Zlib(d) => written(d, bytes, |d| d.get_mut()),
            Stage::Brotli(b) => {
                let mut out = Vec::new();
                b.feed(bytes, |more| out.extend_from_slice(more)).map(|left| (out, left.is_some()))
            }
            Stage::Zstd(z) => return z.feed(bytes),
            Stage::GzipHeader(_) | Stage::DeflateHeader(_) | Stage::Ended => return Some(Vec::new()),
        };
        let (out, ended) = out?;
        if ended {
            *self = Stage::Ended;
        }
        Some(out)
    }
}
// Where the header `head` begins with ends (RFC 1952 §2.3), None within it where that is still to come, and None for no
// gzip member, known as soon as a byte is wrong: its magic number, its method — and a reserved flag, which "must give an
// error" (Firefox's; Chrome reads past them).
fn gzip_header_end(head: &[u8]) -> Option<Option<usize>> {
    const HCRC: u8 = 2;
    const EXTRA: u8 = 4;
    const NAME: u8 = 8;
    const COMMENT: u8 = 16;
    const RESERVED: u8 = 0xe0;
    if head.iter().zip([0x1f, 0x8b, 8]).any(|(&byte, must)| byte != must) {
        return None;
    }
    let Some(&flags) = head.get(3) else { return Some(None) };
    if flags & RESERVED != 0 {
        return None;
    }
    let past_fields = || {
        let mut at = 10;
        if flags & EXTRA != 0 {
            at += 2 + usize::from(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?));
        }
        for text in [NAME, COMMENT] {
            if flags & text != 0 {
                at += 1 + head.get(at..)?.iter().position(|&byte| byte == 0)?;
            }
        }
        Some(if flags & HCRC != 0 { at + 2 } else { at })
    };
    Some(past_fields().filter(|&end| end <= head.len()))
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

// A Brotli stream decoded as it comes: its decoder's state kept from chunk to chunk. (A DecompressionStream's too:
// compression_streams.rs.)
pub(crate) struct Brotli {
    state: brotli_decompressor::BrotliState<HeapAlloc, HeapAlloc, HeapAlloc>,
    total_out: usize,
    // (…what a call decodes to before it is handed on)
    buf: Box<[u8]>,
}
impl Default for Brotli {
    fn default() -> Self {
        Brotli { state: brotli_decompressor::BrotliState::new(HeapAlloc, HeapAlloc, HeapAlloc), total_out: 0, buf: vec![0; 16 * 1024].into_boxed_slice() }
    }
}
impl Brotli {
    // What `input` decodes to, handed to `sink` as it does — and, where the stream ended in it, how many bytes of it are
    // left after that; None where it is no stream.
    pub(crate) fn feed(&mut self, input: &[u8], mut sink: impl FnMut(&[u8])) -> Option<Option<usize>> {
        use brotli_decompressor::{BrotliDecompressStream, BrotliResult};
        let (mut available_in, mut input_offset) = (input.len(), 0);
        loop {
            let (mut available_out, mut given) = (self.buf.len(), 0);
            let result = BrotliDecompressStream(&mut available_in, &mut input_offset, input, &mut available_out, &mut given, &mut self.buf, &mut self.total_out, &mut self.state);
            sink(&self.buf[..given]);
            match result {
                BrotliResult::ResultSuccess => return Some(Some(available_in)),
                BrotliResult::NeedsMoreInput if available_out > 0 => return Some(None),
                // (…more to give, or it may be: it asks for input with its output full, too)
                BrotliResult::NeedsMoreInput | BrotliResult::NeedsMoreOutput => {}
                BrotliResult::ResultFailure => return None,
            }
        }
    }
}
// A Zstandard stream decoded as it comes, by libzstd — Chrome's decoder and Firefox's: each block handed out as it
// decodes, so an event stream in one long frame dispatches its events as they arrive. Frames one after another decode in
// turn, a skippable one passed over, each frame's content checked against its checksum where it has one; None where the
// bytes are no stream — after a frame, ones that begin none (libzstd tells as soon as a byte departs from both magic
// numbers), a wrong checksum, a window above 8 MB — but for a frame whose declared content fits one output buffer and
// that has come whole, which libzstd decodes in one pass, with no window to hold (Chrome's and Firefox's alike, at
// their buffers' size). At the body's end nothing is left: what a frame cut short decoded is out already.
struct Zstd {
    dctx: zstd_safe::DCtx<'static>,
    // (…what a call decodes to before it is copied out: libzstd's recommended output size, one block's)
    buf: Box<[u8]>,
}
impl Default for Zstd {
    fn default() -> Self {
        let mut dctx = zstd_safe::DCtx::create();
        // (…RFC 9659 §3: "decoders MUST support a Window_Size of up to and including 8 MB, and encoders MUST NOT
        // generate frames requiring a Window_Size larger than 8 MB" — larger refused, as Chrome and Firefox refuse it;
        // which bounds what the decoder holds to that window and two blocks)
        dctx.set_parameter(zstd_safe::DParameter::WindowLogMax(ZSTD_MAX_WINDOW_LOG)).expect("windowLogMax in libzstd's range");
        Zstd { dctx, buf: vec![0; zstd_safe::DCtx::out_size()].into_boxed_slice() }
    }
}
const ZSTD_MAX_WINDOW_LOG: u32 = 23;
impl Zstd {
    fn feed(&mut self, input: &[u8]) -> Option<Vec<u8>> {
        let mut input = zstd_safe::InBuffer::around(input);
        let mut out = Vec::new();
        // (…until every byte is taken and what they decoded is out: a buffer it filled may have more to give)
        loop {
            let mut output = zstd_safe::OutBuffer::around(&mut self.buf[..]);
            self.dctx.decompress_stream(&mut output, &mut input).ok()?;
            let written = output.pos();
            out.extend_from_slice(&self.buf[..written]);
            if written < self.buf.len() && input.pos() == input.src.len() {
                return Some(out);
            }
        }
    }
}

// (…the decoder's memory from the global allocator: brotli-decompressor's `std` allocator is behind a feature no other
// user of the crate here turns on — wuff decodes WOFF2's Brotli the same way)
pub(crate) struct Cell<T>(Box<[T]>);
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
pub(crate) struct HeapAlloc;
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

    // (…the shapes both measured: a stream's trailing bytes and a second gzip member ignored, one cut short what it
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
        assert!(matches!(decode("compress", b"x"), Some(Cow::Borrowed(b"x"))));
        assert!(matches!(decode("gzip, compress", b"x"), Some(Cow::Borrowed(b"x"))));
        assert!(matches!(decode("gzip, ", b"x"), Some(Cow::Borrowed(b"x"))));
        assert!(decode("gzip", b"not gzip").is_none());
        assert!(decode("br", b"\xff\xff").is_none());
        // (…a copy of what came before the output's start; a single byte, though, of whatever block type, nothing)
        for (header, before) in [("deflate", &[][..]), ("deflate", &[0x78, 0x9c]), ("gzip", &gzip(b"")[..10])] {
            assert!(decode(header, &[before, &[0x4b, 0x04, 0xa2, 0, 0]].concat()).is_none());
        }
        assert!(decode("deflate", &[7]).unwrap().is_empty());
    }

    // (…each as Chrome 159 and Firefox 162 answer, 2026-12-28, but for the reserved flag)
    #[test]
    fn a_gzip_header_is_judged_as_far_as_it_comes() {
        let body = deflate(b"hello", false);
        let member = |header: &[u8]| decode("gzip", &[header, &body].concat()).map(Cow::into_owned);
        for cut in 0..10 {
            assert_eq!(decode("gzip", &gzip(b"hello")[..cut]).unwrap().as_ref(), b"", "{cut}");
        }
        for wrong in [&[0][..], &[0x1f, 0], &[0x1f, 0x8b, 7], &[0x1f, 0x8b, 0, 0], &[0x1f, 0x8b, 8, 0x20]] {
            assert!(decode("gzip", wrong).is_none(), "{wrong:?}");
        }
        let fields: [(u8, &[u8]); 5] = [(0, b""), (4, b"\x03\0abc"), (8, b"name\0"), (16, b"comment\0"), (31, b"\x01\0xname\0comment\0??")];
        for (flags, fields) in fields {
            let header = [&[0x1f, 0x8b, 8, flags, 0, 0, 0, 0, 0, 3], fields].concat();
            assert_eq!(member(&header).as_deref(), Some(&b"hello"[..]), "{flags}");
            assert_eq!(decode("gzip", &header[..header.len() - 1]).unwrap().as_ref(), b"", "{flags}");
        }
    }

    // (…the zlib stream both browsers make of it: nothing of its end checked until four bytes follow it)
    #[test]
    fn four_bytes_after_raw_deflate_are_its_checksum() {
        let raw = deflate(b"hello", false);
        let checksum = &deflate(b"hello", true)[..];
        let checksum = &checksum[checksum.len() - 4..];
        for after in [&b"g"[..], b"\0\0\0", checksum, &[checksum, b"garbage"].concat()] {
            assert_eq!(decode("deflate", &[&raw, after].concat()).unwrap().as_ref(), b"hello", "{after:?}");
        }
        for after in [&b"garb"[..], b"garbage", &[0; 4]] {
            assert!(decode("deflate", &[&raw, after].concat()).is_none(), "{after:?}");
        }
        assert_eq!(decode("deflate", &[&deflate(b"hello", true)[..], b"garbage"].concat()).unwrap().as_ref(), b"hello");
    }

    fn zstd(bytes: &[u8]) -> Vec<u8> {
        let mut frame = Vec::with_capacity(bytes.len() + 64);
        zstd_safe::compress(&mut frame, bytes, 3).unwrap();
        frame
    }
    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    // (…"hello world " 200 times and "hello", each a frame with its checksum: Python's `compression.zstd`)
    fn zstd_hello_world() -> Vec<u8> {
        hex("28b52ffd6460089d00006068656c6c6f20776f726c6420010051b95f929d79a4ad")
    }
    fn zstd_hello() -> Vec<u8> {
        hex("28b52ffd240529000068656c6c6fa36d9f88")
    }

    // (…the shapes Chrome and Firefox measured: frames one after another, a skippable one passed over, one cut short what
    // it decoded — but bytes after a frame that begin none, a wrong checksum, or a window above 8 MB a failure)
    #[test]
    fn zstd_frames_decode_in_turn_and_what_is_no_frame_fails() {
        let text = b"hello world ".repeat(200);
        assert_eq!(decode("zstd", &zstd_hello_world()).unwrap().as_ref(), &text[..]);
        assert_eq!(decode("zstd", &[zstd_hello(), zstd_hello()].concat()).unwrap().as_ref(), b"hellohello");
        let skippable = [&hex("502a4d1804000000")[..], b"abcd", &zstd_hello()].concat();
        assert_eq!(decode("zstd", &skippable).unwrap().as_ref(), b"hello");
        assert_eq!(decode("gzip, zstd", &[zstd_hello(), zstd_hello()].concat().as_slice()[..0]).unwrap().as_ref(), b"");
        let hello = zstd_hello();
        assert!(decode("zstd", &hello[..hello.len() / 2]).unwrap().is_empty());
        assert_eq!(decode("zstd", &hello[..hello.len() - 2]).unwrap().as_ref(), b"hello");
        // (…a last block whose checksum is cut short: the block out all the same)
        let many = hex("28b52ffd0468a500006068656c6c6f20776f726c64200100b1d4cf4b1233b771ae");
        assert_eq!(decode("zstd", &many).unwrap().as_ref(), &b"hello world ".repeat(10000)[..]);
        assert_eq!(decode("zstd", &many[..many.len() - 2]).unwrap().as_ref(), &b"hello world ".repeat(10000)[..]);
        // (…and of one cut short in a block, the blocks before it, each out as it decoded)
        let blocks = hex("28b52ffd0468a400006068656c6c6f20776f726c64200100f1ffcf4b12440000000100fdffcf0b104500000001003d7e39000264482c27");
        let text = b"hello world ".repeat(30000);
        assert_eq!(decode("zstd", &blocks).unwrap().as_ref(), &text[..]);
        assert_eq!(decode("zstd", &blocks[..blocks.len() - 8]).unwrap().as_ref(), &text[..2 << 17]);
        assert_eq!(decode("zstd", &[&hello[..], &hex("28b5")].concat()).unwrap().as_ref(), b"hello");
        assert!(decode("zstd", &[&hello[..], b"garbage!"].concat()).is_none());
        assert!(decode("zstd", &[&hello[..], b"g"].concat()).is_none());
        let mut wrong = hello.clone();
        *wrong.last_mut().unwrap() ^= 0xff;
        assert!(decode("zstd", &wrong).is_none());
        assert!(decode("zstd", &hex("28b52ffda000000001")).is_none());
        // (…but one whose window is above 8 MB and whose declared content, come whole, fits one output buffer decodes:
        // libzstd's single pass, which holds no window — a 16 MB window, 256 bytes of content, a raw block)
        let wide = [hex("28b52ffd40700000010800"), vec![b'a'; 256]].concat();
        assert_eq!(decode("zstd", &wide).unwrap().as_ref(), &[b'a'; 256][..]);
        assert!(decode("zstd", b"plain text").is_none());
    }

    // (…a body decoded as it comes gives, chunk by chunk, what it gives whole — each chunk's output as far as it decodes)
    #[test]
    fn a_body_decoded_as_it_comes_gives_what_it_gives_whole() {
        let text: Vec<u8> = (0..4000u32).flat_map(|i| format!("data: {i}\n\n").into_bytes()).collect();
        let br = [0x0b, 0x02, 0x80, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x03];
        let hello_world = b"hello world ".repeat(200);
        // (…a frame of several blocks, no checksum, its content known: more than two output buffers' worth)
        let big = text.repeat(8);
        let cases: [(&str, Vec<u8>, &[u8]); 8] = [
            ("gzip", gzip(&text), &text),
            ("deflate", deflate(&text, true), &text),
            ("deflate", deflate(&text, false), &text),
            ("deflate, gzip", gzip(&deflate(&text, true)), &text),
            ("br", [&br[..], b"xx"].concat(), b"hello"),
            ("zstd", [zstd_hello_world(), hex("502a4d1801000000"), b"x".to_vec(), zstd_hello()].concat(), &[&hello_world[..], b"hello"].concat()),
            ("zstd, gzip", gzip(&zstd_hello_world()), &hello_world),
            ("zstd", zstd(&big), &big),
        ];
        for (header, body, want) in cases {
            for size in [1, 7, 4096] {
                let mut d = Decoder::new(header);
                let mut out = Vec::new();
                for chunk in body.chunks(size) {
                    out.extend(d.feed(chunk).unwrap());
                }
                assert_eq!(out, want, "{header} by {size}");
            }
        }
        // (…the first events of a gzip stream out before its end comes)
        let body = gzip(&text);
        let mut d = Decoder::new("gzip");
        assert!(d.feed(&body[..body.len() / 2]).unwrap().starts_with(b"data: 0\n\n"));
        // (…and those of one zstd frame before it ends — its first blocks of several, 128 KB of content each: libzstd
        // hands out each block as it decodes it)
        let events: Vec<u8> = (0..40000u32).flat_map(|i| format!("data: {i}\n\n").into_bytes()).collect();
        let frame = zstd(&events);
        let mut d = Decoder::new("zstd");
        assert!(d.feed(&frame[..frame.len() / 2]).unwrap().starts_with(b"data: 0\n\n"));
        // (…bytes that are no stream fail as they come)
        assert!(Decoder::new("gzip").feed(b"no").is_none());
    }
}
