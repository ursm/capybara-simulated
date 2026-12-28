// `realmHooks.parseUrl(input, base, encoding)` — the URL parse primitive every URL consumer (the `URL` class,
// `globalThis.location`, the ESM loader, anchor `href` resolution) calls: the URL Standard's parser, native
// (url_ops.rs). Returns the URL's components — the `URL` interface's attributes — or `{ error: true }` when parsing fails (e.g. a special-scheme URL with no host, which a real
// browser rejects with a TypeError). `encoding` (optional) is the document's character encoding: HTML's "encoding-parse
// a URL" percent-encodes a special URL's query in it (an anchor's href, a form's action); the fragment is UTF-8
// regardless.
//
// Imported FIRST in bridge.entry.js so it's defined before location.js's module-load code runs — which, at snapshot
// build time, finds no `__dom` yet and so no parser: it takes its literal default.
import { SANDBOXED_SCRIPTS, realmURL, sandboxed } from './document-origin.js';
import { dom, hooksOf, hostNamespace, hostObject, hostSteps, realmGlobalOf, realmHooks } from './engine.js';

// A URL's components from `__dom.urlParse` / `urlSet`'s parts (url_ops.rs `parts`, in that order).
export function urlComponents(parts) {
  return {
    href:     parts[0],
    protocol: parts[1],
    username: parts[2],
    password: parts[3],
    host:     parts[4],
    hostname: parts[5],
    port:     parts[6],
    pathname: parts[7],
    search:   parts[8],
    hash:     parts[9],
    origin:   parts[10]
  };
}

// …for `input` against `base` (none: `input` an absolute URL), a special URL's query in `encoding` (none: UTF-8) — or
// null where it is no URL: what every internal reader parses by, never the `URL` class a page can replace (nor an
// object made per parse).
export function parseURL(input, base = null, encoding = null) {
  if (!dom) return null;
  const parts = dom.urlParse(String(input), base == null ? null : String(base), encoding ? String(encoding) : null);
  return parts === null ? null : urlComponents(parts);
}
realmHooks.parseUrl = (input, base, encoding) => parseURL(input, base, encoding) ?? { error: true };
// …and whether scheme fetch answers the URL `url` (absolute) itself — ROUTE_DATA or ROUTE_BLOB (constants.js) — or the
// network does, the engine's (fetch_rules.rs `fetch_route`): every place asking "is it a data: / blob: URL" asks this.
export const schemeRoute = (url) => dom.fetchRoute(String(url), 0, '');

// A `javascript:` URL's navigation of this realm's navigable (javascript_urls.rs), begun: its script run as a task — a
// top-level document's ahead of its load, queued before that is, which a string result then replaces (Chrome and Firefox
// fire no `load` for a document that set `location` to one as it parsed) — a top-level Script, its completion value the
// host's to hand back where it is a primitive (`runJavascriptURL`), a throw reported as this document's; and the document
// its string result makes a frame's, made by the realm its container is in.
hostSteps.queueJavascriptURL = (url, navigation, framed) => {
  // (…a frame's holding its own document's load, and its container's document's, till it has run and the document it makes is
  // navigated to: Chrome, Firefox)
  const task = () => {
    const source = dom.javascriptURLSource(url, navigation);
    const markup = source === undefined ? null : evaluateJavascriptSource(source, navigation);
    const replaced = markup === null ? null : dom.javascriptDocument(markup, navigation);
    if (replaced) hooksOf(realmGlobalOf(hostNamespace.contextOf(replaced[0]))).javascriptDocumentByRealm(dom.realmId, replaced[1], markup);
    else if (framed) realmHooks.javascriptURLDone();
  };
  if (framed) realmHooks.setTimeout(task, 0);
  else realmHooks.loadGateTask(task);
};
// …run, or its document let go of: what waited for it asked about again, this document's load and its container's document's.
realmHooks.javascriptURLDone = () => {
  const container = dom.javascriptURLDone(dom.realmId);
  realmHooks.loadBlockerSettled();
  realmHooks.frameNavigationFinalized(container);
};
// …and the script of one a frame was made at, run in its initial about:blank document as the host builds it (v8_runtime.rb
// `create_frame_realm`): the markup of the document the host loads in its place, or null — nothing run in one sandboxed
// against scripts, where scripting is disabled.
function evaluateJavascriptSource(source, navigation = 0) {
  const url = realmURL();
  let result;
  try { result = hostObject.runJavascriptURL(url, source); }
  catch (e) {
    try { realmHooks.reportScriptError(e, url); } catch (_) {}
  }
  return dom.javascriptMarkup(result, navigation);
}
hostSteps.evaluateJavascriptSource = (source) => (sandboxed(SANDBOXED_SCRIPTS) ? null : evaluateJavascriptSource(String(source)));
