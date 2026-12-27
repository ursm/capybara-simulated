// Small read-only host steps Capybara calls from Ruby
// (`@steps.<op>`, engine.js `hostSteps`). Document-level reads,
// querySelector / querySelectorAll batching, XPath evaluation, and
// per-element field accessors (`node.text`, `node.tag_name`,
// `node[name]`, `node.has_attr?`). One V8 round-trip per Capybara
// DSL operation — not per internal DOM op.

import { NODE_ELEMENT, NODE_FRAGMENT, isHtml } from './constants.js';
import { frameRealmOf, handleOf, lookup } from './handles.js';
import { isConnected } from './walk.js';
import { serializeElement }             from './html-serialize.js';
import { isActuallyDisabled } from './form-helpers.js';
import { documentElementOf } from './document-tree.js';
import { findAll } from './selectors.js';
import { exceptionOf } from './dom-exception.js';
import { selectXPath } from './xpath.js';
import {
  activeElementOf, constraintValidationMembers, customElementInterfaceOf, shadowRootMode, textContentOf, baseURIOf,
  outerHTMLOf, innerHTMLOf
} from './dom-nodes.js';
import { asciiLower } from './ascii.js';
import { arrayIsArray } from './intrinsics.js';
import { htmlBaseElementMembers, htmlImageElementMembers } from './html-elements.js';
import { inputValue } from './html-input.js';
import {
  FN_BUILD_QUEUED, FN_COMMIT_PENDING, FN_LOAD_OWED, frameNavHas, isFrameElement, isPluginElement, setFrameNav, supersedeFrameNavigation,
  frameNavigationFinalized
} from './frame-nav.js';
import { optionSelectOf, shadowRootOf, selectednessOf } from './native-query-shadow.js';
import { attrsOf, isShadowRoot, localNameOf, nidOf, nodeTypeOf, tagOf } from './node-identity.js';
import { dom, hooksOf, hostSteps, listBuild, listMap, pageList, realmGlobalOf, realmHooks } from './engine.js';

// HTML spec: the `document.title` getter strips and collapses ASCII
// whitespace in the title element's child text content (runs of
// `[\t\n\f\r ]+` → single space, plus leading/trailing trim). Without
// this, server-rendered titles that go through emoji-strip-with-gap
// expansions (Discourse's `gsub_emoji_to_unicode` for a denied emoji
// leaves a double space where `:name:` used to be) reach the test as
// raw textContent and assertions on `page.title` fail vs the
// real-browser-canonical normalisation.
hostSteps.documentTitle = function () {
  // The `document.title` getter's steps (tree-order HTML title / SVG-root title, namespace-aware, child-text-content
  // with the same whitespace strip+collapse), so `page.title` can't diverge from it — not the getter itself, which a
  // page's element named `title` answers first ([LegacyOverrideBuiltIns]).
  return dom.documentTitle(globalThis.document);
};

// The driver's CSS find under `root` (handle, or 0 for document): the handles of its matches, which Ruby resolves via
// the accessors below — or, where `selector` is no selector, the words of the SyntaxError a page would get
// (selectors.js `findAll`), which Ruby raises as Capybara's invalid selector.
hostSteps.query = function (rootHandle, selector) {
  const root = rootHandle ? lookup(rootHandle) : globalThis.document;
  if (!root) return pageList();
  const found = findAll(root, selector);
  return typeof found === 'string' ? found : listMap(found, handleOf);
};

// Whether `refusal` (a DOMException's slots) says an XPath find can't be made from `ctx`: an expression that does not
// parse, a prefix nothing binds, a context node no XPath evaluates from (a shadow root) — the selector's fault, not the
// page's. (A NotSupportedError of any other context — its tree gone — is the driver's own failure.)
const unusableXPath = (refusal, ctx) => refusal.name === 'SyntaxError' || refusal.name === 'NamespaceError'
  || (refusal.name === 'NotSupportedError' && nodeTypeOf(ctx) === NODE_FRAGMENT);
