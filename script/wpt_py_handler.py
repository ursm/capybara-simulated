#!/usr/bin/env python3
"""Execute a WPT `.py` request handler under a minimal wptserve-compatible shim.

The in-process Rack test harness (spec/support/wpt_runner.rb) shells out to this
script for any vendored `.py` handler it doesn't special-case. We are NOT wptserve;
this provides just enough of the request/response API the vendored handlers use
(request.GET/POST/headers/body/raw_input/method/url/url_parts/server; response
.status/headers/content/writer) to run the common "echo / set headers / return
(headers, body)" handlers faithfully.

Protocol: one long-lived process serves the runner's requests in turn, over its stdin and
stdout. A request is one JSON line ({"handler", "method", "url", "headers", "doc_root",
"stash_dir", "body_len"}) then its raw body bytes; the answer one JSON metadata line
({"status", "status_text", "headers", "body_len", "cut_short"}) then the raw body bytes. A handler
exception → status 500 with the traceback as the body (the harness logs it). Each request
runs as a fresh process ran it: the handler module loaded anew, and every module of the WPT
tree it imported let go of after it and sys.path as it was, so no handler's module-level state outlives its request
(request.server.stash, which is meant to, is file-backed per test file).

Out of scope (best-effort stubs, won't pass but won't crash): deep server config.
"""
import sys
# Never litter __pycache__ into the vendored WPT tree: bytecode is written only under a cache prefix outside it (the
# runner's PYTHONPYCACHEPREFIX), which caches the standard library's too.
sys.dont_write_bytecode = sys.pycache_prefix is None
import os, json, io, itertools, re, base64, hashlib, importlib.util, pickle, posixpath
import time as _time_mod
import timeit
_real_time = _time_mod.time
from email.utils import formatdate
from urllib.parse import urlsplit, parse_qsl


class FileUpload(bytes):
    """A wptserve multipart FILE field (a part with a `filename`). Subclasses bytes so
    it IS the file content, and carries the attributes upload.py reads: `.filename`
    (str), `.headers["Content-Type"]` (str or None), and `.file` (a readable BytesIO).
    A non-file (string) field is just plain `bytes` — it has no `.filename`, which is
    exactly how upload.py tells the two apart (`hasattr(value, "filename")`)."""
    def __new__(cls, content, filename=None, content_type=None):
        return super().__new__(cls, content)

    def __init__(self, content, filename=None, content_type=None):
        dec = lambda v: v.decode('latin-1') if isinstance(v, (bytes, bytearray)) else v
        self.filename = dec(filename)
        self.headers  = {u"Content-Type": dec(content_type)}
        self.file     = io.BytesIO(content)
        self.value    = content   # the file content bytes (file-submission.py reads .value)


def parse_multipart(ctype, body):
    """Parse a multipart/form-data body into [(name_bytes, value)] pairs, preserving raw
    bytes (a leading CRLF after each boundary and the trailing CRLF before the next are
    stripped without touching the part body). A string field's value is plain bytes; a
    file part (one with a filename) becomes a FileUpload. `ctype` MUST keep its original
    case — the boundary token is case-sensitive."""
    m = re.search(rb'boundary=([^;]+)', ctype)
    if not m:
        return []
    boundary = m.group(1).strip().strip(b'"')
    segments = body.split(b'--' + boundary)
    pairs = []
    for seg in segments[1:-1]:   # drop the preamble and the closing "--\r\n"
        if seg.startswith(b'\r\n'):
            seg = seg[2:]
        if seg.endswith(b'\r\n'):
            seg = seg[:-2]
        raw_headers, sep, content = seg.partition(b'\r\n\r\n')
        if not sep:
            continue
        name = filename = part_ctype = None
        for line in raw_headers.split(b'\r\n'):
            low = line.lower()
            if low.startswith(b'content-disposition:'):
                nm = re.search(rb'name="([^"]*)"', line)
                fn = re.search(rb'filename="([^"]*)"', line)
                if nm:
                    name = nm.group(1)
                if fn:
                    filename = fn.group(1)
            elif low.startswith(b'content-type:'):
                part_ctype = line.split(b':', 1)[1].strip()
        if name is None:
            continue
        pairs.append((name, FileUpload(content, filename, part_ctype) if filename is not None else content))
    return pairs


class MultiDict:
    """wptserve request.GET / POST: bytes keys → list of bytes values."""
    def __init__(self, pairs):
        self._d = {}
        for k, v in pairs:
            self._d.setdefault(k, []).append(v)

    def first(self, key, default=None):
        v = self._d.get(_b(key))
        return v[0] if v else default

    def get(self, key, default=None):
        return self.first(key, default)

    def get_list(self, key):
        return list(self._d.get(_b(key), []))

    def __getitem__(self, key):
        v = self._d.get(_b(key))
        if not v:
            raise KeyError(key)
        return v[0]

    def __contains__(self, key):
        return _b(key) in self._d

    def keys(self):
        return self._d.keys()

    def items(self):
        # wptserve returns (key, [values]) pairs — upload.py reads values[0] and splits
        # fields from files by whether values[0] has a `filename` attribute.
        return [(k, list(v)) for k, v in self._d.items()]


