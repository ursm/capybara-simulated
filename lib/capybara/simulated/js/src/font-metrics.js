// The faces a family resolves to — a system font, or a document's `@font-face` — and the font FILES they are in, which
// native text metrics read (font.rs: advances, line metrics, x-height). Which face a family takes, and which of its
// sources it is read from, are native's to say (font_resolve.rs: the realm's face list made of its rules and its
// FontFaceSet, CSS Fonts' matching, the faces the walk and the style engine ask for told them as they ask; font_files.rs:
// the sources in order, subresource_obtain.rs: a download's fetch); this side hands native the host steps a source's
// file is fetched or looked up by (subresource-host.js), and takes each face through its FontFaceSet's loading cycle as
// native says what it came to (`settleFontFace`).
// (…a cycle with font-face.js, which imports this module: function declarations, called only once both have run)
import { fontFaceLanded, fontSetFace } from './font-face.js';
import { obtainHost } from './obtain-host.js';
import { dom, hostObject, hostSteps, realmHooks } from './engine.js';

// The realm's document — none of a worker's, whatever a script of it names `document` (a library's shim of one).
const realmDocument = () => (realmHooks.isWorker ? null : globalThis.document);
// A face of the realm's list as the engine says what it came to (font_resolve.rs `settle`, `FACE_*`) — the face of a
// rule, by its identity, or one script added to the realm's FontFaceSet — taken through the set's loading cycle: its
// download begun, or its file in or not (a font that arrives broken fails it, as Chrome's does).
hostSteps.settleFontFace = fontSetFace;
// ── downloaded faces (`@font-face`) ──
// A face's own bytes (a `FontFace` built from a buffer, as a Uint8Array) decoded to a font file by the host: `ok` says
// whether they are a font at all, `path` is null where they decode to nothing.
export function fontFileFromBytes(bytes) {
  try { const r = hostObject.fontFileFromBytes ? hostObject.fontFileFromBytes(bytes) : null; return r ? { ok: !!r.ok, path: r.path || null } : { ok: false, path: null }; }
  catch (_) { return { ok: false, path: null }; }
}
// The FontFaceSet's `load()` / `FontFace.load()` reach the fetch through these (font-face.js, which this module
// imports, cannot import it back at load): a CSS-connected face of the realm's document, by its rule's identity,
// settled by whether its file loaded (font_resolve.rs `fontFaceFile`).
realmHooks.webFontLoadRule = function (doc, key) {
  if (doc === realmDocument()) dom.fontFaceFile(key);
};
// …and what a CSS-connected face, by its rule's identity, came to as text or a script asked for it — its FontFace's
// status (font_resolve.rs `fontFaceStatus`): `unloaded` where nothing asked.
realmHooks.webFontStatus = (doc, key) => (doc === realmDocument() ? dom.fontFaceStatus(key) : 0);
// …and a script's face, by its state: the file its sources, tried in order, give (`__dom.ffFile`) — undefined while its
// download is under way, the FontFace `face` handed back as it lands (`landFont`).
realmHooks.faceFile = (state, face) => dom.ffFile(state, obtainHost(), face);
// A download of a face's source landed, as its task runs (bridge.entry.js `queueFontLand`): the engine's (font_resolve.rs
// `fontFetchLand`), the faces of the realm's list it settles taken through their sets' cycles there, and each FontFace
// whose own `load()` waited for it settled here.
realmHooks.landFont = function (id) {
  const settled = dom.fontFetchLand(id);
  if (settled) for (let k = 0; k + 1 < settled.length; k += 2) fontFaceLanded(settled[k], settled[k + 1]);
};
// The faces of a `unicode-range` split a character measured has asked for since, their loads begun (font_resolve.rs
// `fontFacesWanted`): at each rendering update and as a canvas's text is measured — whether one's file was there at once,
// which the text it covers is measured with from now.
export function askWantedFaces() {
  return dom ? dom.fontFacesWanted() === true : false;
}
