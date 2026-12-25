# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What a Document a script makes begins as (documents.rs): a constructed one, DOMImplementation's, a parsed one and a
# clone (DOM §4.4 "clone a node", §4.5).
RSpec.describe 'documents a script makes' do
  def read(expression, head: '', headers: {})
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}.merge(headers), ["<!doctype html>#{head}<body><p>text</p></body>"]] })
    session.visit '/dir/page'
    session.evaluate_script("(() => { #{expression} })()")
  end

  DESCRIBED = <<~JS
    const described = (d) => [d.constructor.name, d.URL, d.contentType, d.characterSet, d.compatMode, d.readyState, d.defaultView === null, d.childNodes.length];
  JS

  it 'makes an empty XML document at about:blank of the constructor' do
    expect(read("#{DESCRIBED} return described(new Document())")).to eq(
      ['Document', 'about:blank', 'application/xml', 'UTF-8', 'CSS1Compat', 'complete', true, 0]
    )
  end

  it 'makes createHTMLDocument its skeleton' do
    expect(read(<<~JS)).to eq(['<!DOCTYPE html><html><head><title>a &lt; b</title></head><body></body></html>', '<html><head></head><body></body></html>', true, true, 'text/html'])
      const d = document.implementation.createHTMLDocument('a < b');
      const serialized = new XMLSerializer().serializeToString(d.doctype) + d.documentElement.outerHTML;
      const untitled = document.implementation.createHTMLDocument();
      return [serialized, untitled.documentElement.outerHTML, d.body.ownerDocument === d, d.doctype.ownerDocument === d, d.contentType];
    JS
  end

  # (…an interface of its own, where HTML §3.1.1 has it another name of Document's: Chrome 159 and Firefox 162, which part
  # over an `application/xhtml+xml` navigation's alone — an XMLDocument in Chrome — and there the text stands)
  it 'makes an HTML document an HTMLDocument and an XML one an XMLDocument, but what `new Document()` makes' do
    expect(read(<<~JS)).to eq([false, true, 'Illegal constructor', %w[HTMLDocument HTMLDocument HTMLDocument HTMLDocument HTMLDocument HTMLDocument], %w[XMLDocument XMLDocument XMLDocument XMLDocument], %w[Document Document]])
      const of = (...docs) => docs.map((d) => {
        const name = Object.prototype.toString.call(d).slice(8, -1);
        return d.constructor.name === name ? name : `${name} made by ${d.constructor.name}`;
      });
      const parsed = (type) => new DOMParser().parseFromString('<a/>', type);
      let refused;
      try { new HTMLDocument(); } catch (e) { refused = e.message; }
      return [HTMLDocument === Document, Object.getPrototypeOf(HTMLDocument) === Document, refused.replace(/^.*: /, ''),
        of(document, document.cloneNode(), document.implementation.createHTMLDocument(), parsed('text/html'), Document.parseHTMLUnsafe(''),
          document.createElement('template').content.ownerDocument),
        of(parsed('text/xml'), parsed('application/xhtml+xml'), document.implementation.createDocument(null, 'a'), parsed('text/xml').cloneNode()),
        of(new Document(), new Document().cloneNode())];
    JS
  end

  it "makes the document a navigation loads by its type" do
    shapes = {
      'text/html'             => '<p>x',
      'text/plain'            => 'x',
      'application/xhtml+xml' => '<html xmlns="http://www.w3.org/1999/xhtml"/>',
      'text/xml'              => '<a/>',
      'image/svg+xml'         => '<svg xmlns="http://www.w3.org/2000/svg"/>'
    }.map {|type, body|
      s = simulated_session(->(_env) { [200, {'content-type' => type}, [body]] })
      s.visit '/'
      s.evaluate_script('[document.constructor.name, document instanceof HTMLDocument]')
    }
    expect(shapes).to eq([['HTMLDocument', true]] * 3 + [['XMLDocument', false]] * 2)
  end

  # (…each engine's clone of its own interface; an XMLDocument has no named properties: both)
  it "clones a navigation's document of its interface, and finds nothing by name on an XMLDocument" do
    body = '<html xmlns="http://www.w3.org/1999/xhtml"><form name="ff"/></html>'
    got = %w[application/xhtml+xml text/xml].map {|type|
      s = simulated_session(->(_env) { [200, {'content-type' => type}, [body]] })
      s.visit '/'
      s.evaluate_script("[document.cloneNode().constructor.name, document.cloneNode().contentType, typeof document.ff, 'ff' in document, Object.keys(document).includes('ff')]")
    }
    expect(got).to eq([['HTMLDocument', 'application/xhtml+xml', 'object', true, true], ['XMLDocument', 'text/xml', 'undefined', false, false]])
  end

  it "makes createDocument's content type by its namespace" do
    expect(read(<<~JS)).to eq([%w[application/xhtml+xml a:r true], %w[image/svg+xml null true], %w[application/xml null true]])
      const of = (ns, name) => {
        const d = document.implementation.createDocument(ns, name, null);
        return [d.contentType, d.documentElement ? d.documentElement.nodeName : 'null', String(d instanceof XMLDocument)];
      };
      return [of('http://www.w3.org/1999/xhtml', 'a:r'), of('http://www.w3.org/2000/svg', ''), of(null, '')];
    JS
  end

  it "gives a clone its source's URL, encoding, mode, type and children, each in the clone" do
    expect(read(<<~JS, headers: {'content-type' => 'text/html; charset=windows-1252'})).to eq(['http://www.example.com/dir/page', 'windows-1252', 'text/html', 0, 2, true, true, 'text', 'html', true])
      const shallow = document.cloneNode(), deep = document.cloneNode(true);
      return [shallow.URL, shallow.characterSet, shallow.contentType, shallow.childNodes.length, deep.childNodes.length,
        deep.body.ownerDocument === deep, deep.doctype.ownerDocument === deep, deep.body.textContent, deep.doctype.name,
        document.body.ownerDocument === document];
    JS
  end

  # (…DOM's "base URL override", which Chrome does not have: the shallow clone's is the document's URL there)
  it 'keeps the base URL its source had' do
    expect(read(<<~JS, head: '<base href="http://other.test/b/">')).to eq(%w[http://other.test/b/ http://www.example.com/deep/ http://other.test/b/])
      const shallow = document.cloneNode(), deep = document.cloneNode(true);
      const copy = deep.querySelector('base');
      copy.setAttribute('href', '/deep/');
      const own = deep.baseURI;
      copy.remove();
      return [shallow.baseURI, own, deep.baseURI];
    JS
  end

  it 'keeps the scoped registry of its source, and lets a copied element track the copy' do
    expect(read(<<~JS)).to eq([true, true, nil])
      const registry = new CustomElementRegistry(), source = new Document();
      registry.initialize(source);
      const page = document.cloneNode();
      return [source.cloneNode().customElementRegistry === registry, document.cloneNode(true).body.customElementRegistry === null, page.customElementRegistry];
    JS
  end

  it 'attaches a declarative shadow root written into a clone of a document that allows them, and into no other' do
    expect(read(<<~JS)).to eq([true, false, true])
      const attaches = (d) => {
        d.write('<div><template shadowrootmode=open>shadow</template></div>');
        return d.body.firstChild.shadowRoot !== null;
      };
      return [attaches(document.cloneNode()), attaches(document.implementation.createHTMLDocument('')), attaches(Document.parseHTMLUnsafe('').cloneNode())];
    JS
  end
end
