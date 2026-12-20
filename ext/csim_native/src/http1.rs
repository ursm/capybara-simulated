// An HTTP/1.1 response as a connection brings it (RFC 9112): its head — the status line and the header fields up to the
// blank line that ends them — and a chunked body's chunks undone (§7.1). Read where the host speaks HTTP/1.1 itself
// rather than through Rack: an event stream's connection of its own (browser.rb `event_stream_transport`), what a
// hijacking middleware writes to the socket it took (`run_hijacked_pipe_read`), a WebSocket's opening handshake
// (ws_handshake.rs).

use magnus::{Error, RArray, RHash, RString, Ruby};

// A response's head: its status code, its status line's reason phrase (none where it gives none), and its header
// fields, each name and value as the bytes the wire has, the value's surrounding whitespace trimmed, in order.
pub(crate) struct Head<'a> {
    pub(crate) status: u16,
    pub(crate) reason: Option<&'a [u8]>,
    pub(crate) fields: Vec<(&'a [u8], &'a [u8])>,
}

// The head of the response `bytes` begins with — the status line, then the fields up to a blank line or the bytes'
// end — none where its first line is no status line (`HTTP/<version> <3 digits>`): a line ends at LF, a CR before it
// dropped; a field line with no colon is skipped.
pub(crate) fn head(bytes: &[u8]) -> Option<Head<'_>> {
    let mut lines = bytes.split(|&b| b == b'\n').map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let (status, reason) = status_line(lines.next()?)?;
    let fields = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| {
            let colon = line.iter().position(|&b| b == b':')?;
            Some((line[..colon].trim_ascii(), line[colon + 1..].trim_ascii()))
        })
        .collect();
    Some(Head { status, reason, fields })
}

// `HTTP/<version> <status>[ <reason>]`: the status and the reason phrase.
fn status_line(line: &[u8]) -> Option<(u16, Option<&[u8]>)> {
    let rest = line.strip_prefix(b"HTTP/")?;
    let space = rest.iter().position(|&b| b == b' ' || b == b'\t')?;
    if space == 0 || !rest[..space].iter().all(|b| b.is_ascii_digit() || *b == b'.') {
        return None;
    }
    let rest = rest[space..].trim_ascii_start();
    let digits = rest.get(..3).filter(|d| d.iter().all(u8::is_ascii_digit))?;
    if rest.get(3).is_some_and(|b| b.is_ascii_digit()) {
        return None;
    }
    let status = digits.iter().fold(0u16, |n, d| n * 10 + u16::from(d - b'0'));
    let reason = rest.get(4..).filter(|_| rest.get(3) == Some(&b' '));
    Some((status, reason))
}

// Where a response's head ends in `bytes` — the offset its body begins at, past the blank line (CRLF CRLF, or a bare
// LF LF) — none while it has not.
pub(crate) fn head_end(bytes: &[u8]) -> Option<usize> {
    let crlf = bytes.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
    let lf = bytes.windows(2).position(|w| w == b"\n\n").map(|i| i + 2);
    match (crlf, lf) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

// Whether a head's Transfer-Encoding is chunked.
pub(crate) fn chunked(head: &Head<'_>) -> bool {
    head.fields.iter().any(|(name, value)| name.eq_ignore_ascii_case(b"transfer-encoding") && value.split(|&b| b == b',').any(|c| c.trim_ascii().eq_ignore_ascii_case(b"chunked")))
}

// A chunked body's decoder, fed the bytes as they come: each chunk a hex size line (its extensions after `;` dropped)
// and that many bytes and a CRLF, up to the zero-size chunk, whose trailers are dropped.
#[derive(Default)]
pub(crate) struct Chunks {
    pending: Vec<u8>,
    // The bytes of the current chunk still to come (and then its CRLF), none between chunks.
    left: Option<usize>,
    done: bool,
}

impl Chunks {
    // The body bytes `bytes` completes, in order.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        if self.done {
            return out;
        }
        self.pending.extend_from_slice(bytes);
        let mut at = 0;
        loop {
            match self.left {
                None => {
                    let Some(eol) = self.pending[at..].iter().position(|&b| b == b'\n') else { break };
                    let line = self.pending[at..at + eol].strip_suffix(b"\r").unwrap_or(&self.pending[at..at + eol]);
                    let size = line.split(|&b| b == b';').next().unwrap_or_default().trim_ascii();
                    let size = std::str::from_utf8(size).ok().and_then(|s| usize::from_str_radix(s, 16).ok()).unwrap_or(0);
                    at += eol + 1;
                    if size == 0 {
                        self.done = true;
                        break;
                    }
                    self.left = Some(size);
                }
                Some(left) => {
                    let take = left.min(self.pending.len() - at);
                    out.extend_from_slice(&self.pending[at..at + take]);
                    at += take;
                    if take < left {
                        self.left = Some(left - take);
                        break;
                    }
                    // (…and its CRLF, once it is there)
                    let crlf = if self.pending[at..].starts_with(b"\r\n") {
                        2
                    } else if self.pending[at..].starts_with(b"\n") {
                        1
                    } else if self.pending.len() - at < 2 {
                        self.left = Some(0);
                        break;
                    } else {
                        0
                    };
                    at += crlf;
                    self.left = None;
                }
            }
        }
        self.pending.drain(..at);
        out
    }

    pub(crate) fn done(&self) -> bool {
        self.done
    }
}

