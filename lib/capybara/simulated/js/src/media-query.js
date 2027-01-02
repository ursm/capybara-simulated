// Media queries for script: a media query list matched on this window's viewport by the style engine's own evaluator
// (style.rs `media_matches`, the one its cascade applies `@media` rules by — so a `matchMedia` branch and the CSS it
// pairs with never disagree), and `window.matchMedia`'s MediaQueryList over it.

import {
  EventTarget, MediaQueryListEvent, addListener, dispatchWithOnHandler, installEventHandlerAttrs, removeListener
} from './events.js';
import { defineMediaQueryList } from './generated/bindings.js';
import { PLATFORM, slotsOf } from './webidl.js';
import { dom, realmHooks } from './engine.js';
import { obtainHost } from './obtain-host.js';

// Whether the media query list `text` matches on the realm's viewport.
export function mediaMatches(text) {
  realmHooks.takeFrameViewport();
  return dom.mediaMatches(String(text));
}

// THE viewport — one value, the engine's (viewport.rs): the driver's for a top-level window (`Browser#set_viewport`,
// Capybara's `resize_to`), a frame's its container's content box. `innerWidth` / `innerHeight` read it, and the `@media`
// cascade, `matchMedia` and the layout engine evaluate against it there. Page script reaches it only through the
// Window's `[Replaceable]` attributes, so an assignment shadows the getter for that page without repointing layout —
// exactly what a real browser does. (The window's OUTER size is the same: we model no window chrome.)
export const viewportWidth = () => viewportAxis(0);
export const viewportHeight = () => viewportAxis(1);
export const currentViewport = () => ({ width: viewportWidth(), height: viewportHeight() });
// …and how many of the display's pixels one of the document's is, a frame's by its container's `zoom`.
export function devicePixelRatio() {
  realmHooks.takeFrameViewport();
  return dom.devicePixelRatio();
}
function viewportAxis(axis) {
  realmHooks.takeFrameViewport();
  return dom.viewport(axis);
}

// `matchMedia(query)`'s MediaQueryList (CSSOM View §4.2), generated from its IDL: its `media` the list serialized, and
// its listeners told when its answer flips — at the rendering update's "evaluate media queries and report changes"
// (`realmHooks.reportMediaChanges`; timers.rs `RENDER_MEDIA`), so responsive
// component libraries see the transition. Its matches state, and which of a realm's lists flipped, are the engine's
// (media_query_lists.rs). No page constructs one.
const mqlOf = (o) => slotsOf(o, 'MediaQueryList');
const MediaQueryList = defineMediaQueryList(EventTarget, {
  init(slots, text) {
    const media = dom.mediaText(text);
    slots.media = media;
    slots.id = dom.mqlNew(slots.owner, media);
  },
  get_matches: (mql) => mediaMatches(mqlOf(mql).media),
  // (…the legacy `addListener` / `removeListener`: a `change` listener added or removed, as `addEventListener` would)
  addListener: (mql, callback) => addListener(mql, 'change', callback, false),
  removeListener: (mql, callback) => removeListener(mql, 'change', callback, false),
  installEventHandlers: installEventHandlerAttrs
});

// (The Window's, window.js, which converted `query`.)
export function matchMedia(query) {
  realmHooks.takeFrameViewport();
  return new MediaQueryList(PLATFORM, query);
}
// (…the images that select among sources by one reacting first: a `change` listener finds them changed, as in Chrome)
realmHooks.reportMediaChanges = function () {
  dom.imagesReact(false, obtainHost());
  const changes = dom.mqlChanges();
  for (let i = 0; i < changes.length; i += 2) {
    const mql = changes[i], matches = changes[i + 1];
    dispatchWithOnHandler(mql, new MediaQueryListEvent('change', { __proto__: null, matches, media: mqlOf(mql).media }));
  }
};
