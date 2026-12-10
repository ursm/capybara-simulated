// Small CSS / selector parsing primitives shared between the cascade resolver, @media evaluator,
// and selector tokenizer — and the property NAMES the whole driver agrees on, which are the style engine's
// (css-properties.js): what counts as a property, what an alias names, and which IDL attribute reads which property.

import { PROPERTY_OF } from './css-properties.js';
import { asciiLower } from './ascii.js';
import { processDataUrl } from './data-url.js';
import { documentBaseURL } from './base-url.js';
import { blobResponse, resolveBlobBytes } from './blob.js';
import { J_CSS_MODULE, ROUTE_BLOB, ROUTE_DATA, S_NO_BODY, SRC_ASSET, SRC_SCHEME, SRC_SW_SYNC, V_OK } from './constants.js';
import { schemeRoute } from './url-parse.js';
import { docToken } from './handles.js';
import { realmURL } from './document-origin.js';
import { dom, hostObject, realmHooks } from './engine.js';
import { InternalMap, stringIndexOf } from './intrinsics.js';

// A property name as the CSSOM stores it: ASCII-lowercased (custom `--…` properties are
// case-SENSITIVE and pass through), with an alias resolved to the property it names.
// It is the ONE place that resolution happens, so a declaration is under its one name from the moment it is
// parsed and every reader downstream — serialization, the cascade, the resolved value — sees one
// property rather than two spellings of it.
export function cssPropertyName(name) {
  const text = String(name);
  if (stringIndexOf(text, '--') === 0) return text;
  // (…ASCII alone: `font-\u212Aerning`, a Kelvin sign for its K, names no property — the engine's `PropertyId::parse`)
  const lower = asciiLower(text);
  return PROPERTY_OF[lower] || lower;
}

// Whether a name is a CSS property of the IDL surface — the attributes CSSStyleDeclaration carries, and the named
// writes they take. Custom `--` properties are the caller's concern. An ALIAS answers true under its own spelling;
// `cssPropertyName` is what turns it into the property it names.
export function isSupportedCssPropertyName(name) {
  return PROPERTY_OF[name] !== undefined;
}

// CSSOM's "CSS property to IDL attribute": the camel-cased attribute of a property, the one CSSOM names it by first
// (`-` sets uppercase-next). Every attribute CSSOM exposes, and the property each reads, is the generated table's
// (css-properties.js `CSS_PROPERTY_BY_IDL_ATTRIBUTE`).
export function idlAttributeOf(property) {
  let out = '', uppercaseNext = false;
  // (…a property name ASCII, one code unit a character)
  for (let i = 0; i < property.length; i++) {
    const c = property[i];
    if (c === '-') { uppercaseNext = true; continue; }
    out += uppercaseNext ? c.toUpperCase() : c;
    uppercaseNext = false;
  }
  return out;
}
export { CSS_PROPERTY_BY_IDL_ATTRIBUTE } from './css-properties.js';

// A CSS module script's text for `url` (HTML "fetch a single module script", destination `style`, mode `cors` — the
// sheet a declarative shadow root's `shadowrootadoptedstylesheets` adopts): its response's body UTF-8-decoded whatever
// its charset or `@charset` says, where its MIME type is `text/css` exactly, quirks mode or not — a `data:` URL's, a
// `blob:`'s, a controlling service worker's answer (one dispatch per URL for the page, as the module map makes it:
// `moduleSwAnswers`), else the network's — or null where it is none: no sheet.
const moduleSwAnswers = new InternalMap();
export function moduleStyleSheetText(url) {
  // (…its response judged as a CSS module script's: subresource_judge.rs `judge`)
  const judged = (resp, source) => (dom.subresourceJudge(J_CSS_MODULE, null, resp, source) & V_OK) !== 0;
  let bytes = null, text = null;
  const route = schemeRoute(url);
  if (route === ROUTE_DATA) {
    const parsed = processDataUrl(url);
    if (parsed === null || !judged({ contentType: parsed.mimeType }, SRC_SCHEME)) return null;
    bytes = parsed.body;
  } else if (route === ROUTE_BLOB) {
    const resp = blobResponse(url, resolveBlobBytes(url), 'GET', null);
    if (resp === null || !judged(resp, SRC_SCHEME)) return null;
    bytes = resp.body_bytes;
  } else {
    // (…a worker's answer kept, not that none answered: one that controls the document later is asked then)
    let sw = null;
    if (typeof realmHooks.swFetchDest === 'function' && realmHooks.serviceWorkerFor(url)) {
      if (!moduleSwAnswers.has(url)) moduleSwAnswers.set(url, realmHooks.swFetchDest(url, dom.subresourcePlan(J_CSS_MODULE, null, null), true));
      sw = moduleSwAnswers.get(url) ?? null;
    }
    if (sw) {
      if (!judged(sw, SRC_SW_SYNC | (sw.bytes == null ? S_NO_BODY : 0))) return null;
      bytes = sw.bytes;
    } else {
      if (typeof hostObject.externalAsset !== 'function') return null;
      const plan = dom.subresourcePlan(J_CSS_MODULE, null, null);
      let response = null;
      try { response = hostObject.externalAsset({ __proto__: null, url, document: docToken(), realm: realmHooks.realmId(), plan }); } catch (_) { return null; }
      if (!response) return null;
      let meta;
      // (…its bytes, where the host kept them — none where they are the UTF-8 of its text)
      text = response[0];
      meta = response[1];
      bytes = response[2];
      if (!judged(meta && typeof meta === 'object' ? meta : null, SRC_ASSET | (text == null ? S_NO_BODY : 0))) return null;
      bytes = bytes ?? null;
    }
  }
  return bytes === null ? text : dom.decodeBytes(bytes, 'utf-8');
}
// The encoding a sheet at `url` decoded in (sheet_fetch.rs): an `@import`'s environment (CSS Cascade 5 §2.2).
export const sheetEncodingOf = (url) => dom.sheetEncodingOf(url);
// …forgotten for a new page, with the `blob:` sheets' texts and its `@import`s' worker answers (cascade.js
// `resetCascadeState`).
export function forgetFetchedSheets() {
  dom.sheetsForget();
  moduleSwAnswers.clear();
}
// The active document's base URL (respecting `<base href>`), for resolving relative CSS URLs authored in a document
// `<style>` / inline style. Falls back to the raw location, then undefined.
export function documentBaseUrl() {
  return (globalThis.document && documentBaseURL(globalThis.document)) || realmURL() || undefined;
}
