// URLPattern (URL Pattern Standard), generated from its IDL: the engine's (url_pattern.rs) — a URLPattern object IS
// the engine's pattern, made by `__dom.URLPatternBase` with this interface's prototype: its components parsed,
// canonicalized and compiled there, and a URL matched against them there. A service worker's static router takes one
// given as a condition as it is (sw_router.rs).
import { defineURLPattern } from './generated/bindings.js';
import { makeSlots, reflectConstruct, slotsOf } from './webidl.js';
import { dom, listEach } from './engine.js';

// (…slots of its own too, empty: what makes it a platform object, which no structured clone takes — Chrome's
// DataCloneError)
function patternObject(newTarget, input, baseURL, options) {
  const pattern = reflectConstruct(dom.URLPatternBase, [input, baseURL, options.ignoreCase], newTarget);
  makeSlots(pattern, 'URLPattern');
  return pattern;
}
// The components, in url_pattern.rs `COMPONENTS`' order.
const COMPONENTS = ['protocol', 'username', 'password', 'hostname', 'port', 'pathname', 'search', 'hash'];
const steps = {
  brand: (o) => slotsOf(o, 'URLPattern') !== undefined,
  construct_input_baseURL_options: patternObject,
  construct_input_options: (newTarget, input, options) => patternObject(newTarget, input, undefined, options),
  test: (p, input, baseURL) => dom.urlPatternMatch(p, input, baseURL, true),
  exec: (p, input, baseURL) => dom.urlPatternMatch(p, input, baseURL, false),
  get_hasRegExpGroups: (p) => dom.urlPatternHasRegExpGroups(p)
};
listEach(COMPONENTS, (name, i) => {
  steps[`get_${name}`] = (p) => dom.urlPatternComponent(p, i);
});
export const URLPattern = defineURLPattern(steps);