def _b(s):
    if isinstance(s, bytes):
        return s
    if isinstance(s, str):
        return s.encode('utf-8')
    # wptserve coerces a non-str/bytes header value (e.g. an int Access-Control-Max-Age,
    # as header-user-agent.py sets) to its string form before sending.
    return str(s).encode('utf-8')


class Headers:
    """wptserve response.headers: case-insensitive, ordered, set/append/get."""
    def __init__(self):
        self._items = []

    def set(self, name, value):
        n = _b(name)
        self._items = [(k, v) for (k, v) in self._items if k.lower() != n.lower()]
        self._items.append((n, _b(value)))

    def append(self, name, value):
        self._items.append((_b(name), _b(value)))

    def update(self, pairs):
        # wptserve response.headers.update: set each (name, value), replacing any prior
        # value for that name (echo-content.h2.py's handle_headers sets Content-Type this way).
        items = pairs.items() if hasattr(pairs, 'items') else pairs
        for name, value in items:
            self.set(name, value)

    def get(self, name, default=None):
        n = _b(name).lower()
        for k, v in self._items:
            if k.lower() == n:
                return v
        return default

    def __setitem__(self, name, value):
        self.set(name, value)

    def __iter__(self):
        return iter(self._items)


class RequestHeaders(dict):
    # A DICT SUBCLASS whose base storage is {LOWERCASED name: [values]} in first-seen order —
    # exactly wptserve's RequestHeaders (`key = isomorphic_encode(header).lower()`). Its dict fast
    # path (`dict(request.headers)[name][0]`, access-control-allow-lists.py) and its items(), not
    # overridden as wptserve's is not, yield lowercase names (test-request-headers-worker reads
    # ["referer"]) each with its LIST of values (subresource.py reads `val[0]`, record-headers.py
    # json-dumps them). The on-the-wire ordered pairs (original case + duplicates) live in `_raw`
    # for raw_items()/__str__ — that is where echo-headers' verbatim casing comes from.
    def __init__(self, pairs):
        self._raw = [(_b(k), _b(v)) for k, v in pairs]
        for bk, bv in self._raw:
            lk = bk.lower()
            if dict.__contains__(self, lk):
                dict.__getitem__(self, lk).append(bv)
            else:
                dict.__setitem__(self, lk, [bv])

    def _vals(self, name):
        lk = _b(name).lower()
        return dict.__getitem__(self, lk) if dict.__contains__(self, lk) else None

    def get(self, name, default=None):
        v = self._vals(name)
        return default if v is None else (v[0] if len(v) == 1 else b', '.join(v))

    def __getitem__(self, name):
        # A single value (repeated headers comma-joined, RFC 7230 §3.2.2) — NOT the raw list; handlers
        # do `request.headers[b"Range"]` / `[b"origin"]` expecting one value.
        v = self._vals(name)
        if v is None:
            raise KeyError(name)
        return v[0] if len(v) == 1 else b', '.join(v)

    def get_list(self, name, default=None):
        # Every value of a repeated header, one an element (wptserve's; KeyError for none without a default).
        v = self._vals(name)
        if v is not None:
            return v
        if default is not None:
            return default
        raise KeyError(name)

    def __contains__(self, name):
        return dict.__contains__(self, _b(name).lower())

    def __str__(self):
        # wptserve's raw_headers stringifies to the on-the-wire header block; echo-headers.py returns
        # `str(request.raw_headers)` and greps it for `Name: value` lines (author casing + duplicates).
        return ''.join(u'%s: %s\r\n' % kv for kv in self.raw_items())

    def raw_items(self):
        # The on-the-wire header pairs as (str, str), preserving order, case, and duplicates
        # (inspect-headers.py re-encodes them with isomorphic_encode).
        return [(k.decode('latin-1'), v.decode('latin-1')) for k, v in self._raw]


class Auth:
    """wptserve request.auth: the decoded HTTP Basic credentials (bytes), or None
    when the request carries no (parseable) Basic Authorization header."""
    def __init__(self, header):
        self.username = None
        self.password = None
        if header and header[:6].lower() == b'basic ':
            try:
                user, _, pw = base64.b64decode(header[6:]).partition(b':')
                self.username, self.password = user, pw
            except Exception:
                pass


class _NullLock:
    def __enter__(self): return self
    def __exit__(self, *exc): return False


