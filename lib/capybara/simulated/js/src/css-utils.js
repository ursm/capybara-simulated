// Small CSS / selector parsing primitives shared between the cascade resolver, @media evaluator,
// and selector tokenizer — and the property NAMES the whole driver agrees on, which are the style engine's
// (css-properties.js): what counts as a property, what an alias names, and which IDL attribute reads which property.

import { PROPERTY_OF } from './css-properties.js';
import { asciiLower, asciiUpper } from './ascii.js';
import { documentBaseURL } from './base-url.js';
import { realmURL } from './document-origin.js';
import { dom } from './engine.js';
import { stringIndexOf } from './intrinsics.js';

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
    out += uppercaseNext ? asciiUpper(c) : c;
    uppercaseNext = false;
  }
  return out;
}
export { CSS_PROPERTY_BY_IDL_ATTRIBUTE } from './css-properties.js';

// The encoding a sheet at `url` decoded in (sheet_fetch.rs): an `@import`'s environment (CSS Cascade 5 §2.2).
export const sheetEncodingOf = (url) => dom.sheetEncodingOf(url);
// …forgotten for a new page, with the `blob:` sheets' texts and the worker answers of its `@import`s and CSS module
// scripts (cascade.js `resetCascadeState`).
export function forgetFetchedSheets() {
  dom.sheetsForget();
}
// The active document's base URL (respecting `<base href>`), for resolving relative CSS URLs authored in a document
// `<style>` / inline style. Falls back to the raw location, then undefined.
export function documentBaseUrl() {
  return (globalThis.document && documentBaseURL(globalThis.document)) || realmURL() || undefined;
}
