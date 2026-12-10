// URLPattern (URL Pattern Standard), generated from its IDL: the engine's (url_pattern.rs) — a URLPattern object IS
// the engine's pattern, made by `__dom.URLPatternBase` with this interface's prototype: its components parsed,
// canonicalized and compiled there, and a URL matched against them there. A service worker's static router takes one
// given as a condition as it is (sw_router.rs).
import { convertURLPatternArguments, installURLPattern } from './generated/bindings.js';
import { makeSlots, reflectConstruct, registerInterface, slotsOf, rootInterface, exposeInterface } from './webidl.js';
import { dom, listEach } from './engine.js';

// (…slots of its own too, empty: what makes it a platform object, which no structured clone takes — Chrome's
// DataCloneError)
registerInterface('URLPattern', (o) => slotsOf(o, 'URLPattern') !== undefined);
// (…a derived constructor, its object the engine's, made after its arguments)
export class URLPattern extends Object {
  constructor() {
    const args = convertURLPatternArguments(arguments), withBase = args[0] === 'input_baseURL_options';
    const options = withBase ? args[3] : args[2];
    const pattern = reflectConstruct(dom.URLPatternBase, [args[1], withBase ? args[2] : undefined, options.ignoreCase], new.target);
    makeSlots(pattern, 'URLPattern');
    return pattern;
  }
}
rootInterface(URLPattern);
// The components, in url_pattern.rs `COMPONENTS`' order.
const COMPONENTS = ['protocol', 'username', 'password', 'hostname', 'port', 'pathname', 'search', 'hash'];
const pattern = {
  test: (p, input, baseURL) => dom.urlPatternMatch(p, input, baseURL, true),
  exec: (p, input, baseURL) => dom.urlPatternMatch(p, input, baseURL, false),
  get_hasRegExpGroups: (p) => dom.urlPatternHasRegExpGroups(p)
};
listEach(COMPONENTS, (name, i) => {
  pattern[`get_${name}`] = (p) => dom.urlPatternComponent(p, i);
});
installURLPattern(URLPattern, pattern);

exposeInterface('URLPattern', URLPattern);