class Stash:
    """wptserve request.server.stash: a per-test key→value store. Each request runs as its
    own process would, so persist across them via files in WPT_STASH_DIR (the runner makes
    one dir per test file and clears it between files). take() is a pop (read+remove),
    put() writes. Values are arbitrary Python objects (preflight.py stashes a dict of
    counters, other handlers a bytes flag), so they are pickled — matching wptserve,
    whose stash holds live objects, not just bytes.

    Scoped by request PATH, like wptserve: take()/put() default `path` to the requesting
    handler's URL path, so two handlers using the same token don't collide (a cors-redirect
    hop stashes {count} under redirect.py while preflight.py, reading the same token under
    ITS path, correctly sees nothing and uses its own default state)."""
    def __init__(self, default_path=None):
        self.dir = os.environ.get('WPT_STASH_DIR')
        self.default_path = default_path or ''

    def _file(self, key, path):
        if not self.dir:
            return None
        scope = path if path is not None else self.default_path
        raw = (str(scope) + '\x00').encode('utf-8')
        raw += key if isinstance(key, bytes) else str(key).encode('utf-8')
        return os.path.join(self.dir, hashlib.sha1(raw).hexdigest())

    def take(self, key, path=None):
        p = self._file(key, path)
        if not p or not os.path.exists(p):
            return None
        try:
            with open(p, 'rb') as f:
                data = f.read()
            os.remove(p)
            return pickle.loads(data)
        except (OSError, EOFError, pickle.UnpicklingError):
            return None

    def put(self, key, value, path=None):
        p = self._file(key, path)
        if not p:
            return
        try:
            with open(p, 'wb') as f:
                pickle.dump(value, f)
        except OSError:
            pass

    @property
    def lock(self):
        return _NullLock()


class Server:
    def __init__(self, config, stash_path=None):
        self.config = config
        self.stash = Stash(stash_path)


# A handler that streams for good — an event stream's `while True: write(…); time.sleep(2)` (eventsource
# message2.py) — never returns here, where its sleeps take no time and its body is buffered whole: it is cut
# off, as a server whose client stopped waiting closes the connection, once it has slept past any test's
# timeout or written more than any test reads. A BaseException, so a handler's own `except Exception`
# cannot swallow it.
class _PastTheHorizon(BaseException):
    pass

HORIZON_SECONDS = 120.0
HORIZON_BYTES = 16 * 1024 * 1024


class Writer:
    """wptserve response.writer: handlers that stream status/headers/body directly. `slept` is how long the handler had
    slept (`now()`) as it first wrote: its response's first byte; `pieces` how far its body went and how long it had
    slept, at each write after a sleep; `interim` when, by the same count, each interim (1xx) response went, and its
    headers."""
    def __init__(self, now=lambda: 0.0):
        self._now = now
        self._handler = _RawHandler(self)
        self.interim = []
        self.slept = None
        self.status = None
        self.headers = []
        self.body = bytearray()
        self.pieces = []

    @property
    def used(self):
        return self.slept is not None

    def _use(self):
        if self.slept is None:
            self.slept = self._now()

    def write_status(self, code):
        self._use()
        self.status = int(code)

    def write_interim(self, headers):
        self.interim.append((self._now(), [(_b(name), _b(value)) for name, value in headers]))

    def write_raw_header_frame(self, headers, end_headers=False, end_stream=False, frame_cls=None):
        # h2: a HEADERS frame, its status the `:status` pseudo-header.
        status = next((int(value) for name, value in headers if _b(name) == b':status'), 200)
        fields = [(name, value) for name, value in headers if not _b(name).startswith(b':')]
        if 100 <= status < 200:
            self.write_interim(fields)
            return
        self.write_status(status)
        for name, value in fields:
            self.write_header(name, value)

    def write_header(self, name, value):
        self._use()
        self.headers.append((_b(name), _b(value)))

    def end_headers(self):
        self._use()

    def write_content(self, data):
        self.write(data)

    def write_data(self, item, last=False):
        # h2 DATA-frame body write (response.writer.write_data) — same buffer as write().
        self.write(item)

    def write(self, data):
        self._use()
        # wptserve encodes text and bytes alone: a handler tells a key the stash doesn't have by this one.
        if data is None:
            raise ValueError(data)
        self.body += _to_bytes(data)
        now = self._now()
        if self.pieces and self.pieces[-1][1] == now:
            self.pieces[-1][0] = len(self.body)
        else:
            self.pieces.append([len(self.body), now])
        if len(self.body) > HORIZON_BYTES:
            raise _PastTheHorizon()


class _RawHandler:
    """The http.server handler behind a response.writer (`writer._handler`), which a handler sends interim responses by:
    a status, its headers and the end of them, as many times over as it likes, the last not 1xx the response's own."""
    def __init__(self, writer):
        self._writer = writer
        self._status = None
        self._headers = []
        self.wfile = writer

    def send_response(self, code, message=None):
        self._status = int(code)

    def send_header(self, name, value):
        self._headers.append((name, value))

    def end_headers(self):
        if 100 <= self._status < 200:
            self._writer.write_interim(self._headers)
        else:
            self._writer.write_status(self._status)
            for name, value in self._headers:
                self._writer.write_header(name, value)
        self._headers = []


