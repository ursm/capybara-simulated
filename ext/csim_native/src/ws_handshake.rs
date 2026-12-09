// A WebSocket connection's opening handshake (RFC 6455 §4.1, as Fetch's "obtain a WebSocket connection" makes it): what
// the client's request says beside its fetch's own headers — the upgrade it asks for, under a key of its own — and
// whether the server's response establishes the connection. It does where it is a 101 whose `Upgrade` is `websocket`,
// whose `Connection` has the `upgrade` token and whose `Sec-WebSocket-Accept` is the key's (§4.1, the server's response
// steps 1-4); that names no extension — the client asks for none (step 5) — and no subprotocol but one of those the
// client offered (step 6); and that names one of them where the client offered any: Fetch §4.9, "This is different from
// the check on this header defined by WebSocket Protocol. That only covers a subprotocol not requested by the client.
// This covers a subprotocol requested by the client, but not acknowledged by the server." Anything else fails the
// connection. Where §4.1 names the check its words are followed: its `Upgrade` is one that "contains a value that is
// not an ASCII case-insensitive match for the value 'websocket'" where it lists another protocol beside it or comes
// twice (Chrome fails it; Firefox opens), where `Connection` need only "contain a token" (both open). Where it names
// none, the browsers': a status line of HTTP/1.1 or higher (both open `HTTP/1.2 101`; `HTTP/1.0 101` Chrome opens and
// Firefox fails — §4.1 has the handshake "HTTP/1.1 or higher", and 1.0 has no Upgrade), and an extensions or subprotocol
// field with no value, which is no `1#extension` / `1#token` (§9.1, §4.3) and names nothing the client asked for:
// failed, as Chrome fails it and as both fail the empty subprotocol where the client offered some (Firefox opens the
// other two). Measured 2026-12-09, Chrome 158 and Firefox 162. The socket is the host's (browser.rb `run_websocket_reader`): it reads the response's head from it and
// hands it over.

// §1.3: what a server appends to the key before it hashes it.
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub(crate) struct Handshake {
    key: String,
    offered: Vec<String>,
}

// What an established connection's response gives its client: the subprotocol the server chose (none for none) and the
// cookies it set, a line each.
#[derive(Debug, PartialEq)]
pub(crate) struct Established {
    pub(crate) protocol: Option<String>,
    pub(crate) cookies: Vec<String>,
}

impl Handshake {
    // A handshake of a fresh key (§4.1: "a randomly selected 16-byte value that has been base64-encoded"), offering the
    // subprotocols `offered`.
    pub(crate) fn new(offered: Vec<String>) -> Handshake {
        Handshake { key: crate::data_url::base64_encode(&crate::webcrypto::random_bytes(16)), offered }
    }