// Native.http1_head(bytes) -> [status, {name => value}, chunked] of the head `bytes` holds, nil where it is none (`head`):
// each name lowercased, each value its bytes, a repeated field's values an Array, as Rack 3 keeps them — and whether its
// body is chunked (`chunked`).
fn head_for_ruby(ruby: &Ruby, bytes: RString) -> Result<Option<(u16, RHash, bool)>, Error> {
    // SAFETY: read at once, before anything could run Ruby code that moves or frees it.
    let bytes = unsafe { bytes.as_slice() }.to_vec();
    let Some(head) = head(&bytes) else { return Ok(None) };
    let fields = ruby.hash_new();
    for (name, value) in &head.fields {
        let name = ruby.str_new(&String::from_utf8_lossy(name).to_ascii_lowercase());
        let value = ruby.str_from_slice(value);
        match fields.get(name) {
            None => fields.aset(name, value)?,
            Some(had) => {
                let list = match RArray::from_value(had) {
                    Some(list) => list,
                    None => ruby.ary_new_from_values(&[had]),
                };
                list.push(value)?;
                fields.aset(name, list)?;
            }
        }
    }
    Ok(Some((head.status, fields, chunked(&head))))
}

// How a response's body ends (RFC 9112 §6.3): at its head — a HEAD request's response, a 1xx, 204 or 304 (rule 1) —
// at its last chunk, where the final transfer coding is chunked (rule 3), at its Content-Length (rule 5), or at the
// connection's close: a transfer coding not ending in chunked (rule 3), neither field (rule 7). A Content-Length whose
// values are not one and the same number is no length at all (rule 5: an unrecoverable error).
#[derive(Debug, PartialEq)]
enum Framing {
    Chunked,
    Length(usize),
    Close,
    Invalid,
}
fn framing(head: &Head<'_>, head_request: bool) -> Framing {
    if head_request || matches!(head.status, 100..=199 | 204 | 304) {
        return Framing::Length(0);
    }
    fn field<'h>(head: &'h Head<'_>, wanted: &'static [u8]) -> impl Iterator<Item = &'h [u8]> {
        head.fields.iter().filter(move |(name, _)| name.eq_ignore_ascii_case(wanted)).flat_map(|(_, value)| value.split(|&b| b == b',')).map(<[u8]>::trim_ascii)
    }
    if let Some(last) = field(head, b"transfer-encoding").filter(|c| !c.is_empty()).last() {
        return if last.eq_ignore_ascii_case(b"chunked") { Framing::Chunked } else { Framing::Close };
    }
    let mut lengths = field(head, b"content-length");
    let Some(first) = lengths.next() else { return Framing::Close };
    let length = std::str::from_utf8(first).ok().filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())).and_then(|v| v.parse().ok());
    match length {
        Some(length) if lengths.all(|v| v == first) => Framing::Length(length),
        _ => Framing::Invalid,
    }
}

// Where the final response begins in `bytes`: past each interim (1xx) response before it but a 101's, which a client
// reads on to the response after it (RFC 9110 §15.2) — none while one has not ended.
fn final_response(bytes: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        let rest = &bytes[at..];
        match head(rest) {
            Some(h) if (100..200).contains(&h.status) && h.status != 101 => at += head_end(rest)?,
            _ => return Some(at),
        }
    }
}