class _H2Frame:
    """A single buffered HTTP/2 frame handed to an h2 handler's handle_headers /
    handle_data. `data` is the whole request body (we model the upload as one DATA
    frame — no incremental delivery, mid-stream reset, or trailers)."""
    def __init__(self, data):
        self.data = data
        self.headers = []


class CookieValue:
    """wptserve request.cookies value: `.value` is the cookie's bytes — and, as wptserve's, it compares equal to
    those bytes (eventsource status-reconnect.py: `request.cookies.first(name, b"") == status_code`) and is
    `name=value` in a list written out (reporting report.py: `str(request.cookies.get_list(name))`)."""
    def __init__(self, name, value):
        self.name = name
        self.value = value

    def __repr__(self):
        return (self.name + b'=' + self.value).decode('latin-1')

    def __eq__(self, other):
        if isinstance(other, CookieValue):
            return self.value == other.value
        return self.value == _b(other)

    def __hash__(self):
        return hash(self.value)


class Cookies:
    """wptserve request.cookies: iterates cookie NAMES (bytes); `.get(name).value`
    is the value. Parsed from the request Cookie header."""
    def __init__(self, header):
        self._d = {}
        for part in (header or b'').split(b';'):
            part = part.strip()
            if not part:
                continue
            name, _, value = part.partition(b'=')
            name = name.strip()
            self._d[name] = CookieValue(name, value.strip())

    def __iter__(self):
        return iter(self._d)

    def keys(self):
        return self._d.keys()

    def get(self, name, default=None):
        return self._d.get(_b(name), default)

    def first(self, name, default=None):
        # wptserve's MultiDict.first: the first value for `name` (one per name here — see get_list), else `default`
        # (eventsource reconnect-fail.py / status-reconnect.py).
        return self._d.get(_b(name), default)

    def get_list(self, name):
        # wptserve's MultiDict.get_list: every value for `name` (cookies/resources/
        # helpers.py's readCookies iterates it). Our parse keeps one value per name
        # (last wins, like a browser's Cookie header in practice) — a 0/1-element list.
        v = self._d.get(_b(name))
        return [v] if v is not None else []

    def __getitem__(self, name):
        # wptserve's request.cookies is a dict subscriptable by name —
        # fetch-access-control.py does `request.cookies[b'cookie'].value`, which raised
        # "'Cookies' object is not subscriptable" (→ 500 → client SyntaxError) without this.
        return self._d[_b(name)]

    def __contains__(self, name):
        return _b(name) in self._d


_client_ports = itertools.count(1024)


class Request:
    def __init__(self, method, url, headers, body, doc_root):
        self.method = method
        self.url = url
        self.url_parts = urlsplit(url)
        # wptserve's request_path: the request-target — path plus query string (the
        # fragment never reaches the server), no scheme/host. requri.py echoes it.
        self.request_path = self.url_parts.path + (
            '?' + self.url_parts.query if self.url_parts.query else '')
        self.body = body
        self.raw_input = io.BytesIO(body)
        # (…its bytes, which the runner's JSON carries Latin-1-decoded)
        self.headers = RequestHeaders([(k.encode('latin-1'), v.encode('latin-1')) for k, v in headers])
        self.raw_headers = self.headers   # wptserve's raw (str-pair) view; same backing pairs
        self.cookies = Cookies(self.headers.get(b'cookie'))
        # wptserve's request.GET preserves the RAW percent-decoded bytes of each
        # query field (status.py?content=%FF must yield the byte 0xFF, not a UTF-8
        # re-decode of it). parse_qsl with the default UTF-8 decode would turn a
        # non-UTF-8 escape into U+FFFD; parse byte-isomorphically (latin-1) and encode
        # back to the same bytes.
        # encode back with errors='replace' too: a literal codepoint > U+00FF left in
        # the query (un-percent-encoded non-Latin1) isn't latin-1-representable and would
        # otherwise raise — a malformed-input request should degrade, not crash the handler.
        self.GET = MultiDict([
            (k.encode('latin-1', 'replace'), v.encode('latin-1', 'replace'))
            for k, v in parse_qsl(self.url_parts.query, keep_blank_values=True,
                                  encoding='latin-1', errors='replace')])
        ctype_raw = self.headers.get(b'content-type') or b''   # keep case for the boundary
        ctype = ctype_raw.lower()
        post_pairs = []
        if b'application/x-www-form-urlencoded' in ctype:
            try:
                text = body.decode('utf-8', 'replace')
                post_pairs = [(_b(k), _b(v)) for k, v in parse_qsl(text, keep_blank_values=True)]
            except Exception:
                pass
        elif b'multipart/form-data' in ctype:
            try:
                post_pairs = parse_multipart(ctype_raw, body)
            except Exception:
                pass
        self.POST = MultiDict(post_pairs)
        self.doc_root = doc_root
        self.server = Server({
            'doc_root': doc_root,
            'browser_host': self.url_parts.hostname or 'web-platform.test',
            'ports': {'http': [self.url_parts.port or 80], 'https': [443]},
        }, stash_path=posixpath.normpath(self.url_parts.path or '/'))
        self.auth = Auth(self.headers.get(b'authorization'))
        # (…a connection of its own, as the driver keeps none open)
        self.client_address = ('127.0.0.1', next(_client_ports))


