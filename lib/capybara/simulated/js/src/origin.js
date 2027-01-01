// The Origin interface (HTML §7.1.1.1), generated from its IDL: an origin a script can compare and not take apart. Its
// slot holds the key the engine matches origins by (realm_location.rs `origin_key`): a tuple origin's serialization, an
// opaque one's token — or, of one no realm has, a symbol of its own.
import { defineOrigin } from './generated/bindings.js';
import { PART_ORIGIN } from './generated/engine/url_ops.js';
import { slotsOf } from './webidl.js';
import { dom, isSameOriginDomainWindow, isWindow, rawWindowOf, realmOfGlobal } from './engine.js';
import { localNameOf, nidOf, nodeTypeOf } from './node-identity.js';
import { NODE_ELEMENT, isHtml } from './constants.js';
import { eventState } from './events.js';
import { stringStartsWith } from './intrinsics.js';

const keyOf = (o) => slotsOf(o, 'Origin').key;
const opaqueKey = () => Symbol('opaque');
// (…of an origin's serialization, which an opaque one shares with every other)
const keyOfText = (text) => (text === 'null' ? opaqueKey() : text);
const isOpaque = (key) => typeof key === 'symbol' || stringStartsWith(key, 'opaque:');

// "Extract an origin": the key of the origin the platform object `o` has, null for none.
function extract(o) {
  if (isWindow(o)) {
    const raw = rawWindowOf(o);
    return isSameOriginDomainWindow(raw) ? dom.realmOriginKey(realmOfGlobal(raw)) : null;
  }
  if (o === globalThis) return dom.originKey();
  const origin = slotsOf(o, 'Origin');
  if (origin !== undefined) return origin.key;
  const url = slotsOf(o, 'URL');
  if (url !== undefined) return keyOfText(url.parts[PART_ORIGIN]);
  if (nodeTypeOf(o) === NODE_ELEMENT && (localNameOf(o) === 'a' || isHtml(o, 'area'))) {
    const text = dom.hyperlinkPart(nidOf(o), 'origin');
    return text === '' ? null : keyOfText(text);
  }
  // (…a message the platform sent, whose `origin` is one; a script's own event has a string)
  return eventState(o)?.originKey ?? null;
}

export const Origin = defineOrigin({
  construct(slots) { slots.key = opaqueKey(); },
  from(self, value) {
    let key = null;
    if (typeof value === 'object' && value !== null) key = extract(value);
    else if (typeof value === 'string') {
      const parts = dom.urlParse(value, null, null);
      if (parts !== null) key = keyOfText(parts[PART_ORIGIN]);
    }
    if (key === null) throw new TypeError("Failed to execute 'from' on 'Origin': The value has no origin.");
    const origin = new Origin();
    slotsOf(origin, 'Origin').key = key;
    return origin;
  },
  get_opaque: (o) => isOpaque(keyOf(o)),
  isSameOrigin: (o, other) => keyOf(o) === keyOf(other),
  isSameSite(o, other) {
    const a = keyOf(o), b = keyOf(other);
    return a === b || (!isOpaque(a) && !isOpaque(b) && dom.originsSameSite(a, b));
  }
});