    // The header fields the request asks the upgrade with (§4.1, the client's requirements 5-9).
    pub(crate) fn request_fields(&self) -> [(&'static str, &str); 4] {
        [("Upgrade", "websocket"), ("Connection", "Upgrade"), ("Sec-WebSocket-Key", &self.key), ("Sec-WebSocket-Version", "13")]
    }

    // The `Sec-WebSocket-Accept` the server answers the key with (§4.2.2 step 5.4).
    fn accept(&self) -> String {
        crate::data_url::base64_encode(&crate::webcrypto::Hash::Sha1.digest(format!("{}{GUID}", self.key).as_bytes()))
    }

    // What the response whose head is `head` — its status line and header fields, as they came — establishes: none
    // where it fails the connection.
    pub(crate) fn response(&self, head: &[u8]) -> Option<Established> {
        let mut lines = head.split(|&b| b == b'\n').map(|line| line.strip_suffix(b"\r").unwrap_or(line));
        let status = lines.next()?;
        // (…HTTP/1.1 or higher, §4.2.2's status line — "HTTP/1.1 101 Switching Protocols" — whatever its reason)
        if !(status.len() >= 12 && upgradable(&status[..9]) && &status[9..12] == b"101" && status.get(12).is_none_or(|&b| b == b' ')) {
            return None;
        }
        let (mut upgrade, mut connection, mut accept, mut extensions, mut protocol): (Vec<&[u8]>, Vec<&[u8]>, Vec<&[u8]>, Vec<&[u8]>, Vec<&[u8]>) = Default::default();
        let mut cookies = Vec::new();
        for line in lines.take_while(|line| !line.is_empty()) {
            let Some(colon) = line.iter().position(|&b| b == b':') else { continue };
            let (name, value) = (line[..colon].trim_ascii(), line[colon + 1..].trim_ascii());
            for (field, values) in [("upgrade", &mut upgrade), ("connection", &mut connection), ("sec-websocket-accept", &mut accept), ("sec-websocket-extensions", &mut extensions), ("sec-websocket-protocol", &mut protocol)] {
                if name.eq_ignore_ascii_case(field.as_bytes()) {
                    values.push(value);
                }
            }
            if name.eq_ignore_ascii_case(b"set-cookie") && !value.is_empty() {
                cookies.push(String::from_utf8_lossy(value).into_owned());
            }
        }
        // (…a field given on several lines its values in order, each line a list's worth)
        let tokens = |values: &[&[u8]]| -> Vec<Vec<u8>> { values.iter().flat_map(|v| v.split(|&b| b == b',')).map(|t| t.trim_ascii().to_vec()).filter(|t| !t.is_empty()).collect() };
        let established = matches!(upgrade.as_slice(), [one] if one.eq_ignore_ascii_case(b"websocket"))
            && tokens(&connection).iter().any(|t| t.eq_ignore_ascii_case(b"upgrade"))
            && accept.len() == 1
            && accept[0] == self.accept().as_bytes()
            && extensions.is_empty();
        if !established {
            return None;
        }
        let chosen = tokens(&protocol);
        let protocol = match chosen.as_slice() {
            [] if self.offered.is_empty() && protocol.is_empty() => None,
            [one] => Some(self.offered.iter().find(|offered| offered.as_bytes() == one.as_slice())?.clone()),
            _ => return None,
        };
        Some(Established { protocol, cookies })
    }
}

// Whether a status line's first nine bytes — its version and the space after it — are of HTTP/1.1 or a later 1.x.
fn upgradable(version: &[u8]) -> bool {
    version[..7].eq_ignore_ascii_case(b"HTTP/1.") && matches!(version[7], b'1'..=b'9') && version[8] == b' '
}

// Capybara::Simulated::Native::WsHandshake: a connection's `Handshake`, made as its client opens it.
#[magnus::wrap(class = "Capybara::Simulated::Native::WsHandshake", free_immediately)]
struct WsHandshake(Handshake);

impl WsHandshake {
    // .new(offered) — `offered` its request's `Sec-WebSocket-Protocol` (nil for none): the subprotocols it offers.
    fn new(offered: Option<String>) -> Self {
        let offered = offered.unwrap_or_default().split(',').map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect();
        WsHandshake(Handshake::new(offered))
    }
    // #request_fields -> [[name, value], …] (`Handshake::request_fields`).
    fn request_fields(&self) -> Vec<(&'static str, String)> {
        self.0.request_fields().into_iter().map(|(name, value)| (name, value.to_owned())).collect()
    }
    // #response(head) -> `[protocol, cookies]` of the connection the response establishes (`Handshake::response`), nil
    // where it fails it.
    fn response(&self, head: magnus::RString) -> Option<(Option<String>, Vec<String>)> {
        // SAFETY: read at once, before anything could run Ruby code that moves or frees it.
        let established = self.0.response(unsafe { head.as_slice() })?;
        Some((established.protocol, established.cookies))
    }
}

pub(crate) fn define(native: magnus::RModule, ruby: &magnus::Ruby) -> Result<(), magnus::Error> {
    use magnus::{function, method, Module, Object};
    let class = native.define_class("WsHandshake", ruby.class_object())?;
    class.define_singleton_method("new", function!(WsHandshake::new, 1))?;
    class.define_method("request_fields", method!(WsHandshake::request_fields, 0))?;
    class.define_method("response", method!(WsHandshake::response, 1))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handshake(offered: &[&str]) -> Handshake {
        Handshake { key: "dGhlIHNhbXBsZSBub25jZQ==".into(), offered: offered.iter().map(|&p| p.to_owned()).collect() }
    }
    // RFC 6455 §1.3's example: the key above is answered with this.
    const ACCEPT: &str = "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";

    fn head(fields: &str) -> Vec<u8> {
        format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {ACCEPT}\r\n{fields}\r\n").into_bytes()
    }

    #[test]
    fn the_request_asks_the_upgrade_under_its_key() {
        let h = Handshake::new(vec![]);
        assert_eq!(h.request_fields()[2], ("Sec-WebSocket-Key", h.key.as_str()));
        assert_eq!(h.key.len(), 24);
        assert_ne!(h.key, Handshake::new(vec![]).key);
        assert_eq!(handshake(&[]).accept(), ACCEPT);
    }

    #[test]
    fn a_response_that_answers_the_key_establishes_the_connection() {
        let none = Established { protocol: None, cookies: vec![] };
        assert_eq!(handshake(&[]).response(&head("")), Some(none));
        // (…field names and the tokens in any case, a Connection of several tokens, its cookies as they came)
        let mixed = format!("HTTP/1.1 101 OK\r\nUPGRADE: WebSocket\r\nconnection: keep-alive, upgrade\r\nsec-websocket-accept:  {ACCEPT} \r\nSet-Cookie: a=1; Path=/\r\nSet-Cookie: b=2\r\n\r\n");
        assert_eq!(handshake(&[]).response(mixed.as_bytes()), Some(Established { protocol: None, cookies: vec!["a=1; Path=/".into(), "b=2".into()] }));
        assert_eq!(handshake(&["chat", "echo"]).response(&head("Sec-WebSocket-Protocol: echo\r\n")).and_then(|e| e.protocol), Some("echo".into()));
    }

    #[test]
    fn any_other_response_fails_it() {
        let fails = |offered: &[&str], response: &str| handshake(offered).response(response.as_bytes()).is_none();
        let ok = format!("Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {ACCEPT}\r\n\r\n");
        assert!(fails(&[], &format!("HTTP/1.1 200 OK\r\n{ok}")) && fails(&[], &format!("HTTP/1.1 1010 OK\r\n{ok}")) && fails(&[], &format!("HTTP/1.0 101 OK\r\n{ok}")));
        assert!(fails(&[], &format!("HTTP/1.1 101 OK\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {ACCEPT}\r\n\r\n")));
        assert!(fails(&[], &format!("HTTP/1.1 101 OK\r\nUpgrade: websocket\r\nConnection: close\r\nSec-WebSocket-Accept: {ACCEPT}\r\n\r\n")));
        assert!(fails(&[], "HTTP/1.1 101 OK\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: thisisawrongacceptkey\r\n\r\n"));
        assert!(fails(&[], "HTTP/1.1 101 OK\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n"));
        let with = |fields: &str| String::from_utf8(head(fields)).unwrap();
        // (…an extension the client did not ask for; a subprotocol it did not offer — in another case too — or two;
        // none of those it offered)
        assert!(fails(&[], &with("Sec-WebSocket-Extensions: permessage-deflate\r\n")));
        assert!(fails(&[], &with("Sec-WebSocket-Protocol: chat\r\n")) && fails(&["chat"], &with("Sec-WebSocket-Protocol: Chat\r\n")));
        assert!(fails(&["chat", "echo"], &with("Sec-WebSocket-Protocol: chat, echo\r\n")));
        assert!(fails(&["chat"], &with("")) && fails(&["chat"], &with("Sec-WebSocket-Protocol: \r\n")));
        // (…a field with no value: no extension, no subprotocol, and none the client asked for)
        assert!(fails(&[], &with("Sec-WebSocket-Protocol: \r\n")) && fails(&[], &with("Sec-WebSocket-Extensions: \r\n")));
        // (…an `Upgrade` that is not `websocket` alone: a list, the field twice)
        let upgrade = |fields: &str| format!("HTTP/1.1 101 OK\r\n{fields}Connection: Upgrade\r\nSec-WebSocket-Accept: {ACCEPT}\r\n\r\n");
        assert!(fails(&[], &upgrade("Upgrade: websocket, foo\r\n")) && fails(&[], &upgrade("Upgrade: websocket\r\nUpgrade: websocket\r\n")));
        assert!(!fails(&[], &upgrade("Upgrade: WebSocket\r\n")));
        // (…and a status line of a later HTTP/1.x opens; of an earlier one, or of another protocol's, none)
        assert!(!fails(&[], &format!("HTTP/1.2 101 OK\r\n{ok}")) && fails(&[], &format!("HTTP/2.0 101 OK\r\n{ok}")) && fails(&[], &format!("HTTP/1.x 101 OK\r\n{ok}")));
    }
}
