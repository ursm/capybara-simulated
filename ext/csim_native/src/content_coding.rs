// Fetch "handle content codings": a response's body as the network gave it, its Content-Encoding undone — what every
// consumer reads (the header stays; Resource Timing's `encodedBodySize` is the size before). The codings decoded here
// (`gzip` and its `x-gzip` alias, `deflate`, `br`; `identity` none) are applied in the order the header lists them, so
// undone last first; a body of any other — `zstd` among them, which Chrome and Firefox decode too — is left as it came
// (Fetch: "if codings are not supported, return bytes"). The spec says no more; Chrome (measured 2026-12-10) is lenient
// past a stream's end and before it: what follows a gzip member or a Brotli stream is ignored (a second gzip member
// too), a stream cut short gives what it decoded so far, and only bytes that are no stream of the coding fail — a
// network error as its body is read (`ERR_CONTENT_DECODING_FAILED`: fetch() rejects).

use std::borrow::Cow;
use std::io::Read;

// The codings `header` lists (a Content-Encoding value, its fields joined by commas), each lowercased — an empty one
// among them too, which is no coding decoded here (Chrome: "gzip, " leaves the body as it came).
fn codings(header: &str) -> Vec<String> {
    header.split(',').map(|c| c.trim().to_ascii_lowercase()).collect()
}

// `bytes` decoded of the codings `header` names — as they came where it names none, or one not decoded here; None for a
// failure.
pub(crate) fn decode<'a>(header: &str, bytes: &'a [u8]) -> Option<Cow<'a, [u8]>> {
    let codings = codings(header);
    if !codings.iter().all(|c| matches!(c.as_str(), "gzip" | "x-gzip" | "deflate" | "br" | "identity")) {
        return Some(Cow::Borrowed(bytes));
    }
    let mut body = Cow::Borrowed(bytes);
    for coding in codings.iter().rev() {
        body = Cow::Owned(match coding.as_str() {
            // (…a body that does not begin as a gzip member does is none, short as it may be)
            "gzip" | "x-gzip" if !body.starts_with(&[0x1f, 0x8b]) => return None,
            "gzip" | "x-gzip" => read_all(flate2::read::GzDecoder::new(&body[..]))?,
            // (…a zlib stream, as RFC 9110 names it — or the raw DEFLATE some servers send instead, which browsers take too)
            "deflate" => read_all(flate2::read::ZlibDecoder::new(&body[..])).or_else(|| read_all(flate2::read::DeflateDecoder::new(&body[..])))?,
            "br" => brotli(&body)?,
            _ => continue,
        });
    }
    Some(body)
}
// …a stream read to its end, or as far as it came where it is cut short; None where its bytes are no stream at all.
fn read_all(mut reader: impl Read) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    match reader.read_to_end(&mut out) {
        Ok(_) => Some(out),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Some(out),
        Err(_) => None,
    }
}

// A Brotli stream decoded: its output grown as the decoder asks for more, what follows its end ignored, as far as it came
// where it is cut short; None where it is no stream.
fn brotli(input: &[u8]) -> Option<Vec<u8>> {
    use brotli_decompressor::{BrotliDecompressStream, BrotliResult, BrotliState};
    let mut state = BrotliState::new(HeapAlloc, HeapAlloc, HeapAlloc);
    let (mut available_in, mut input_offset) = (input.len(), 0);
    let mut out = vec![0u8; (input.len() * 4).max(1024)];
    let (mut output_offset, mut total_out) = (0, 0);
    loop {
        let mut available_out = out.len() - output_offset;
        match BrotliDecompressStream(&mut available_in, &mut input_offset, input, &mut available_out, &mut output_offset, &mut out, &mut total_out, &mut state) {
            BrotliResult::ResultSuccess => {
                out.truncate(output_offset);
                return Some(out);
            }
            BrotliResult::NeedsMoreOutput => out.resize(out.len() * 2, 0),
            BrotliResult::NeedsMoreInput => {
                out.truncate(output_offset);
                return Some(out);
            }
            BrotliResult::ResultFailure => return None,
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
}