class Response:
    def __init__(self, now=lambda: 0.0):
        self.status = 200
        self.headers = Headers()
        # Default to a str so a handler that BUILDS content incrementally
        # (`response.content += isomorphic_decode(...)`, a str) works; a handler that
        # sets bytes (`response.content = b"..."`) just overwrites it. _to_bytes coerces
        # either form at the end.
        self.content = ''
        self.add_required_headers = True
        self.writer = Writer(now)

    @property
    def status_code(self):
        return self.status if isinstance(self.status, int) else self.status[0]

    @status_code.setter
    def status_code(self, v):
        self.status = v

    def set_error(self, code, message=''):
        # wptserve response.set_error: put the response into an error state. The handler
        # then returns its (error) body, which main() uses; we just carry the status.
        self.status  = int(code)
        self.content = message.encode('utf-8') if isinstance(message, str) else (message or b'')

    def write_status_headers(self):
        # wptserve: flush the status line + the headers set so far, then let the
        # handler stream the (possibly chunked) body via response.writer.write.
        self.writer.write_status(self.status_code)
        self.writer.headers = [(_b(k), _b(v)) for k, v in self.headers]

    def set_cookie(self, name, value, expires=None, secure=False, path=b'/',
                   domain=None, max_age=None, httponly=False, **kw):
        # Append a Set-Cookie header (the driver's cookie store applies Secure /
        # Expires when deciding what to send on later requests). `expires` may be a
        # datetime.timedelta (relative) — a negative one (get-set-cookie.py?clear=1)
        # yields a past date, i.e. a deletion.
        parts = [_b(name) + b'=' + _b(value)]
        if path:                 parts.append(b'Path=' + _b(path))
        if domain:               parts.append(b'Domain=' + _b(domain))
        if max_age is not None:  parts.append(b'Max-Age=' + _b(str(max_age)))
        if expires is not None:
            import datetime as _dt
            if isinstance(expires, _dt.timedelta):
                exp = _dt.datetime.now(_dt.timezone.utc) + expires
            else:
                exp = expires
                if exp.tzinfo is None:   # a naive datetime is UTC, not the host's local zone
                    exp = exp.replace(tzinfo=_dt.timezone.utc)
            parts.append(b'Expires=' + _b(formatdate(exp.timestamp(), usegmt=True)))
        if secure:               parts.append(b'Secure')
        if httponly:             parts.append(b'HttpOnly')
        self.headers.append(b'Set-Cookie', b'; '.join(parts))

    def delete_cookie(self, name, path=b'/', domain=None):
        # wptserve's: the cookie set again empty, expired a day ago (eventsource status-reconnect.py / reconnect-fail.py).
        import datetime as _dt
        self.set_cookie(name, b'', path=path, domain=domain, max_age=0, expires=_dt.timedelta(days=-1))


def _to_bytes(v):
    if v is None:
        return b''
    if isinstance(v, bytes):
        return v
    if isinstance(v, str):
        return v.encode('utf-8')
    if isinstance(v, (list, tuple)):
        return b''.join(_to_bytes(x) for x in v)
    return str(v).encode('utf-8')


def _status_code(status):
    if isinstance(status, int):
        return status
    if isinstance(status, (list, tuple)) and status:
        return int(status[0])
    return 200


def _status_reason(status):
    # A handler may return status as `(code, b"reason phrase")` (wptserve) — surface
    # the reason so the client can expose it as XHR statusText.
    if isinstance(status, (list, tuple)) and len(status) >= 2:
        s = status[1]
        return s.decode('latin-1') if isinstance(s, (bytes, bytearray)) else str(s)
    return None