// XPath evaluation (xpath.js `selectXPath`, over xpath.rs): the elements in document order, as an ordered snapshot holds
// them — Capybara's order. Or, as `query`'s answer is, the words of why one can't be made: the exception's, or, of an
// expression whose value is no set of elements (`count(//p)`, `//p/text()`), words saying so — a find answers elements,
// and WebDriver refuses one of these as an invalid selector too. Anything else thrown is the driver's own failure, and
// goes on to Ruby as it is.
hostSteps.evaluateXPath = function (xpath, contextHandle) {
  const ctx = contextHandle ? lookup(contextHandle) : globalThis.document;
  if (!ctx) return pageList();
  const expression = String(xpath);
  let nodes;
  try {
    nodes = selectXPath(expression, ctx);
  } catch (e) {
    const refusal = exceptionOf(e);
    if (refusal !== undefined && unusableXPath(refusal, ctx)) return refusal.message;
    throw e;
  }
  const notElements = (what) => "The result of the XPath expression '" + expression + "' is " + what + ', not a set of elements.';
  if (!arrayIsArray(nodes)) return notElements('the ' + typeof nodes + ' ' + String(nodes));
  for (let i = 0; i < nodes.length; i++) {
    if (nodeTypeOf(nodes[i]) !== NODE_ELEMENT) return notElements('a set holding a node of type ' + nodeTypeOf(nodes[i]));
  }
  return listBuild((add) => {
    for (let i = 0; i < nodes.length; i++) {
      const h = handleOf(nodes[i]);
      if (h !== 0) add(h);
    }
  });
};

hostSteps.text = function (h) {
  const n = lookup(h);
  return n ? textContentOf(n) : '';
};
// …the same of a node still alive, null of one that is not: Capybara's stale check and the read in one call (node.rb
// `read_alive`)
hostSteps.textIfAlive = (h) => (hostSteps.alive(h) ? hostSteps.text(h) : null);

hostSteps.tag = function (h) {
  const n = lookup(h);
  if (!n) return '';
  if (tagOf(n)) return tagOf(n);
  return isShadowRoot(n) ? 'ShadowRoot' : '';
};

// Trace `description` helper: `{tag, id, cls}` for a CSS-selector-ish short form — its class the first of its classes,
// the engine's (host_reads.rs `hostDescribe`), so a node of ten utility classes does not drown the trace.
hostSteps.describeNode = function (h) {
  const n = lookup(h);
  const parts = n ? dom.hostDescribe(n) : null;
  return parts && { tag: tagOf(n) || '', id: parts[0], cls: parts[1] };
};

// Capybara's `node[name]`: the IDL attribute of that name where Capybara's other drivers read one — Selenium / Cuprite
// prefer the property, so `link[:href]` is the URL resolved, `find('ol')[:start]` the number 5 — else the content
// attribute: the engine's, off the arena (host_reads.rs `hostAttribute`), never through a prototype's member a page may
// replace. What only the bindings hold the engine leaves to them (undefined): a control's ValidityState, the rendered
// text, the markup, an image's rendered size, a `<base>`'s URL, a file input's value. A member a custom element's
// author defines the engine reads off the element first, where it reads anything (`authorPlatform`): its interface is
// its author's, as a browser's driver reads it.
hostSteps.attr = function (h, name) {
  const n = lookup(h);
  if (!n) return null;
  const s = String(name);
  const answer = dom.hostAttribute(n, s, authorPlatform(n));
  if (answer !== undefined) return answer;
  switch (s) {
    case 'validity':  return constraintValidationMembers.get_validity(n);
    case 'value':     return inputValue(n);
    case 'innerText': return hostSteps.visibleText(h);
    case 'innerHTML': return innerHTMLOf(n);
    case 'outerHTML': return outerHTMLOf(n);
    case 'href':      return htmlBaseElementMembers.get_href(n);
    // (…an `<img>`'s `width` / `height`, by its content attribute's name, which the engine matched ASCII
    // case-insensitively)
    default:          return htmlImageElementMembers[`get_${asciiLower(s)}`](n);
  }
};
// The prototype of the interface `el` would be made with were it a custom element (an autonomous one's HTMLElement, a
// customized built-in's tag interface), below which its author's class chain lies: what the engine reads a custom
// element's author's members against (host_reads.rs `author_member`) — a map's lookup, the engine telling custom
// elements apart.
function authorPlatform(el) {
  return customElementInterfaceOf(localNameOf(el));
}

hostSteps.optionSelected = function (h) {
  const n = lookup(h);
  if (!n || nodeTypeOf(n) !== NODE_ELEMENT || !isHtml(n, 'option')) return false;
  // Selectedness is maintained eagerly by the selectedness setting
  // algorithm (the engine's: validity.rs `selectedness`) on parse / insert /
  // remove / pick, so the implicit single-select default is already
  // materialised on the first non-disabled option — no per-read scan needed.
  return selectednessOf(n) === true;
};

// `disabled?` shares the HTML "actually disabled" algorithm with the `:disabled`
// CSS pseudo (form-helpers isActuallyDisabled) so the two can never disagree:
// own `[disabled]`, a control in a disabled `<fieldset>`, or an option/optgroup in
// a disabled `<select>` / optgroup.
hostSteps.disabled = function (h) {
  return isActuallyDisabled(lookup(h));
};