// The body of a response framed so, `after` its head — none until it is all there: a chunked one's chunks undone up to the
// last chunk, a length's that many bytes, and otherwise what came before the connection `ended`; none ever of an invalid
// length.
fn whole_body(framing: &Framing, after: &[u8], ended: bool) -> Option<Vec<u8>> {
    match framing {
        Framing::Chunked => {
            let mut chunks = Chunks::default();
            let body = chunks.feed(after);
            chunks.done().then_some(body)
        }
        Framing::Length(length) => after.get(..*length).map(<[u8]>::to_vec),
        Framing::Close => ended.then(|| after.to_vec()),
        Framing::Invalid => None,
    }
}

// Native.http1_response(bytes, ended, head_request) -> {'status', 'status_text', 'headers', 'body'} of the whole response
// `bytes` holds — to a HEAD request where `head_request` — as a connection brought them up to its end (`ended`) or until
// it was given up on: nil where they hold no head, or not all of its body (`whole_body`): a response cut short is a
// network error, not a shorter one. Its headers each name lowercased and its value UTF-8 text, a repeated one's values
// combined — Set-Cookie's a line each, as the cookie store reads them, any other's with `, ` (Fetch's "combine") — its
// body's bytes, a chunked one's chunks undone and its Transfer-Encoding gone.
fn response_for_ruby(ruby: &Ruby, bytes: RString, ended: bool, head_request: bool) -> Result<Option<RHash>, Error> {
    // SAFETY: read at once, before anything could run Ruby code that moves or frees it.
    let bytes = unsafe { bytes.as_slice() }.to_vec();
    let Some(at) = final_response(&bytes) else { return Ok(None) };
    let bytes = &bytes[at..];
    let Some(head) = head(bytes) else { return Ok(None) };
    let framing = framing(&head, head_request);
    let Some(body) = head_end(bytes).and_then(|at| whole_body(&framing, &bytes[at..], ended)) else { return Ok(None) };
    let chunked = framing == Framing::Chunked;
    let mut fields: Vec<(String, String)> = Vec::new();
    for (name, value) in &head.fields {
        let name = String::from_utf8_lossy(name).to_ascii_lowercase();
        if chunked && name == "transfer-encoding" {
            continue;
        }
        let value = String::from_utf8_lossy(value).into_owned();
        match fields.iter_mut().find(|(n, _)| *n == name) {
            Some((_, had)) => {
                had.push_str(if name == "set-cookie" { "\n" } else { ", " });
                had.push_str(&value);
            }
            None => fields.push((name, value)),
        }
    }
    let headers = ruby.hash_new();
    for (name, value) in fields {
        headers.aset(name, value)?;
    }
    let out = ruby.hash_new();
    out.aset("status", head.status)?;
    out.aset("status_text", head.reason.map(|r| ruby.str_from_slice(r)))?;
    out.aset("headers", headers)?;
    out.aset("body", ruby.str_from_slice(&body))?;
    Ok(Some(out))
}

// Capybara::Simulated::Native::Http1Chunks: a chunked body's `Chunks`, fed from the thread that reads its connection.
#[magnus::wrap(class = "Capybara::Simulated::Native::Http1Chunks", free_immediately)]
struct Http1Chunks(std::sync::Mutex<Chunks>);