def _parse_raw_http(raw):
    """Parse a complete raw HTTP response (status line + headers + blank line + body)
    a handler streamed via response.writer.write. Bare-LF separators occur in the
    corpus, so accept either. Returns (code, reason, [(name,value)bytes], body), the code -1 for a status line that is
    none, which the driver takes for a network error as `serve_asis`'s is."""
    idx, sep = raw.find(b'\r\n\r\n'), 4
    if idx == -1:
        idx, sep = raw.find(b'\n\n'), 2
    head = raw[:idx] if idx != -1 else raw
    body = raw[idx + sep:] if idx != -1 else b''
    lines = head.replace(b'\r\n', b'\n').split(b'\n')
    m = re.fullmatch(rb'HTTP/\d\.\d[ \t]+(\d{1,3})(?:[ \t]+(.*))?', lines[0])
    code = int(m.group(1)) if m else -1
    # For a raw response the status line IS the wire, so statusText is exactly its reason
    # phrase — EMPTY when the phrase is empty ("HTTP/1.1 200 ") or entirely absent
    # ("HTTP/1.1 200"), NEVER synthesized to the standard reason (h1-parsing/status-code
    # expects "").
    reason = (m.group(2) or b'').decode('latin-1') if m else None
    hdrs = []
    for line in lines[1:]:
        if b':' in line:
            name, _, value = line.partition(b':')
            hdrs.append((name.strip(), value.strip()))
    return code, reason, hdrs, body


def _dechunk(body):
    """Decode an HTTP chunked-transfer body: `<hex-size>[;ext]\\r\\n<data>\\r\\n` repeated,
    ending at a `0\\r\\n` last-chunk (any trailers after it are discarded). Returns (its data, whether
    it was whole: one with a malformed size line or no last chunk ends in a network error)."""
    out = bytearray()
    i = 0
    while i < len(body):
        eol = body.find(b'\r\n', i)
        if eol == -1:
            break
        size_field = body[i:eol].split(b';', 1)[0].strip()   # drop any chunk-extension
        try:
            size = int(size_field, 16)
        except ValueError:
            break
        i = eol + 2
        if size == 0:
            return bytes(out), True
        out += body[i:i + size]
        i += size
        if body[i:i + 2] == b'\r\n':   # CRLF terminating the chunk data
            i += 2
    return bytes(out), False


class HTTPException(Exception):
    """wptserve's: what a handler raises to answer with an error status."""
    def __init__(self, code, message=''):
        super().__init__(message)
        self.code = code
        self.message = message


def register_wptserve_stub():
    """Vendored handlers commonly do `from wptserve.utils import isomorphic_decode
    / isomorphic_encode` or `from wptserve.handlers import json_handler`. We aren't
    wptserve; register minimal `wptserve.utils` / `wptserve.handlers` so those imports
    resolve (latin-1 byte<->codepoint round-trips + the JSON-response decorator)."""
    import types
    # Some handlers (xhr/resources/*/auth.py) do `from tools.wpt.utils import load_source` to load a
    # shared sibling handler (authentication.py) by path. Provide a minimal tools.wpt.utils.load_source
    # (the real one just execs a source file as a module).
    if 'tools.wpt.utils' not in sys.modules:
        def load_source(name, path):
            spec = importlib.util.spec_from_file_location(name or '_wpt_loaded_source', path)
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            return module
        tools_utils = types.ModuleType('tools.wpt.utils')
        tools_utils.load_source = load_source
        tools_wpt = types.ModuleType('tools.wpt')
        tools_wpt.utils = tools_utils
        tools_pkg = types.ModuleType('tools')
        tools_pkg.wpt = tools_wpt
        sys.modules['tools'] = tools_pkg
        sys.modules['tools.wpt'] = tools_wpt
        sys.modules['tools.wpt.utils'] = tools_utils
    if 'wptserve.utils' in sys.modules:
        return
    utils = types.ModuleType('wptserve.utils')
    utils.isomorphic_decode = lambda s: s.decode('latin-1') if isinstance(s, (bytes, bytearray)) else s
    utils.isomorphic_encode = lambda s: s.encode('latin-1') if isinstance(s, str) else s
    # wptserve's @json_handler: run the handler, JSON-serialize its return value, and answer
    # as application/json (stash-take.py and many others use it).
    handlers = types.ModuleType('wptserve.handlers')
    def json_handler(func):
        def handler(request, response):
            rv = func(request, response)
            response.headers.set(b'Content-Type', b'application/json')
            return json.dumps(rv)
        return handler
    handlers.json_handler = json_handler
    handlers.HTTPException = HTTPException
    # wptserve's `pipes.sub(request, response)`: the response's content with its `{{GET[name]}}` / `{{headers[name]}}`
    # tokens replaced by the request's (eventsource cors.py's cache-control run) — the tokens the runner's static
    # `pipe=sub` also resolves; any other left as it is, so it shows up in the assertion that reads it.
    pipes = types.ModuleType('wptserve.pipes')
    def sub(request, response):
        def token(m):
            kind, name = m.group(1), m.group(2).encode('latin-1')
            value = request.GET.first(name, b'') if kind == 'GET' else request.headers.get(name, b'')
            return _b(value).decode('latin-1')
        text = _to_bytes(response.content).decode('latin-1')
        response.content = re.sub(r'\{\{(GET|headers)\[([^\]]+)\]\}\}', token, text).encode('latin-1')
        return response
    pipes.sub = sub
    pkg = types.ModuleType('wptserve')
    pkg.utils = utils
    pkg.handlers = handlers
    pkg.pipes = pipes
    sys.modules['wptserve'] = pkg
    sys.modules['wptserve.utils'] = utils
    sys.modules['wptserve.handlers'] = handlers
    sys.modules['wptserve.pipes'] = pipes


