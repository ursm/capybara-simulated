// DOMParser and XMLSerializer (HTML §8.5, DOM Parsing), generated from their IDL. A DOMParser is bound to the document
// that made it — its realm's at construction — whose URL a parsed document takes: `new frames[0].DOMParser()` yields one
// with the frame's URL even when called from this realm. Turndown (the quote-reply controller) checks for
// `new DOMParser()` at load and keeps its fast path with it. XML serialization is the arena's (serialize.rs).
import { newHTMLDocument, newXMLDocument, parseHtmlInto, parseXmlInto, xmlSerialize } from './dom-nodes.js';
import { NODE_ATTRIBUTE } from './constants.js';
import { isXmlMimeType } from './mime.js';
import { defineDOMParser, defineXMLSerializer } from './generated/bindings.js';
import { slotsOf } from './webidl.js';
import { dom } from './engine.js';
import { nidOf, nodeTypeOf } from './node-identity.js';
import { documentURL } from './base-url.js';
import { trustedHTML } from './trusted-types.js';

// A document of `text` — DOMParser's "parseFromString", XMLHttpRequest's document response: XML where `xml` (its
// `isHtmlDocument` then false, which gates case-sensitivity, `createCDATASection`, …), HTML otherwise; its content type
// `contentType` and its URL `url`. Every node's owner document is the parsed one (Turbo Drive's `activateElement` checks
// `element.ownerDocument !== document` before `importNode`, without which a cloned `<turbo-frame>` never upgraded). It
// has no browsing context (`document.location` null), and its readyState is "complete": parsed synchronously and to
// completion. An XML one is an XMLDocument, as Chrome and Firefox make it for both: HTML's parseFromString says "a new
// Document" (whatwg/html#11372), XHR's only "a document".
export function parseDocument(text, xml, contentType, url) {
  const doc = xml ? newXMLDocument() : newHTMLDocument();
  dom.documentToParse(nidOf(doc), contentType, url);
  if (xml) parseXmlInto(doc, text);
  else parseHtmlInto(doc, text);
  return doc;
}

// A parser's slots: its relevant global, whose associated document's URL a parsed document takes — read at the parse, so
// a pushState since is reflected — and the parse of its realm — and the
// Trusted Types its global requires — where the document is made (Web IDL's realm of `this`,
// not of the method: `frame.DOMParser.prototype.parseFromString.call(new DOMParser(), …)` is this realm's document).
const parserOf = (o) => slotsOf(o, 'DOMParser');
export const DOMParser = defineDOMParser({
  construct(slots) {
    slots.global = globalThis;
    slots.parse = parseDocument;
    slots.trusted = trustedHTML;
  },
  // (…an XML-family type parses as XML, its content type the type; text/html on the HTML parser)
  parseFromString(parser, string, type) {
    const s = parserOf(parser);
    return s.parse(s.trusted(null, string, 'DOMParser parseFromString'), isXmlMimeType(type), type, documentURL(s.global.document));
  }
});

export const XMLSerializer = defineXMLSerializer({
  construct() {},
  // (…an Attr's the empty string; any other node's its XML serialization, not required well-formed)
  serializeToString: (serializer, root) => (nodeTypeOf(root) === NODE_ATTRIBUTE ? '' : xmlSerialize(root, false, false))
});
