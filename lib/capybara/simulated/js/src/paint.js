// Painting the laid-out page into a raster — what `save_screenshot` hands back — is the engine's (paint.rs): the DISPLAY
// LIST of what is drawn, where, under which clip and matrix, in which colour and font, in layout's paint order — the same
// boxes and the same style every geometry query and `getComputedStyle` read, so a screenshot can only ever show what the
// driver already believes — drawn on a 2D context's state of its own. The bindings say which frame is painted.
import { stashTransfer } from './bytes.js';
import { recordPaint, laidOutExtent, viewportSize } from './layout.js';
import { bodyOf, documentElementOf } from './document-tree.js';
import { nidOf } from './node-identity.js';
import { dom, hostSteps, listBuild, listMap, NO_ARGUMENTS } from './engine.js';
import { mathCeil, mathMax } from './intrinsics.js';

// The frame a paint of the document is of, after the pass that records what it places: `[root, body, width, height, dx,
// dy]`, its root element and body by their ids (-1 for none) — the viewport, or, `full`, the whole document, which is
// what a full-page screenshot wants. None with no document. (A document CAN have no root element —
// `documentElement.remove()` is legal, and WPT tests it. A browser shows a blank page there, so it paints one.)
function frameOf(full) {
  const doc = globalThis.document;
  if (!doc) return null;
  const root = documentElementOf(doc);
  recordPaint();
  const vp = viewportSize();
  const width  = mathMax(1, mathCeil(vp.width));
  const rootExtent = root ? laidOutExtent(root).height : 0;
  const height = mathMax(1, mathCeil(full ? mathMax(vp.height, rootExtent) : vp.height));
  // The boxes answer in VIEWPORT coordinates — the root's scroll, an inner scroller's, sticky and fixed all applied —
  // which is exactly the frame being painted. A full-page paint undoes only the root's own scroll, so the whole document
  // lands in frame.
  const dx = full ? dom.viewportScroll(0) : 0;
  const dy = full ? dom.viewportScroll(1) : 0;
  const body = bodyOf(doc);
  return [root ? nidOf(root) : -1, body ? nidOf(body) : -1, width, height, dx, dy];
}

// The columns of a painted row (paint.rs `ROW`): `[x, y, baseline, width, justify, owner, placeholder, steps at, steps, rtl]`.
const PAINT_ROW = 10;

// Diagnostic: the text runs a paint would draw, in flow order, with the advance the flow reserved for each. Specs
// assert against it because the pixels alone cannot say WHERE a run was told to go — only that ink landed somewhere.
hostSteps.paintRuns = function () {
  recordPaint();
  const runs = dom.paintRuns(), rows = runs[0], texts = runs[1];
  return listMap(texts, (text, i) => ({ text, x: rows[i * PAINT_ROW], y: rows[i * PAINT_ROW + 1], baseline: rows[i * PAINT_ROW + 2], width: rows[i * PAINT_ROW + 3], rtl: !!rows[i * PAINT_ROW + 9] }));
};

// …and the texts it draws, each with the direction it is drawn in.
hostSteps.paintTexts = function () {
  const f = frameOf(false);
  return listBuild((add) => {
    const texts = f ? dom.paintTexts(f[0], f[1], f[2], f[3], f[4], f[5]) : NO_ARGUMENTS;
    for (let i = 0; i < texts.length; i += 2) add({ text: texts[i], direction: texts[i + 1] ? 'rtl' : 'ltr' });
  });
};

// The host entry point: the page painted and written as a PNG (`__dom.encodeImage`), handed to the host as a REF to the
// bytes stashed on its side — one crossing as a binary string, not a `data:` URL it would have to undo.
hostSteps.screenshot = function (full) {
  const f = frameOf(!!full);
  const pixels = f && dom.paintPage(f[0], f[1], f[2], f[3], f[4], f[5]);
  if (!pixels) return null;
  const file = dom.encodeImage(pixels, f[2], f[3], 'image/png', NaN);
  return file ? { refId: stashTransfer(file[1]), width: f[2], height: f[3] } : null;
};
