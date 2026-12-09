// Small read-only host steps Capybara calls from Ruby
// (`@steps.<op>`, engine.js `hostSteps`). Document-level reads,
// querySelector / querySelectorAll batching, XPath evaluation, and
// per-element field accessors (`node.text`, `node.tag_name`,
// `node[name]`, `node.has_attr?`). One V8 round-trip per Capybara
// DSL operation — not per internal DOM op.

import { NODE_DOC, NODE_ELEMENT, NODE_FRAGMENT, isHtml } from './constants.js';
import { frameRealmOf, handleOf, lookup } from './handles.js';
import { isConnected } from './walk.js';
import { serializeElement }             from './html-parser.js';
import { isActuallyDisabled } from './form-helpers.js';
import { documentElementOf } from './document-tree.js';
import { selectAll, selectFirst } from './selectors.js';
import { selectXPath } from './xpath.js';
import {
  activeElementOf, constraintValidationMembers, customElementInterfaceOf, shadowRootMode, textContentOf, baseURIOf,
  outerHTMLOf, innerHTMLOf
} from './dom-nodes.js';
import { asciiLower } from './ascii.js';
import { objectGetOwnPropertyDescriptor, objectGetPrototypeOf, objectHasOwn } from './intrinsics.js';
import { htmlBaseElementMembers, htmlImageElementMembers } from './html-elements.js';
import { inputValue } from './html-input.js';
import {
  FN_BUILD_QUEUED, FN_COMMIT_PENDING, frameNavHas, supersedeFrameNavigation, frameNavigationFinalized
} from './frame-nav.js';
import { STATE_CUSTOM, hasState, optionSelectOf, shadowRootOf, selectednessOf } from './native-query-shadow.js';
import { logError } from './console.js';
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

// Query under `root` (handle, or 0 for document). Returns array of
// handles; Ruby resolves each via accessors below.
hostSteps.query = function (rootHandle, selector) {
  const root = rootHandle ? lookup(rootHandle) : globalThis.document;
  if (!root) return pageList();
  return listMap(selectAll(root, selector), handleOf);
};

// XPath evaluation (xpath.js `selectXPath`, over xpath.rs): the nodes in document order, as an ordered snapshot holds
// them — Capybara's order.
hostSteps.evaluateXPath = function (xpath, contextHandle) {
  const ctx = contextHandle ? lookup(contextHandle) : globalThis.document;
  if (!ctx) return pageList();
  let nodes;
  try {
    nodes = selectXPath(String(xpath), ctx);
  } catch (e) {
    try { logError('[csim] XPath threw:', e && e.message, 'for', xpath); } catch (_) {}
    return pageList();
  }
  return listBuild((add) => {
    for (let i = 0; i < nodes.length; i++) {
      const h = handleOf(nodes[i]);
      if (h !== 0) add(h);
    }
  });
};

