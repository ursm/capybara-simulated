# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# DOMParser and XMLSerializer, generated from their IDL: their arguments required and converted, their brand checked —
# and XMLHttpRequest's document response parsed by the driver's own parser, whatever a page does to DOMParser. The
# figures are headless Chrome's, but for the enum's name: the IDL's DOMParserSupportedType, where Chrome's message keeps
# its old name, SupportedType.
RSpec.describe 'DOMParser bindings' do
  let(:app) {
    lambda do |env|
      if env['PATH_INFO'] == '/moved'
        [302, {'location' => '/sub/doc.xml#loc'}, []]
      elsif env['PATH_INFO'] == '/sub/doc.xml'
        [200, {'content-type' => 'text/xml'}, ['<a><b/></a>']]
      elsif env['REQUEST_METHOD'] == 'POST'
        [200, {'content-type' => 'text/plain'}, [env['rack.input'].read]]
      elsif env['PATH_INFO'] == '/frame'
        [200, {'content-type' => 'text/html'}, ['<!doctype html><body>frame</body>']]
      else
        [200, {'content-type' => 'text/html'}, ['<!doctype html><meta charset="utf-8">']]
      end
    end
  }
  let(:session) {
    s = simulated_session(app)
    s.visit('/')
    s
  }

  it 'is what its IDL says' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const error = (f) => { try { f(); return 'none'; } catch (e) { return e.name + ': ' + e.message; } };
        return [
          error(() => new DOMParser().parseFromString('x')),
          error(() => new DOMParser().parseFromString('x', 'text/plain')),
          error(() => new DOMParser().parseFromString('x', 'TEXT/HTML')),
          error(() => new XMLSerializer().serializeToString({})),
          error(() => DOMParser.prototype.parseFromString.call({}, 'x', 'text/html')),
          new XMLSerializer().serializeToString(new DOMParser().parseFromString('<a><b/></a>', 'application/xml')),
          [DOMParser.length, XMLSerializer.length, DOMParser.prototype.parseFromString.length]
        ];
      })()
    JS
    expect(got).to eq([
      "TypeError: Failed to execute 'parseFromString' on 'DOMParser': 2 arguments required, but only 1 present.",
      "TypeError: Failed to execute 'parseFromString' on 'DOMParser': The provided value 'text/plain' is not a valid enum value of type DOMParserSupportedType.",
      "TypeError: Failed to execute 'parseFromString' on 'DOMParser': The provided value 'TEXT/HTML' is not a valid enum value of type DOMParserSupportedType.",
      "TypeError: Failed to execute 'serializeToString' on 'XMLSerializer': parameter 1 is not of type 'Node'.",
      'TypeError: Illegal invocation',
      '<a><b/></a>',
      [0, 0, 2]
    ])
  end

  # Chrome 159 and Firefox 162 keep each declaration that says what is so, and write no prefix that means another namespace
  # by then, nor one twice (the names of those they make up are Chrome's); DOM Parsing drops the first declaration of each child here, and writes `x:t` and `q:name`.
  it 'keeps a namespace declaration that agrees with its element' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const parse = xml => new DOMParser().parseFromString(xml, 'text/xml').documentElement;
        const write = node => new XMLSerializer().serializeToString(node);
        const rebound = parse('<a xmlns:p="u1" xmlns:q="u1"><b xmlns:q="u2"/></a>');
        rebound.firstChild.setAttributeNS('u1', 'name', 'v');
        const disagreeing = parse('<a xmlns="u"/>');
        const child = disagreeing.appendChild(disagreeing.ownerDocument.createElementNS('u', 'b'));
        child.setAttributeNS('http://www.w3.org/2000/xmlns/', 'xmlns', 'other');
        const taken = parse('<p:a xmlns:p="A"/>');
        const other = taken.appendChild(taken.ownerDocument.createElementNS('B', 'p:b'));
        other.setAttributeNS('http://www.w3.org/2000/xmlns/', 'xmlns:p', 'A');
        const numbered = parse('<a xmlns:ns1="A"/>');
        numbered.setAttributeNS('B', 'x', '1');
        return [
          '<a><b xmlns=""/></a>',
          '<a xmlns="u"><b xmlns="u"><c xmlns="u"/></b></a>',
          '<x:a xmlns:x="u"><x:b xmlns:x="u"/></x:a>',
          '<a xmlns:x="u"><t xmlns="u"/></a>',
          '<a xmlns:x="u"><t/></a>'
        ].map(xml => write(parse(xml))).concat([rebound, disagreeing, taken, numbered].map(write));
      })()
    JS
    expect(got).to eq([
      '<a><b xmlns=""/></a>',
      '<a xmlns="u"><b xmlns="u"><c xmlns="u"/></b></a>',
      '<x:a xmlns:x="u"><x:b xmlns:x="u"/></x:a>',
      '<a xmlns:x="u"><t xmlns="u"/></a>',
      '<a xmlns:x="u"><t/></a>',
      '<a xmlns:p="u1" xmlns:q="u1"><b xmlns:q="u2" p:name="v"/></a>',
      '<a xmlns="u"><b/></a>',
      '<p:a xmlns:p="A"><ns1:b xmlns:ns1="B" xmlns:p="A"/></p:a>',
      '<a xmlns:ns1="A" xmlns:ns2="B" ns2:x="1"/>'
    ])
  end

  # HTML makes the Document it parses XML into a plain one; Chrome 159 and Firefox 162 an XMLDocument, as
  # `createDocument()`'s and an XHR's are (whatwg/html#11372) — one of a parse error, and a clone, too.
  it 'makes an XML document an XMLDocument' do
    got = session.evaluate_script(<<~JS)
      ['text/xml', 'application/xml', 'application/xhtml+xml', 'image/svg+xml', 'text/html'].map((type) => {
        const parse = (markup) => new DOMParser().parseFromString(markup, type);
        return [parse('<a/>'), parse('<a>'), parse('<a/>').cloneNode()].map((doc) => doc instanceof XMLDocument);
      })
    JS
    expect(got).to eq([[true] * 3] * 4 + [[false] * 3])
  end

  # XHR "set a document response": its URL the response's — the request's fragment too, which responseURL drops — its
  # content type the final MIME type (Chrome) — and parsed, as a
  # document body serialized, by the driver's own parser and serializer, whatever a page does to the globals.
  it "makes an XMLHttpRequest's document response and document body its own way" do
    session.execute_script(<<~JS)
      window.DOMParser = window.XMLSerializer = function () { throw new Error('page'); };
      const x = new XMLHttpRequest();
      x.open('GET', '/sub/doc.xml#frag');
      x.onload = () => {
        const doc = x.responseXML;
        const post = new XMLHttpRequest();
        post.open('POST', '/echo');
        post.onload = () => { window.got = [doc.documentElement.localName, doc.URL, doc.documentURI, doc.contentType, post.responseText]; };
        post.send(doc);
      };
      x.send();
    JS
    poll_until { session.evaluate_script('window.got') }
    expect(session.evaluate_script('window.got')).to eq(
      ['a', 'http://www.example.com/sub/doc.xml#frag', 'http://www.example.com/sub/doc.xml#frag', 'text/xml', '<a><b/></a>']
    )
  end

  # Web IDL's realm is `this`'s: another realm's method on this realm's parser makes this realm's document (Chrome).
  it "makes a parsed document in its parser's realm" do
    session.execute_script("const f = document.createElement('iframe'); f.src = '/frame'; document.body.append(f);")
    poll_until { session.evaluate_script("frames[0] && frames[0].document.body && frames[0].document.body.textContent === 'frame'") }
    got = session.evaluate_script(<<~JS)
      (() => {
        const F = frames[0];
        const doc = F.DOMParser.prototype.parseFromString.call(new DOMParser(), '<p>x</p>', 'text/html');
        return [Object.getPrototypeOf(doc) === F.Document.prototype, doc.body.firstChild instanceof Element, doc.URL];
      })()
    JS
    expect(got).to eq([false, true, 'http://www.example.com/'])
  end

  # A redirect's Location fragment is the response URL's, which the document takes — responseURL drops it (Chrome).
  it "gives a redirected document response the Location's fragment, and responseURL none" do
    session.execute_script(<<~JS)
      const x = new XMLHttpRequest();
      x.open('GET', '/moved#req');
      x.onload = () => { window.got = [x.responseURL, x.responseXML.URL]; };
      x.send();
    JS
    poll_until { session.evaluate_script('window.got') }
    expect(session.evaluate_script('window.got')).to eq(%w[http://www.example.com/sub/doc.xml http://www.example.com/sub/doc.xml#loc])
  end

  # The engine's XML parser (xml_parse.rs): a character reference to no character — past U+10FFFF — makes the source
  # not well-formed, as a mismatched tag does: a `<parsererror>` document. Chrome 155: [1, 0, 1].
  it 'takes a reference to no character as not well-formed XML' do
    got = session.evaluate_script(<<~JS)
      ['<a>&#x110000;</a>', '<a>&#x41;</a>', '<a><b></a>']
        .map((s) => new DOMParser().parseFromString(s, 'application/xml').getElementsByTagName('parsererror').length)
    JS
    expect(got).to eq([1, 0, 1])
  end

  # …a character reference however many leading zeros it has; a name of XML's NameStartChar / NameChar beyond ASCII; a
  # fragment's context element's own prefix in scope; and an `xmlns` attribute in no namespace (`setAttribute`) declares
  # nothing — the context's own namespace is the default. Chrome 155: ["A", "élément", "v", "urn:ctx", "urn:x"].
  it 'parses XML names, references and a fragment context as XML says' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const parse = (s) => new DOMParser().parseFromString(s, 'application/xml');
        const long = parse('<a>&#' + '0'.repeat(40) + '65;</a>').documentElement.textContent;
        const named = parse('<élément attré="v"/>').documentElement;
        const d = parse('<r/>');
        const e = d.createElementNS('urn:ctx', 'c:e');
        d.documentElement.append(e);
        e.innerHTML = '<c:b/>';
        const sp = d.createElementNS('urn:x', 'sp');
        sp.setAttribute('xmlns', 'urn:def');
        d.documentElement.append(sp);
        sp.innerHTML = '<b/>';
        return [long, named.localName, named.getAttribute('attré'), e.firstChild.namespaceURI, sp.firstChild.namespaceURI];
      })()
    JS
    expect(got).to eq(['A', 'élément', 'v', 'urn:ctx', 'urn:x'])
  end

  # XML 1.0's well-formedness (and Namespaces' §3, §6.3): nothing but one element and what may stand beside it at the top,
  # characters and names XML has, references to what there is, and none of `<` in a value, `]]>` in text, `--` in a
  # comment. Chrome 159 and Firefox 162 refuse each.
  it 'refuses a source that is not well-formed' do
    doctype = '<!DOCTYPE a [<!ENTITY e "x&f;"><!ENTITY f "&e;"><!ENTITY m "<b/>">]>'
    sources = [
      '', '<?t d?>', '<a/><b/>', 'x<a/>', '<a/>x', '<a/><![CDATA[x]]>', "\u00a0<a/>", '<!doctype a><a/>', '<a/><!DOCTYPE a>',
      ' <?xml version="1.0"?><a/>', '<a><?xml d?></a>', '<a><?XML d?></a>', '<a><?1 d?></a>', '<a><?p:t d?></a>', '<a><?t d</a>',
      '<a><!-- x -- y --></a>', '<a><!-- x ---></a>', '<a><!-- x</a>', '<a><![CDATA[x</a>', '<a>]]></a>',
      '<a>&nbsp;</a>', '<!DOCTYPE html><a>&nbsp;</a>', '<a>x & y</a>', '<a>&amp</a>', '<a>&#X41;</a>', '<a>&#1;</a>', '<a>&#xD800;</a>',
      '<a>&#xFFFE;</a>', "<a>\u0001</a>", "<a>\uFFFF</a>",
      '<a b="x & y"/>', '<a b="&nbsp;"/>', '<a b="<"/>', '<a b=1/>', '<a b/>', '<a b="1"c="2"/>', '<a b="1" b="2"/>', '<a / b="1"/>', "<a\u00a0b=\"1\"/>",
      '<p:a/>', '<a p:b="1"/>', '<a xmlns:p=""/>', '<a xmlns:p="u" xmlns:q="u" p:b="1" q:b="2"/>', '<a xmlns:xml="u"/>',
      "#{doctype}<a>&e;</a>", "#{doctype}<a b=\"&m;\"/>"
    ]
    taken = session.evaluate_script(<<~JS, sources)
      arguments[0].filter((s) => !new DOMParser().parseFromString(s, 'application/xml').querySelector('parsererror'))
    JS
    expect(taken).to eq([])
  end

  # …its references replaced — HTML's named characters where the DOCTYPE is an XHTML one (HTML §14.2), an entity's of its own
  # in an attribute too — its line ends made line feeds, and an attribute's white space spaces. Chrome 159 and Firefox 162
  # agree on each.
  it 'replaces the references and line ends of a well-formed one' do
    xhtml    = '<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Strict//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-strict.dtd">'
    entities = '<!DOCTYPE a [<!ENTITY e "x&f;&#65;"><!ENTITY f "y"><!ENTITY f "z"><!ENTITY l "&#38;#60;">]>'
    sources  = [
      "#{xhtml}<a b=\"&copy;\">&nbsp;&NotEqualTilde;</a>", "#{entities}<a b=\"[&e;]\">&e;&l;</a>",
      "<a b=\"p\tq\nr&#10;\">s\r\nt\ru</a>", "\n<a b=']]>'>\u007F</a>"
    ]
    got = session.evaluate_script(<<~JS, sources)
      arguments[0].map((s) => {
        const a = new DOMParser().parseFromString(s, 'application/xml').documentElement;
        return [a.getAttribute('b'), a.textContent];
      })
    JS
    expect(got).to eq([["\u00a9", "\u00a0\u2242\u0338"], ['[xyA]', 'xyA<'], ["p q r\n", "s\nt\nu"], [']]>', "\u007F"]])
  end

  # (…a byte order mark is the encoding's, none of the document's: XML 1.0 §4.3.3 — one; a fragment's is text)
  it 'leaves out the byte order mark before a document, and the white space around its element alone' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const parse = (s) => new DOMParser().parseFromString(s, 'application/xml').documentElement;
        const a = parse('<!DOCTYPE a [<!ENTITY s " ">]><a>x&s;y</a>'), fragments = [' <b/> ', ' ', '\\uFEFF'];
        return [
          parse('\\uFEFF<a/>').localName, parse('\\uFEFF<?xml version="1.0"?><a/>').localName, a.textContent,
          ...fragments.map((s) => { a.innerHTML = s; return a.childNodes.length; })
        ];
      })()
    JS
    expect(got).to eq(['a', 'a', 'x y', 3, 1, 1])
  end

  # The prolog's productions (XML 1.0 §2.8 – §4.7): the XML declaration, and the document type declaration with every
  # declaration of its internal subset. Chrome 159 and Firefox 162 refuse each.
  it 'refuses a prolog that is not well-formed' do
    declarations = [
      '', 'foo', 'encoding="utf-8"', 'version="1.0" standalone="yes" encoding="utf-8"', 'version="2.0"', 'version="1.0" standalone="maybe"',
      'version="1.0" foo="b"', 'version="1.0"encoding="utf-8"', 'version="1.0" encoding="-x"', %(version="1.0')
    ]
    doctypes = [
      '', 'a foo', '1a', 'a SYSTEM x', 'a SYSTEM"x"', 'a SYSTEM "x" "y"', 'a PUBLIC "{" "y"', 'a PUBLIC "p"', 'a PUBLIC "p""s"', 'a system "s"', 'a [] []', 'a [] x'
    ]
    subset = [
      'foo', '<!FOO a>', '<!-- a -- b -->', '<?xml version="1.0"?>', '<![INCLUDE[ ]]>', '<!ENTITY 1e "a">', '<!ENTITY p:e "a">', '<!ENTITY e"a">', '<!ENTITY e "a & b">',
      '<!ENTITY e "50%">', '<!ENTITY e "&#0;">', '<!ENTITY e "x" y>', '<!ATTLIST a b FOO "1">', '<!ATTLIST a b CDATA "<">', '<!ATTLIST a b CDATA "&e;"><!ENTITY e "v">',
      '<!ELEMENT a>', '<!ELEMENT a foo>', '<!ELEMENT a (b,c|d)>', '<!ELEMENT a (#PCDATA|b)>', '<!ELEMENT a (b,)>', '<!NOTATION n>'
    ]
    sources = declarations.map {|d| "<?xml #{d}?><a/>" } + doctypes.map {|d| "<!DOCTYPE #{d}><a/>" } + subset.map {|d| "<!DOCTYPE a [ #{d} ]><a/>" } + [
      '<?xml?><a/>', '<!DOCTYPE a [ <a/>', '<!DOCTYPE a [ <!-- <!ENTITY e "x"> --> ]><a>&e;</a>', '<!DOCTYPE a [ <!ENTITY e SYSTEM "x"> ]><a b="&e;"/>',
      '<!DOCTYPE a [ <!NOTATION n SYSTEM "x"><!ENTITY u SYSTEM "z" NDATA n> ]><a>&u;</a>', '<?xml version="1.0" standalone="yes"?><!DOCTYPE a SYSTEM "x.dtd"><a>&e;</a>'
    ]
    taken = session.evaluate_script(<<~JS, sources)
      arguments[0].filter((s) => !new DOMParser().parseFromString(s, 'application/xml').querySelector('parsererror'))
    JS
    expect(taken).to eq([])
  end

  # …and what its declarations say of the document (§5.1): its entities, an external one's reference read as nothing, the
  # attributes an element has by default and those whose values are tokens. Chrome 159 and Firefox 162 agree on each but the
  # last three: a parameter entity Chrome does not read; one that is not read, the declarations after which neither leaves
  # out; and an entity there may be a declaration of that was not read, where Firefox refuses it.
  it 'reads its internal subset' do
    sources = {
      '<!DOCTYPE a SYSTEM "x>y[z"><a/>'                                                                                                                       => [[], ''],
      '<!DOCTYPE a [ <!-- don\'t ] > --> <?p ]>?> <!ENTITY e "a>b]c"> ]  ><a>&e;</a>'                                                                         => [[], 'a>b]c'],
      '<!DOCTYPE a [ <!ENTITY e SYSTEM "x"><!ENTITY f "(&e;)"> ]><a>[&e;&f;]</a>'                                                                             => [[], '[()]'],
      '<!DOCTYPE a [ <!ENTITY e "v"><!ATTLIST a b CDATA "[&e;]" c (x|y) "x" d CDATA #FIXED "f" e ID #IMPLIED><!ATTLIST a b CDATA "2" g CDATA "3"> ]><a c="y"/>' => [%w[b=[v] c=y d=f g=3], ''],
      '<!DOCTYPE a [ <!ATTLIST a b NMTOKENS #IMPLIED c CDATA #IMPLIED> ]><a b="  x&#9;  y " c="  x "/>'                                                       => [["b=x#{9.chr} y", 'c=  x '], ''],
      '<!DOCTYPE a [ <!ELEMENT a (#PCDATA|b)*><!ELEMENT b EMPTY><!ELEMENT c ANY><!ELEMENT d (a,(b|c)?,d+)*><!NOTATION m PUBLIC "y"> ]><a>x</a>'               => [[], 'x'],
      '<!DOCTYPE a [ <!ENTITY % p "<!ENTITY e \'v\'>"> %p; ]><a>&e;</a>'                                                                                      => [[], 'v'],
      '<!DOCTYPE a [ <!ENTITY e "x"><!ENTITY % p SYSTEM "u"> %p; <!ENTITY f "y"><!ATTLIST a b CDATA "d"> ]><a>[&e;&f;]</a>'                                   => [[], '[x]'],
      '<!DOCTYPE a SYSTEM "x.dtd"><a b="[&e;]">[&e;]</a>'                                                                                                     => [['b=[]'], '[]']
    }
    got = session.evaluate_script(<<~JS, sources.keys)
      arguments[0].map((s) => {
        const a = new DOMParser().parseFromString(s, 'application/xml').documentElement;
        return [[...a.attributes].map((b) => b.name + '=' + b.value).sort(), a.textContent];
      })
    JS
    expect(sources.keys.zip(got).to_h).to eq(sources)
  end

  it 'declares a namespace by default' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const a = new DOMParser().parseFromString('<!DOCTYPE a [ <!ATTLIST a xmlns CDATA "urn:x" xmlns:p CDATA "urn:p" p:q CDATA "z"> ]><a><b/></a>', 'application/xml').documentElement;
        return [a.firstChild.namespaceURI, a.getAttributeNS('urn:p', 'q')];
      })()
    JS
    expect(got).to eq(%w[urn:x z])
  end
end
