import { builtList, newList } from './engine.js';
import { stringAt, stringCharCodeAt, stringFromCharCode, stringSlice } from './intrinsics.js';
// ASCII case and ASCII whitespace, as the DOM, HTML and Selectors specs mean them — never JS `toLowerCase()` or `\s`,
// which also fold / split on Unicode (U+212A KELVIN SIGN lowercases to `k`, U+00A0 is `\s`). Every token list (`class`,
// `rel`, `part`, a `~=` value) splits on ASCII whitespace, and every case-insensitive name or quirks-mode class / id
// compares ASCII case-insensitively; one definition here, so no two surfaces can split or fold the same text apart.

// (…a name with nothing to fold — nearly every one a document holds — is returned as it is; one that has is folded from
// its first letter to fold on)
export function asciiLower(s) {
  for (let i = 0; i < s.length; i++) {
    const c = stringCharCodeAt(s, i);
    if (c >= 65 && c <= 90) return foldFrom(s, i, 65, 32);
  }
  return s;
}
export function asciiUpper(s) {
  for (let i = 0; i < s.length; i++) {
    const c = stringCharCodeAt(s, i);
    if (c >= 97 && c <= 122) return foldFrom(s, i, 97, -32);
  }
  return s;
}
// (…`s` from `at` on, each letter of the 26 from `first` moved by `shift`)
function foldFrom(s, at, first, shift) {
  let out = stringSlice(s, 0, at);
  for (let i = at; i < s.length; i++) {
    const c = stringCharCodeAt(s, i);
    out += c >= first && c < first + 26 ? stringFromCharCode(c + shift) : stringAt(s, i);
  }
  return out;
}

// TAB, LF, FF, CR, SPACE.
const isAsciiWhitespace = (c) => c === 32 || c === 9 || c === 10 || c === 12 || c === 13;
// The tokens of an ordered-set-style list, empties dropped (duplicates kept — a caller that needs a set dedupes).
export function asciiTokens(value) {
  const s = String(value), out = newList();
  let start = -1;
  for (let i = 0; i <= s.length; i++) {
    if (i < s.length && !isAsciiWhitespace(stringCharCodeAt(s, i))) {
      if (start === -1) start = i;
    } else if (start !== -1) {
      out[out.length] = stringSlice(s, start, i);
      start = -1;
    }
  }
  return builtList(out);
}