// The document's base URL (`documentBaseURL`: its `<base href>`'s, else its fallback base URL) — '' for no document.
hostSteps.baseURL = function () {
  return globalThis.document ? baseURIOf(globalThis.document) : '';
};

hostSteps.nodePath = function (h) {
  const start = lookup(h);
  if (!start || nodeTypeOf(start) !== NODE_ELEMENT) return '';
  // (…the engine's, xpath.rs `node_path`: none for a node in a shadow tree, which has no stable document-level XPath —
  // Capybara uses the same marker string for these as selenium/cuprite)
  return dom.nodePath(nidOf(start)) ?? '(: Shadow DOM element - no XPath :)';
};

hostSteps.optionContext = function (h) {
  const n = lookup(h);
  if (!n || nodeTypeOf(n) !== NODE_ELEMENT) return { hasSelect: false, multiple: false };
  const cur = optionSelectOf(n);
  if (!cur) return { hasSelect: false, multiple: false };
  return { hasSelect: true, multiple: attrsOf(cur).multiple != null };
};

hostSteps.shadowRoot = function (h) {
  const el = lookup(h);
  const sr = el && shadowRootOf(el);
  return sr && shadowRootMode(sr) === 'open' ? handleOf(sr) : 0;
};

// Capybara's `Session#active_element`: `document.activeElement` — a focused element in a shadow tree retargeted to its
// host, as Chrome answers a driver; with nothing focused the body, else the document element.
hostSteps.activeElement = function () {
  const doc = globalThis.document;
  return doc ? handleOf(activeElementOf(doc)) : 0;
};

// "Alive" = the node behind this handle is still attached to the document tree: a handle names its node for as long as
// the node lives (handles.js), in a document or not, so "it names a node" isn't "still in the document". Capybara's
// stale-node detection depends on this: a node that's been removed from the DOM must report as stale on the next read.
hostSteps.alive = function (h) {
  const n = lookup(h);
  return n != null && isConnected(n);
};
// …and of each of `handles` — a find's results, one call for the nodes Capybara makes of them
hostSteps.aliveAmong = (handles) => listMap(handles, hostSteps.alive);

// `switch_to_frame` entry point: given the handle of a frame — or of an `<object>` or an
// `<embed>` that shows a document — in
// THIS realm, force its nested browsing context to exist (the realm is built
// lazily on first `contentWindow` access) and return the realm's context id,
// or 0 when none is (past the nesting limit, or a non-frame element). Ruby then routes the `within_frame` body's DOM ops
// into that realm via `V8Runtime#realm_call`.
// (…the document its navigation is under way to, where that one's build is still queued — the one the user switching to
// the frame waits for, not its initial about:blank or the one it is leaving: its queued build, committing now)
hostSteps.ensureFrameRealm = function (h) {
  const el = lookup(h);
  if (!el || !(isFrameElement(el) || isPluginElement(el))) return 0;
  if (typeof realmHooks.frameWindow !== 'function') return 0;
  realmHooks.frameWindow(el, frameNavHas(el, FN_BUILD_QUEUED | FN_COMMIT_PENDING));   // builds + loads the realm if needed
  return frameRealmOf(el) ?? 0;
};

// The client a request of realm `realm`'s document is made as (referrer.rs `requestClient`), which the host asks of the
// page's realm for any of its realms.
hostSteps.requestClient = (realm, policy, opaque) => dom.requestClient(realm, policy, opaque);
// …its document's origin, serialized — the page's for a realm gone…
hostSteps.documentOrigin = (realm) => dom.realmOrigin(realm) || dom.realmOrigin(0);
// …and the origins of its ancestors' documents — its own too, `own` — which a request of it is cross-site for cookies by
// (referrer.rs).
hostSteps.ancestorDocuments = (realm, own = false) => dom.ancestorDocuments(realm, own);
// Where nested realm `realm` sits in the navigable tree as it was made — [parent realm, depth, navigable, first,
// traversable, top-level realm] — the realms navigable `id` had, and those made in realm `realm`'s document's containers
// and theirs, each after its own (navigables.rs).
hostSteps.realmTree = (realm) => dom.realmTree(realm);
hostSteps.clientNavigation = (realm, url) => dom.clientNavigation(realm, url);
hostSteps.navigableRealms = (id) => dom.navigableRealms(id);
hostSteps.frameNavigationContainer = (realm) => dom.frameNavigationContainer(realm);
hostSteps.realmsMadeUnder = (realm) => dom.realmsMadeUnder(realm);
// …and frame realm `realm`'s navigable in its traversable's session history — [navigable, parent navigable, parent realm,
// traversable] — and its active entry, `create` made where it has none: [traversable, entry] (session_history.rs).
hostSteps.frameNavigable = (realm) => dom.frameNavigable(realm);
hostSteps.frameEntry = (realm, create) => dom.frameEntry(realm, create);
// …and a navigation of it begun, the entry it makes as its document is: [handling, navigable, number], null none
// (session_history.rs `beginFrameEntry`).
hostSteps.beginFrameEntry = (realm, url, replace, srcdoc) => dom.beginFrameEntry(realm, url, replace, srcdoc ?? null);
// What the session's other windows and this window's workers put in its mailbox — their BroadcastChannel posts, the
// changes they made to a storage area — taken, each a task of the realm it is for (window_mail.rs `mailTake`): how
// many, then the posts the host is to relay to this window's workers, where it has any (`relays`).
hostSteps.takeWindowMail = (relays) => dom.mailTake(relays);
// The walks over a document's tree and the frame builds an entry into the isolate left open — a termination ran no
// `finally` of theirs — ended: those begun after number `mark`, the last as it was made (unload_walks.rs
// `end_left_open_since`); how many.
hostSteps.endLeftOpenSince = (mark) => dom.endLeftOpenSince(mark);
// The realms whose documents have focus (navigables.rs `focus_chain`).
hostSteps.focusChain = () => dom.focusChain();