def handle(handler_path, method, url, headers, doc_root, body):
    """One request: its (meta, body bytes)."""
    request = Request(method, url, headers, body, doc_root)
    _accum_sleep = [0.0]
    response = Response(lambda: _accum_sleep[0])

    register_wptserve_stub()
    # A handler that `time.sleep`s to delay/trickle its response (delay.py, trickle.py) would block
    # the runner for REAL wall-time AND never advance the driver's VIRTUAL clock — so an async XHR's
    # timeout (also virtual) could never fire. Intercept sleep: accumulate the requested seconds and
    # answer them as the meta's `slept`, which the runner hands the driver as the server's sleep
    # (wpt_runner.rb `run_py_handler`, SleepHook.slept) — an async XHR's response then comes in that
    # many VIRTUAL ms later, so a shorter x.timeout wins the race (xhr timeout cluster). The handler
    # returns immediately.
    def _virtual_sleep(s=0):
        _accum_sleep[0] += float(s) if s else 0.0
        if _accum_sleep[0] > HORIZON_SECONDS:
            raise _PastTheHorizon()
    _time_mod.sleep = _virtual_sleep
    # (…and the clock it reads as far on, by its sleeps alone, none of the real time a busy machine takes it: a handler
    # that sleeps until some time has gone by — reporting report.py, resource-timing sleep.py)
    _started = _real_time()
    _time_mod.time = lambda: _started + _accum_sleep[0]
    timeit.default_timer = _time_mod.time
    # wptserve runs handlers with the WPT root on sys.path, so a handler can do the
    # package-style `from cookies.resources.helpers import …` (namespace packages —
    # no __init__.py needed). Mirror that here or any such import 500s the handler.
    if doc_root and doc_root not in sys.path:
        sys.path.insert(0, doc_root)
    spec = importlib.util.spec_from_file_location('wpt_handler', handler_path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    # (…an h2 handler's of its headers first, where it has one, as wptserve's FunctionHandler runs the two)
    if callable(getattr(module, 'main', None)):
        if hasattr(module, 'handle_headers'):
            module.handle_headers(_H2Frame(request.body), request, response)
        try:
            result = module.main(request, response)
        except _PastTheHorizon:
            # (…what it wrote by then its response, the connection closed after it)
            result = None
        except HTTPException as e:
            response.set_error(e.code, e.message)
            result = None
    elif hasattr(module, 'handle_data') or hasattr(module, 'handle_headers'):
        # HTTP/2 frame handler (e.g. echo-content.h2.py): emulate a single-frame buffered
        # request — deliver the headers, then the whole body as one DATA frame. True
        # incremental h2 framing (mid-stream abort / 401 / trailers) is not modeled.
        frame = _H2Frame(request.body)
        if hasattr(module, 'handle_headers'):
            module.handle_headers(frame, request, response)
        if hasattr(module, 'handle_data'):
            module.handle_data(frame, request, response)
        result = None
    else:
        raise AttributeError(
            "handler module defines neither main(request, response) nor an h2 "
            "handle_headers/handle_data pair")

    # Resolve the final (status, headers, body) from however the handler answered.
    status_reason = None   # a custom HTTP reason phrase, when the handler set status = (code, "text")
    if response.writer.used:
        raw = bytes(response.writer.body)
        if (response.writer.status is None and not response.writer.headers
                and (raw[:5] == b'HTTP/' or not raw)):
            # A handler that wrote a COMPLETE raw HTTP response via writer.write
            # (echo-method.py) — status line + headers + blank line + body, bypassing
            # wptserve's framing. Parse it the way serve_asis parses a `.asis` file. One that wrote
            # nothing at all closed the connection with no response, a network error as well
            # (serve-custom-response.py's `network-error`).
            status, status_reason, hdrs, out_body = _parse_raw_http(raw)
        else:
            status = response.writer.status if response.writer.status is not None else _status_code(response.status)
            hdrs = response.writer.headers
            out_body = raw
    elif isinstance(result, tuple):
        if len(result) == 3:
            raw_status, ret_hdrs, content = result
        else:
            ret_hdrs, content = result
            raw_status = response.status
        status = _status_code(raw_status)
        status_reason = _status_reason(raw_status)
        # A handler may BOTH set response.headers AND return a (headers, content) tuple — e.g.
        # auth2/corsenabled.py sets the CORS headers, then returns its delegated authentication.py's
        # (headers, body). wptserve keeps the pre-set headers and adds the returned ones (returned
        # override same-name), so the delegated inner headers don't drop the outer's ACAO. Merge both.
        ret_pairs  = [(_b(k), _b(v)) for k, v in ret_hdrs]
        ret_names  = {k.lower() for k, _ in ret_pairs}
        hdrs = [(_b(k), _b(v)) for k, v in response.headers if _b(k).lower() not in ret_names] + ret_pairs
        out_body = _to_bytes(content)
    else:
        status = _status_code(response.status)
        status_reason = _status_reason(response.status)
        hdrs = [(_b(k), _b(v)) for k, v in response.headers]
        out_body = _to_bytes(response.content if response.content else result)

    # A handler that STREAMED a `Transfer-Encoding: chunked` body via the writer
    # (chunked.py) wrote the chunk framing + any trailers by hand. A real client
    # dechunks transparently: the XHR sees the decoded body, the hop-by-hop
    # Transfer-Encoding header is stripped, and trailers are dropped (only the
    # `Trailer` header that announced them survives — getresponseheader-chunked-trailer).
    # Gated on writer.used: only a hand-framed writer body carries the chunk framing;
    # a tuple/content handler that merely sets the header returns an already-decoded
    # body that must not be re-decoded. (A malformed or truncated stream — bad-chunk
    # -encoding.py — is its data as far as it goes, `cut_short`.)
    whole = True
    if response.writer.used and any(k.lower() == b'transfer-encoding' and b'chunked' in v.lower() for k, v in hdrs):
        out_body, whole = _dechunk(out_body)
        hdrs = [(k, v) for k, v in hdrs if k.lower() != b'transfer-encoding']

    # wptserve injects Server + Date on every non-writer response (its
    # `add_required_headers` default) — the getResponseHeader server-and-date test
    # asserts both are present even though the handler set neither.
    if response.add_required_headers and not response.writer.used:
        have = {k.lower() for k, _ in hdrs}
        if b'date' not in have:
            hdrs.append((b'Date', _b(formatdate(usegmt=True))))
        if b'server' not in have:
            hdrs.append((b'Server', b'capybara-simulated-wpt-shim'))
        # A real server frames the response with Content-Length when the handler didn't
        # (cors-safelisted-response-headers asserts getResponseHeader('content-length')).
        if b'content-length' not in have:
            hdrs.append((b'Content-Length', str(len(out_body)).encode('latin-1')))

    responded = _accum_sleep[0] if response.writer.slept is None else response.writer.slept
    meta = {
        'status': status,
        'status_text': status_reason,
        'headers': [[k.decode('latin-1'), v.decode('latin-1')] for k, v in hdrs],
        'body_len': len(out_body),
        'cut_short': not whole,
        # (…before its first byte, and after it)
        'slept': [responded, _accum_sleep[0] - responded],
        # (…when each interim response went, ahead of it)
        'interim': [[at, [[k.decode('latin-1'), v.decode('latin-1')] for k, v in fields]] for at, fields in response.writer.interim],
        # (…and what of a body it wrote as it is sent came when, after that first byte)
        'pieces': [[end, at - responded] for end, at in response.writer.pieces] if out_body == response.writer.body else [],
    }
    return meta, out_body


def _of_tree(module, root):
    """Whether a module was loaded from the WPT tree (a handler's helper, or a namespace package of it)."""
    paths = [getattr(module, '__file__', None) or ''] + list(getattr(module, '__path__', None) or [])
    return any(p and (os.path.abspath(p) == root or os.path.abspath(p).startswith(root + os.sep)) for p in paths)


def serve():
    inp, out = sys.stdin.buffer, sys.stdout.buffer
    while True:
        line = inp.readline()
        if not line:
            return
        req = json.loads(line)
        body = inp.read(req['body_len']) if req['body_len'] else b''
        doc_root = req.get('doc_root', '')
        os.environ['WPT_STASH_DIR'] = req.get('stash_dir', '')
        before, path = set(sys.modules), list(sys.path)
        # (…stdout the protocol's: what a handler prints goes to stderr)
        sys.stdout = sys.stderr
        try:
            meta, out_body = handle(req['handler'], req.get('method', 'GET'), req.get('url', 'http://web-platform.test/'),
                                    req.get('headers', []), doc_root, body)
        except Exception:
            import traceback
            out_body = traceback.format_exc().encode('utf-8')
            meta = {'status': 500, 'headers': [['content-type', 'text/plain']], 'body_len': len(out_body)}
        finally:
            sys.stdout = sys.__stdout__
            sys.path[:] = path
            root = os.path.abspath(doc_root) if doc_root else None
            for name in set(sys.modules) - before:
                if name == 'wpt_handler' or (root and _of_tree(sys.modules[name], root)):
                    del sys.modules[name]
        out.write(json.dumps(meta).encode('utf-8') + b'\n')
        out.write(out_body)
        out.flush()


if __name__ == '__main__':
    serve()