hostSteps.queryOne = function (rootHandle, selector) {
  const root = rootHandle ? lookup(rootHandle) : globalThis.document;
  if (!root) return 0;
  const hit = nodeTypeOf(root) === NODE_DOC || nodeTypeOf(root) === NODE_ELEMENT || nodeTypeOf(root) === NODE_FRAGMENT
    ? selectFirst(root, selector)
    : null;
  return handleOf(hit);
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
// author defines is read off the element (`authorDefines`): its interface is its author's, as a browser's driver reads it.
hostSteps.attr = function (h, name) {
  const n = lookup(h);
  if (!n) return null;
  const s = String(name);
  if (authorDefines(n, s)) return authorRead(n, s);
  const answer = dom.hostAttribute(n, s);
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
// Whether `name` is a member the author of custom element `el` defines: one of the element itself, or of its class
// chain above the interface it is made with (an autonomous one's HTMLElement, a customized built-in's tag interface) —
// not a method. Whatever the platform defines is the engine's to read, whatever replaced it on the platform's prototypes.
function authorDefines(el, name) {
  if (!hasState(el, STATE_CUSTOM)) return false;
  const platform = customElementInterfaceOf(localNameOf(el));
  for (let o = el; o !== null && o !== platform; o = objectGetPrototypeOf(o)) {
    const member = objectGetOwnPropertyDescriptor(o, name);
    if (member !== undefined) return !objectHasOwn(member, 'value') || typeof member.value !== 'function';
  }
  return false;
}
// …and that member read, as the engine answers the platform's of that name: `value` '' for none, `checked` and
// `disabled` booleans, `validationMessage` a string.
function authorRead(el, name) {
  const value = el[name];
  switch (name) {
    case 'value':             return value ?? '';
    case 'checked':
    case 'disabled':          return !!value;
    case 'validationMessage': return value || '';
    default:                  return value ?? null;
  }
}

hostSteps.optionSelected = function (h) {
  const n = lookup(h);
  if (!n || nodeTypeOf(n) !== NODE_ELEMENT || !isHtml(n, 'option')) return false;
  // Selectedness is maintained eagerly by the selectedness setting
  // algorithm (custom-elements.js) on parse / insert / remove / pick, so
  // the implicit single-select default is already materialised on the
  // first non-disabled option — no per-read scan needed.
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

// `switch_to_frame` entry point: given an `<iframe>` / `<frame>` handle in
// THIS realm, force its nested browsing context to exist (the realm is built
// lazily on first `contentWindow` access) and return the realm's context id,
// or 0 when none is (past the nesting limit, or a non-frame element). Ruby then routes the `within_frame` body's DOM ops
// into that realm via `V8Runtime#realm_call`.
// (…the document its navigation is under way to, where that one's build is still queued — the one the user switching to
// the frame waits for, not its initial about:blank or the one it is leaving: its queued build, committing now)
hostSteps.ensureFrameRealm = function (h) {
  const el = lookup(h);
  if (!el || (!isHtml(el, 'iframe') && !isHtml(el, 'frame'))) return 0;
  if (typeof realmHooks.frameWindow !== 'function') return 0;
  realmHooks.frameWindow(el, frameNavHas(el, FN_BUILD_QUEUED | FN_COMMIT_PENDING));   // builds + loads the realm if needed
  return frameRealmOf(el) ?? 0;
};

// This realm's document's policy container's referrer policy, as its `<meta name="referrer">` elements have set it —
// each as it was connected or its `name` / `content` changed, the last to run winning (url_ops.rs
// `meta_referrer_steps`): what a navigation the document makes, and a fetch or XHR whose request names none, is sent
// under (fetch_request.rs `Client`, referrer.rs `request_referrer`). '' = none set → the platform default
// (strict-origin-when-cross-origin).
hostSteps.documentReferrerPolicy = function () {
  const doc = globalThis.document;
  return doc ? dom.metaReferrerPolicy(nidOf(doc)) : '';
};
// …and its whole policy container, `[referrer policy, CSP list]` (null for none): what a document of a local URL it
// initiates clones (document_init.rs `policy_container`, browser.rb `policy_container`).
hostSteps.policyContainer = () => [hostSteps.documentReferrerPolicy(), dom.documentCsp()];
// The client a request of realm `realm`'s document is made as (referrer.rs `requestClient`), which the host asks of the
// page's realm for any of its realms.
hostSteps.requestClient = (realm, policy, opaque) => dom.requestClient(realm, policy, opaque);
// …and the site for cookies of its document, and the origins of its ancestors' documents — its own too, `own` — which a
// request of it is cross-site for cookies by (referrer.rs).
hostSteps.siteForCookies = (realm) => dom.siteForCookies(realm);
hostSteps.ancestorDocuments = (realm, own = false) => dom.ancestorDocuments(realm, own);
// …and the origins and sandboxing of the about:blank document a navigation its document began makes in a navigable
// (realm_location.rs `navigationOrigins`).
hostSteps.navigationOrigins = (realm, navigable) => dom.navigationOrigins(realm, navigable);
// Where nested realm `realm` sits in the navigable tree as it was made — [parent realm, depth, navigable, first,
// traversable, top-level realm] — the realms navigable `id` had, and those made in realm `realm`'s document's containers
// and theirs, each after its own (navigables.rs).
hostSteps.realmTree = (realm) => dom.realmTree(realm);
hostSteps.mixedContentNavigation = (realm, url) => dom.mixedContentNavigation(realm, url);
hostSteps.navigableRealms = (id) => dom.navigableRealms(id);
hostSteps.frameDestination = (realm) => dom.frameDestination(realm);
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
  if (el && dom.hostCommitBegins(nidOf(el))) supersedeFrameNavigation(el);
};

// Point an `<iframe>` element at a freshly (re)built frame realm after a
// frame-scoped navigation. Runs in the PARENT realm (where the element lives):
// drops the element's cached window and swaps the id in the parent's
// child-realm set so the event loop runs the new realm's tasks (timers.rs
// `agentNext`) and no more the disposed one's. Mirrors what `realmHooks.frameWindow` does
// on the lazy first build, which the Ruby-driven reload path bypasses.
hostSteps.rebindFrameRealm = function (h, oldId, newId) {
  const el = lookup(h);
  if (el) {
    // (…its navigable's active document the new realm's: linked as the realm was made where the host found the
    // container, and here — the element itself in hand — in any case)
    if (newId) linkFrameRealm(nidOf(el), newId);
  }
};

// Capybara's `node.value`, as its Selenium driver reads it — a select's selected options' values (a list for a multiple
// one), an input's or a textarea's value, an output's text, any other element's `value` attribute — not rack-test's
// (the first option, the raw option text): this is a browser-shaped driver. The engine's (host_reads.rs `hostValue`),
// but a file input's, whose files the bindings hold: its fakepath — and a custom element's whose author defines it.
hostSteps.value = function (h) {
  const n = lookup(h);
  if (!n) return null;
  if (authorDefines(n, 'value')) return authorRead(n, 'value');
  const value = dom.hostValue(n);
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