// A new frame realm's document is the active document of the container's navigable (navigables.rs), linked as the
// realm is made (-1: none, a load that failed) — the realm of the document it had before returned, or -1: the window
// the WindowProxies of it were over, the host's to retarget (`realmHooks.retargetWindowProxy`). The realm takes its nesting
// then (realm-nesting.js).
function linkFrameRealm(container, realm) {
  const before = dom.setFrameRealm(container, realm);
  if (realm >= 0) hooksOf(realmGlobalOf(realm))?.takeNesting?.();
  return before;
}
hostSteps.linkFrameRealm = linkFrameRealm;

// A navigation of a frame the host took and finalized — the document it made, or none
// (`frameNavigationFinalized`): the frame's by its container's handle in this document (browser.rb
// `consume_pending_frame_nav`).
hostSteps.frameNavigationFinalizedAt = (h) => frameNavigationFinalized(lookup(h));

// The host's navigation of the frame about to commit, its document about to run: a `src` one still waiting for its
// response over (Chrome's later one wins) — not one that document's `load` handler begins, which is the frame's next.
hostSteps.hostCommitBegins = function (h) {
  const el = lookup(h);
  if (!el) return;
  if (dom.hostCommitBegins(nidOf(el))) supersedeFrameNavigation(el);
  // (…its container's `load` owed from here, as one its `src` began is: `fireFrameElementLoad` pays it)
  setFrameNav(el, FN_LOAD_OWED, true);
};

// …and a frame realm the host made again for a navigation of its own (Browser#reload_frame_realm, which the container's
// first build, `realmHooks.frameWindow`, does not take): linked here, in the realm the container is in, where the host
// found no container as the realm was made.
hostSteps.rebindFrameRealm = function (h, realm) {
  const el = lookup(h);
  if (!el || !realm) return;
  linkFrameRealm(nidOf(el), realm);
  if (isPluginElement(el)) dom.pluginDocumentMade(nidOf(el));
};

// Capybara's `node.value`, as its Selenium driver reads it — a select's selected options' values (a list for a multiple
// one), an input's or a textarea's value, an output's text, any other element's `value` attribute — not rack-test's
// (the first option, the raw option text): this is a browser-shaped driver. The engine's (host_reads.rs `hostValue`),
// but a file input's, whose files the bindings hold: its fakepath — and a custom element's whose author defines it.
hostSteps.value = function (h) {
  const n = lookup(h);
  if (!n) return null;
  const value = dom.hostValue(n, authorPlatform(n));
  return value === undefined ? inputValue(n) : value;
};

// Element-targeted HTML access — what tests reach for via
// `find('.x').native.inner_html` / `.outer_html`. Returns '' when
// the handle no longer resolves rather than throwing; stale handles
// are caught at the Ruby `check_stale` layer.
hostSteps.innerHTML = function (h) {
  const el = lookup(h);
  return el && nodeTypeOf(el) === NODE_ELEMENT ? innerHTMLOf(el) : '';
};
hostSteps.outerHTML = function (h) {
  const el = lookup(h);
  return el && nodeTypeOf(el) === NODE_ELEMENT ? outerHTMLOf(el) : '';
};

hostSteps.documentHtml = function () {
  const root = documentElementOf(globalThis.document);
  return root
    ? serializeElement(root)
    : '';
};