impl Http1Chunks {
    fn new() -> Self {
        Http1Chunks(std::sync::Mutex::new(Chunks::default()))
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Chunks> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    // #feed(bytes) -> the body bytes they complete.
    fn feed(ruby: &Ruby, rb_self: &Self, bytes: RString) -> RString {
        // SAFETY: copied at once, before anything could run Ruby code that moves or frees it.
        let bytes = unsafe { bytes.as_slice() }.to_vec();
        ruby.str_from_slice(&rb_self.lock().feed(&bytes))
    }
    // #done? -> whether the last chunk has come.
    fn done(&self) -> bool {
        self.lock().done()
    }
}

pub(crate) fn define(native: magnus::RModule, ruby: &Ruby) -> Result<(), Error> {
    use magnus::{function, method, Module, Object};
    native.define_module_function("http1_head", function!(head_for_ruby, 1))?;
    native.define_module_function("http1_response", function!(response_for_ruby, 3))?;
    let class = native.define_class("Http1Chunks", ruby.class_object())?;
    class.define_singleton_method("new", function!(Http1Chunks::new, 0))?;
    class.define_method("feed", method!(Http1Chunks::feed, 1))?;
    class.define_method("done?", method!(Http1Chunks::done, 0))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_head_is_its_status_line_and_fields_up_to_the_blank_line() {
        let bytes = b"HTTP/1.1 200 OK\r\nContent-Type:  text/plain \r\nbogus\r\nX-A: 1\r\n\r\nbody";
        let h = head(bytes).unwrap();
        assert_eq!((h.status, h.reason), (200, Some(&b"OK"[..])));
        assert_eq!(h.fields, vec![(&b"Content-Type"[..], &b"text/plain"[..]), (&b"X-A"[..], &b"1"[..])]);
        assert_eq!(head_end(bytes), Some(bytes.len() - 4));
        let bare = head(b"HTTP/1.0 404\nA: b\n\n").unwrap();
        assert_eq!((bare.status, bare.reason, bare.fields.len()), (404, None, 1));
        assert!(head(b"").is_none());
        assert!(head(b"HTTP/1.1 20 OK\r\n\r\n").is_none());
        assert!(head(b"HTTP/1.1 2000\r\n\r\n").is_none());
        assert!(head(b"<html>").is_none());
        assert_eq!(head_end(b"HTTP/1.1 200 OK\r\nA: b\r\n"), None);
    }

    #[test]
    fn a_chunked_body_is_undone_as_its_bytes_come() {
        let mut c = Chunks::default();
        assert_eq!(c.feed(b"5;ext=1\r\nhel"), b"hel");
        assert_eq!(c.feed(b"lo\r"), b"lo");
        assert_eq!(c.feed(b"\n3\r\n, w\r\n"), b", w");
        assert!(!c.done());
        assert_eq!(c.feed(b"0\r\nTrailer: x\r\n\r\n"), b"");
        assert!(c.done());
        assert_eq!(c.feed(b"3\r\nmore\r\n"), b"");
        let mut whole = Chunks::default();
        assert_eq!(whole.feed(b"2\r\n[]\r\na\r\n0123456789\r\n0\r\n\r\n"), b"[]0123456789");
    }

    #[test]
    fn a_body_is_whole_by_its_chunks_its_length_or_the_connection_end() {
        let whole = |bytes: &'static [u8], ended, head_request| whole_body(&framing(&head(bytes).unwrap(), head_request), &bytes[head_end(bytes).unwrap()..], ended);
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabcd", false, false), Some(b"abc".to_vec()));
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nabc", true, false), None);
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n", true, false), None);
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n", false, false), Some(b"abc".to_vec()));
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\n\r\nabc", false, false), None);
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\n\r\nabc", true, false), Some(b"abc".to_vec()));
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nContent-Length: 2, 2\r\n\r\nab", false, false), Some(b"ab".to_vec()));
        // (…an invalid length a network error, however the connection ended)
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nContent-Length: 2, 3\r\n\r\nab", true, false), None);
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nContent-Length: x\r\n\r\nab", true, false), None);
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999999\r\n\r\nab", true, false), None);
        // (…a HEAD request's response, a 1xx, 204 or 304 ends at its head, whatever its Content-Length)
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n", false, true), Some(Vec::new()));
        assert_eq!(whole(b"HTTP/1.1 204 No Content\r\nContent-Length: 10\r\n\r\n", false, false), Some(Vec::new()));
        assert_eq!(whole(b"HTTP/1.1 304 Not Modified\r\nContent-Length: 10\r\n\r\n", false, false), Some(Vec::new()));
        // (…a transfer coding not ending in chunked read to the connection's close, its Content-Length aside)
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked, gzip\r\nContent-Length: 1\r\n\r\nabc", false, false), None);
        assert_eq!(whole(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n1\r\na\r\n0\r\n\r\n", false, false), Some(b"a".to_vec()));
    }

    #[test]
    fn interim_responses_come_before_the_final_one() {
        let bytes = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\nHTTP/1.1 200 OK\r\n\r\nok";
        assert_eq!(head(&bytes[final_response(bytes).unwrap()..]).unwrap().status, 200);
        assert_eq!(final_response(b"HTTP/1.1 100 Continue\r\n"), None);
        assert_eq!(final_response(b"HTTP/1.1 101 Switching Protocols\r\n\r\nrest"), Some(0));
    }

    #[test]
    fn a_transfer_encoding_lists_chunked_or_not() {
        assert!(chunked(&head(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, Chunked\r\n\r\n").unwrap()));
        assert!(!chunked(&head(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n").unwrap()));
    }
}
